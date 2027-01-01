//! Making the copy that a plan says.

use std::{
    collections::HashSet,
    fmt,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use futures::{StreamExt as _, stream};
use serde::Serialize;

use super::{AsPlanned, MovePlan, MoveTarget};
use crate::{
    Result,
    download::{get_file, safe_download_file_name},
    error::ErrorCode,
    events::{HostEvent, Progress},
    give_up::GiveUp,
    install::{
        copy_into_place, count_installed,
        modpack::{AnnouncedInstall, DOWNLOAD_CONCURRENCY},
        plan::PlannedFile,
    },
    missing_files,
    models::{InstalledMod, InstalledModpack, ModSource},
    modpacks::{duplicate::make_copy, enrich::described, items::PackItem, jars::unlisted},
    on_off::{DiskFile, entry_file, file_of, off_name, switch_file},
    pack_dir::{PackDir, PacksLock, files::pack_files, validate_new_modpack_name},
    ports::{EventSink, SettingsStore},
};

/// What becomes of what has no file for the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WithoutFile {
    /// It is in the copy, and off.
    Off,
    LeftOut,
}

/// The file of a mod that couldn't be downloaded, as the context of why.
#[derive(Debug)]
pub struct FileFailed {
    pub name: String,
}

impl fmt::Display for FileFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "couldn't download {}", self.name)
    }
}

/// What came of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Moved {
    /// The modpack that was made.
    pub name: String,
    /// How many files for the target it has.
    pub files: usize,
    /// The names of those that were on and are off in it, without a file for the
    /// target.
    pub off: Vec<String>,
    /// The names of those without one that it doesn't have. What the pack only
    /// lists can't be there and off.
    pub left_out: Vec<String>,
}

/// Makes the modpack `name` out of `pack` as `plan` says, and never changes
/// `pack`. What is off there stays off, and what was decided about single mods
/// goes along. All files are downloaded before the copy is made, and nothing is
/// there under its name until all of it is. Dropping the future gives it up.
/// Fails with [`ErrorCode::ModpackChanged`] when the pack isn't any more what
/// was planned.
///
/// Progress is emitted through [`HostEvent::ModpackDownloadProgress`] under the
/// new name.
pub async fn move_modpack(
    pack: &PackDir,
    plan: &MovePlan,
    name: &str,
    without_file: WithoutFile,
    settings: &impl SettingsStore,
    events: &impl EventSink,
) -> Result<Moved> {
    validate_new_modpack_name(name)?;
    let copy = PackDir::at(pack.mc_folder(), name);
    if copy.is_taken()? {
        return Err(ErrorCode::ModpackExists.into());
    }
    log::info!(
        "Moving \"{}\" to {:?} as \"{name}\"",
        pack.name(),
        plan.target
    );
    let mut announced = AnnouncedInstall {
        modpack: name.to_string(),
        event_sink: events,
        finished: false,
    };
    let (moved, needed) = download(plan, name, events).await?;
    let providers: Vec<_> = plan
        .mods
        .iter()
        .filter_map(|it| it.file.as_ref())
        .chain(&plan.needed)
        .map(|file| file.chosen.project.provider)
        .collect();
    let give_up = GiveUp::default();
    let build = Build {
        pack: pack.clone(),
        copy,
        target: plan.target.clone(),
        of: plan.of.clone(),
        moved,
        needed,
        without_file,
        give_up: give_up.clone(),
    };
    let gives_up = give_up.when_dropped();
    let made = tokio::task::spawn_blocking(move || build.make()).await??;
    drop(gives_up);

    announced.finished = true;
    events.publish(HostEvent::ModpackDownloadProgress {
        modpack: name.to_string(),
        progress: Progress::DONE,
    });
    count_installed(settings, &providers);
    Ok(made)
}

/// A file for the copy, where the cache has it.
struct Fetched {
    path: PathBuf,
    file_name: String,
    entry: InstalledMod,
}

type Files = (Vec<(PackItem, Fetched)>, Vec<Fetched>);

async fn download(plan: &MovePlan, name: &str, events: &impl EventSink) -> Result<Files> {
    let moved = plan
        .mods
        .iter()
        .filter_map(|it| Some((Some(&it.item), it.file.as_ref()?)));
    let needed = plan.needed.iter().map(|file| (None, file));
    let downloads: Vec<_> = moved
        .chain(needed)
        .map(|(item, file)| async move {
            let fetched = fetch(file).await.with_context(|| FileFailed {
                name: file.details.name.clone(),
            })?;
            Ok::<_, crate::Error>((item.cloned(), fetched))
        })
        .collect();
    let total = downloads.len() as u64;
    let mut downloads = stream::iter(downloads).buffered(DOWNLOAD_CONCURRENCY);
    let (mut moved, mut needed) = (Vec::new(), Vec::new());
    let mut done = 0;
    while let Some(download) = downloads.next().await {
        match download? {
            (Some(item), fetched) => moved.push((item, fetched)),
            (None, fetched) => needed.push(fetched),
        }
        done += 1;
        // All of it is only there once the copy is.
        events.publish(HostEvent::ModpackDownloadProgress {
            modpack: name.to_string(),
            progress: Progress::of(done, total + 1),
        });
    }
    Ok((moved, needed))
}

async fn fetch(file: &PlannedFile) -> Result<Fetched> {
    let chosen = &file.chosen;
    if chosen.file.is_barred() {
        return Err(ErrorCode::ThirdPartyDownloadDisabled.into());
    }
    let source = ModSource::from(chosen.project.provider);
    let url = chosen.file.download_url.clone();
    let file_name = safe_download_file_name(&url, &source)?;
    let entry = InstalledMod {
        mod_type: file.details.mod_type.into(),
        ..InstalledMod::minimal(chosen.project.id.clone(), source, url)
    };
    Ok(Fetched {
        path: get_file(chosen.file.clone(), |_| {}).await?,
        file_name,
        entry: described(entry, file.details.clone()),
    })
}

/// All it takes to make the copy, for a thread that may wait.
struct Build {
    pack: PackDir,
    copy: PackDir,
    target: MoveTarget,
    of: AsPlanned,
    moved: Vec<(PackItem, Fetched)>,
    needed: Vec<Fetched>,
    without_file: WithoutFile,
    give_up: GiveUp,
}

/// A new file, and what it takes the place of.
struct New<'a> {
    fetched: &'a Fetched,
    old: Option<&'a InstalledMod>,
    is_off: bool,
}

/// What the pack has without a file for the target.
struct Kept {
    /// `None` for a file that the manifest doesn't name.
    entry: Option<InstalledMod>,
    name: String,
    file: Option<DiskFile>,
}

impl Build {
    fn make(self) -> Result<Moved> {
        let lock = self.pack.lock()?;
        let manifest = self.pack.manifest()?.ok_or(ErrorCode::ModpackMissing)?;
        // The downloads take a while, and the dialog can be open for longer.
        if AsPlanned::read(&self.pack, &manifest)? != self.of {
            return Err(ErrorCode::ModpackChanged.into());
        }
        let folder = self.pack.path();

        let mut new: Vec<New> = Vec::new();
        let mut rest: Vec<Kept> = Vec::new();
        let mut gone: HashSet<PathBuf> = HashSet::new();
        for entry in &manifest.mods {
            let file = entry_file(&folder, entry);
            let fetched = self.moved.iter().find(|(item, _)| item.is(entry));
            let Some((_, fetched)) = fetched else {
                rest.push(Kept {
                    entry: Some(entry.clone()),
                    name: entry.display_name().to_string(),
                    file,
                });
                continue;
            };
            let is_off = file.as_ref().is_some_and(|file| !file.is_on);
            gone.extend(file.map(|file| file.path));
            // Two entries can be one mod, from both providers.
            if !new
                .iter()
                .any(|it| is_in_its_place(&it.fetched.entry, &fetched.entry))
            {
                new.push(New {
                    fetched,
                    old: Some(entry),
                    is_off,
                });
            }
        }
        for fetched in &self.needed {
            if !new
                .iter()
                .any(|it| is_in_its_place(&it.fetched.entry, &fetched.entry))
            {
                new.push(New {
                    fetched,
                    old: None,
                    is_off: false,
                });
            }
        }
        let files = unlisted(&folder, pack_files(&folder)?, &manifest.mods);
        rest.extend(files.into_iter().map(|there| Kept {
            entry: None,
            name: there.file.to_string(),
            file: Some(DiskFile {
                path: there.path,
                is_on: there.is_on,
            }),
        }));
        // Something that a new file needs can be in the pack from elsewhere.
        rest.retain(|kept| {
            let is_replaced = kept.entry.as_ref().is_some_and(|entry| {
                new.iter()
                    .any(|it| is_in_its_place(&it.fetched.entry, entry))
            });
            if is_replaced {
                gone.extend(kept.file.as_ref().map(|file| file.path.clone()));
            }
            !is_replaced
        });
        if self.without_file == WithoutFile::LeftOut {
            gone.extend(
                rest.iter()
                    .filter_map(|it| Some(it.file.as_ref()?.path.clone())),
            );
        }
        // Another entry can name a file that went with its own.
        let skip = |path: &Path| {
            // The rest of a copy nobody waits for takes no time.
            self.give_up.is_asked()
                || path == Path::new(missing_files::FILE)
                || gone.contains(&folder.join(path))
        };

        let mut made = Moved {
            name: self.copy.name().to_string(),
            files: new.len(),
            ..Moved::default()
        };
        // Held until the copy has its name: who gives it up now waits for that.
        let mut finishing = None;
        make_copy(&lock, &self.pack, &self.copy, &skip, |partial| {
            self.give_up.check()?;
            let mods = self.fill(&lock, partial, &new, rest, &mut made)?;
            finishing = Some(self.give_up.writing()?);
            Ok(InstalledModpack {
                version: self.target.minecraft.clone(),
                mod_loader: self.target.loader,
                mods,
                ..manifest.clone()
            })
        })?;
        drop(finishing);
        Ok(made)
    }

    /// Makes `partial`, which has the files that stay, the copy. Returns what it
    /// has then.
    fn fill(
        &self,
        lock: &PacksLock,
        partial: &PackDir,
        new: &[New],
        rest: Vec<Kept>,
        made: &mut Moved,
    ) -> Result<Vec<InstalledMod>> {
        let (from, to) = (self.pack.path(), partial.path());
        let mut mods = Vec::new();
        for Kept { entry, name, file } in rest {
            if self.without_file == WithoutFile::LeftOut || file.is_none() {
                made.left_out.push(name);
                continue;
            }
            mods.extend(entry);
            let Some(file) = file.filter(|file| file.is_on) else {
                continue;
            };
            let there = to.join(file.path.strip_prefix(&from)?);
            let (Some(folder), Some(file_name)) = (there.parent(), there.file_name()) else {
                continue;
            };
            if there.exists() {
                switch_file(folder, &file_name.to_string_lossy(), false)?;
                made.off.push(name);
            }
        }

        let mut rules = partial.rules();
        for it in new {
            self.give_up.check()?;
            let Fetched {
                path,
                file_name,
                entry,
            } = it.fetched;
            let file = file_of(entry).ok_or(ErrorCode::InvalidRequest)?;
            let folder = file.folder_in(&to);
            std::fs::create_dir_all(&folder)?;
            let target = match it.is_off {
                true => folder.join(off_name(file_name)),
                false => folder.join(file_name),
            };
            let mut entry = entry.clone();
            entry.sha512 = Some(copy_into_place(path, &target)?);
            if let Some(old) = it.old {
                let known = rules.of(&old.source, &old.id);
                rules.set(&entry.source, &entry.id, known);
            }
            mods.push(entry);
        }
        partial.write_rules(lock, rules, &mods)?;
        Ok(mods)
    }
}

/// Whether there can be only one of the two in a pack.
fn is_in_its_place(new: &InstalledMod, old: &InstalledMod) -> bool {
    new.is_same_mod(old) || file_of(new).is_some() && file_of(new) == file_of(old)
}
