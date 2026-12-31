//! What a button can do about a crash.

use gpui::{
    App, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::v_flex;
use quadrant_core::{
    launcher::{
        crash::{Cause, CauseKind, Explanation, NextStep},
        instance::{InstanceLoader, LoaderVersion},
        options::InstanceOptions,
        platform::{suggested_memory, total_memory},
    },
    links::ModLink,
    models::{JavaChoice, JavaVendor},
    modpacks::{items::PackItem, needs::RelatedMod},
};
use quadrant_host::{QuadrantHost, launcher::InstanceInfo};

use super::{
    CrashId, Found,
    op::{Done, Jar, Op},
};
use crate::{
    app,
    backend::Backend,
    dialog::Ask,
    i18n::{t, t_count, t_with},
    instances::{self, Change, Group, Instances},
    ops::InFlight,
};

/// How many a note offers.
const MOST: usize = 2;
/// In MB: how fine memory is given, and what the game needs at the least.
const MEMORY_STEP: u64 = 512;
const LEAST_MEMORY: u64 = 2048;

#[derive(Clone, PartialEq, Debug)]
pub enum Fix {
    /// The instance runs with this one from now on.
    Java(JavaChoice),
    NewestLoader(InstanceLoader),
    /// It gets at most this much, in MB.
    Memory(u64),
    /// Looks for the mod, to install it into the modpack.
    FindMod {
        pack: String,
        name: String,
    },
    /// Opens the mod's page, where another version of it can be installed.
    OtherVersion {
        pack: String,
        name: String,
        link: ModLink,
    },
    TurnOff {
        jar: Jar,
        name: String,
    },
    /// Quadrant switches only the mods of a modpack. Without one the user has
    /// to take the jar out.
    ModsFolder,
}

/// Has the host read the crash, with what can be done about it now.
pub async fn find(host: QuadrantHost, id: CrashId) -> anyhow::Result<Found> {
    let launcher = host.launcher();
    let explanation = launcher.explain_crash(&id.instance, &id.run).await?;
    let info = launcher.get(&id.instance)?;
    let defaults = InstanceOptions::defaults(&host.config_values()?);
    let options = info.instance.options.clone().or(&defaults);
    let can = Can {
        info: &info,
        vendor: options.java.and_then(|java| java.vendor()),
        max_memory: options
            .max_memory
            .unwrap_or_else(|| suggested_memory(total_memory())),
        total_memory: total_memory(),
        // Of a modpack that can't be read, no mod is known.
        listed: |file: &str| {
            let entry = host.mod_in_file(info.modpack.as_deref()?, file).ok()??;
            let link = entry.source.site().map(|_| ModLink {
                source: entry.source.clone(),
                id: entry.id,
                file_id: None,
            });
            Some((entry.name, link)).filter(|(name, _)| !name.is_empty())
        },
    };
    let fixes = can.fix(&explanation);
    Ok(Found { explanation, fixes })
}

/// What there is to change.
struct Can<'a, F> {
    info: &'a InstanceInfo,
    /// Whose Java it has now.
    vendor: Option<JavaVendor>,
    /// In MB, as the game has it now.
    max_memory: u64,
    total_memory: Option<u64>,
    /// The name of the mod that the modpack lists with this jar, and where it
    /// is from.
    listed: F,
}

impl<F: Fn(&str) -> Option<(String, Option<ModLink>)>> Can<'_, F> {
    fn fix(&self, crash: &Explanation) -> Vec<Fix> {
        let mut fixes = Vec::new();
        for cause in &crash.causes {
            fixes.extend(self.fix_cause(cause));
        }
        if crash.causes.is_empty() {
            let suspects = crash.suspects.iter();
            fixes.extend(
                suspects.filter_map(|suspect| {
                    self.without(suspect.file.as_deref()?, Some(&suspect.name))
                }),
            );
        }
        let mut offered: Vec<Fix> = Vec::new();
        for fix in fixes {
            if offered.len() < MOST && !offered.contains(&fix) {
                offered.push(fix);
            }
        }
        offered
    }

    fn fix_cause(&self, cause: &Cause) -> Vec<Fix> {
        let pack = self.info.modpack.clone();
        let find = |name: &str| {
            pack.clone().map(|pack| Fix::FindMod {
                pack,
                name: name.to_string(),
            })
        };
        let fix = match (&cause.next_step, &cause.kind) {
            (NextStep::ChangeJava { major }, _) => Some(Fix::Java(match *major {
                Some(major) => JavaChoice::Managed {
                    vendor: self.vendor.unwrap_or_default(),
                    major,
                },
                None => JavaChoice::Automatic {
                    vendor: self.vendor,
                },
            })),
            (NextStep::InstallMod { .. }, CauseKind::MissingMod { name, .. }) => find(name),
            (NextStep::InstallMod { id }, _) => find(id),
            (NextStep::ChangeModVersion { id, file }, kind) => {
                let listed = file.as_deref().and_then(&self.listed);
                match (listed, &pack, kind) {
                    (Some((name, Some(link))), Some(pack), _) => Some(Fix::OtherVersion {
                        pack: pack.clone(),
                        name,
                        link,
                    }),
                    (Some((name, None)), ..) => find(&name),
                    (None, _, CauseKind::WrongVersion { name, .. }) => find(name),
                    _ => find(id),
                }
            }
            (NextStep::ChangeLoaderVersion, _) => {
                let loader = self.info.instance.loader.as_ref();
                // The newest is all that Quadrant can offer.
                let loader = loader.filter(|loader| loader.version != LoaderVersion::Latest);
                loader.map(|loader| {
                    Fix::NewestLoader(InstanceLoader {
                        kind: loader.kind,
                        version: LoaderVersion::Latest,
                    })
                })
            }
            (NextStep::TurnOffOne { files }, kind) => {
                // Two of the same name are told apart by their files.
                let is_twice = matches!(kind, CauseKind::DuplicateMod { .. });
                let name = |file| is_twice.then_some(file);
                let off = files.iter().map(String::as_str);
                return off
                    .filter_map(|file| self.without(file, name(file)))
                    .collect();
            }
            (NextStep::MoreMemory, _) => more_memory(self.max_memory, self.total_memory),
            (NextStep::LessMemory, _) => less_memory(self.max_memory),
            // Where a driver is from is different on every computer.
            (NextStep::UpdateGraphicsDriver, _) => None,
        };
        Vec::from_iter(fix)
    }

    fn without(&self, file: &str, name: Option<&str>) -> Option<Fix> {
        let Some(pack) = self.info.modpack.clone() else {
            return Some(Fix::ModsFolder);
        };
        let name = match name {
            Some(name) => name.to_string(),
            None => match (self.listed)(file) {
                Some((name, _)) => name,
                None => file.to_string(),
            },
        };
        let file = file.to_string();
        let jar = Jar { pack, file };
        Some(Fix::TurnOff { jar, name })
    }
}

/// Half as much again, as long as the computer keeps enough for itself.
fn more_memory(now: u64, total: Option<u64>) -> Option<Fix> {
    let most = total?.saturating_sub(LEAST_MEMORY) / MEMORY_STEP * MEMORY_STEP;
    let more = (now + now / 2).div_ceil(MEMORY_STEP) * MEMORY_STEP;
    let more = more.min(most);
    (more > now).then_some(Fix::Memory(more))
}

fn less_memory(now: u64) -> Option<Fix> {
    let less = (now * 3 / 4 / MEMORY_STEP * MEMORY_STEP).max(LEAST_MEMORY);
    (less < now).then_some(Fix::Memory(less))
}

/// "6 GB", "4.5 GB"
fn amount(megabytes: u64) -> String {
    format!("{} GB", megabytes as f64 / 1024.)
}

impl Fix {
    pub fn label(&self) -> SharedString {
        match self {
            Self::Java(JavaChoice::Managed { major, .. }) => {
                t_with("crashUseJava", &[("java", &major.to_string())])
            }
            Self::Java(_) => t("useRightJava"),
            Self::NewestLoader(loader) => {
                t_with("crashNewestLoader", &[("loader", &loader.kind.to_string())])
            }
            Self::Memory(most) => t_with("crashSetMemory", &[("amount", &amount(*most))]),
            Self::FindMod { name, .. } => t_with("crashFindMod", &[("name", name)]),
            Self::OtherVersion { name, .. } => t_with("crashOtherVersion", &[("name", name)]),
            Self::TurnOff { name, .. } => t_with("crashTurnOff", &[("name", name)]),
            Self::ModsFolder => t("crashModsFolder"),
        }
    }

    /// Whether the instance has it that way already.
    pub fn is_made(&self, info: &InstanceInfo) -> bool {
        let instance = &info.instance;
        match self {
            Self::Java(java) => instance.options.java.as_ref() == Some(java),
            Self::NewestLoader(loader) => instance.loader.as_ref() == Some(loader),
            Self::Memory(most) => instance.options.max_memory == Some(*most),
            _ => false,
        }
    }

    pub fn press(&self, info: &InstanceInfo, window: &mut Window, cx: &mut App) {
        let instance = &info.instance;
        let change = match self {
            Self::Java(java) => {
                let options = InstanceOptions {
                    java: Some(java.clone()),
                    ..Default::default()
                };
                Change::Options(Group::Java, Box::new(options))
            }
            Self::Memory(most) => {
                let min = instance.options.min_memory;
                let options = InstanceOptions {
                    min_memory: min.map(|min| min.min(*most)),
                    max_memory: Some(*most),
                    ..Default::default()
                };
                Change::Options(Group::Memory, Box::new(options))
            }
            Self::NewestLoader(loader) => Change::Game {
                minecraft_version: instance.minecraft_version.clone(),
                loader: Some(loader.clone()),
            },
            Self::FindMod { pack, name } => {
                return app::find_mod(name.clone(), pack.clone(), window, cx);
            }
            Self::OtherVersion { pack, link, .. } => {
                return app::open_mod(link.clone(), pack.clone(), window, cx);
            }
            Self::TurnOff { jar, name } => {
                return turn_off(jar.clone(), name.clone(), None, window, cx);
            }
            Self::ModsFolder => return open_mods(instance.id().to_string(), cx),
        };
        let id = instance.id().to_string();
        Instances::change(instances::Op::Edit { id, change }, cx);
    }
}

/// Turns the mod off, after a question if others need it.
fn turn_off(
    jar: Jar,
    name: String,
    with: Option<Vec<PackItem>>,
    window: &mut Window,
    cx: &mut App,
) {
    let handle = window.window_handle();
    let op = Op::TurnOff {
        jar: jar.clone(),
        name: name.clone(),
        with,
    };
    let then = move |result: &Result<Done, SharedString>, cx: &mut App| {
        if let Ok(Done::NeededBy(others)) = result {
            let others = others.clone();
            let _ = handle.update(cx, |_, window, cx| ask(jar, name, others, window, cx));
        }
    };
    InFlight::start_then(op, then, cx);
}

/// Asks whether the mods that need it may be off too.
fn ask(jar: Jar, name: String, others: Vec<RelatedMod>, window: &mut Window, cx: &mut App) {
    let title = t_with("crashTurnOffTitle", &[("name", &name)]);
    let confirm = t_count("crashTurnOffAll", others.len() + 1, &[]);
    let names: Vec<SharedString> = others.iter().map(|it| it.name.clone().into()).collect();
    let with = others.into_iter().map(|it| it.item).collect();
    let body = move |_: &mut Window, _: &mut App| {
        let names = names.iter().map(|name| gpui::div().child(name.clone()));
        v_flex().gap_4().child(t("crashTurnOffText")).child(
            v_flex()
                .id("turned-off-too")
                .debug_selector(|| "turned-off-too".into())
                .max_h(gpui::rems(14.))
                .overflow_y_scroll()
                .children(names),
        )
    };
    let go = move |window: &mut Window, cx: &mut App| turn_off(jar, name, Some(with), window, cx);
    Ask::new(title, confirm)
        .of_launcher()
        .open(body, go, window, cx);
}

fn open_mods(id: String, cx: &mut App) {
    let folder = Backend::global(cx).run(cx, |host| async move {
        let folder = host.launcher().game_folder(&id)?;
        // The game makes it at its first start.
        Ok(Some(folder.join("mods"))
            .filter(|mods| mods.is_dir())
            .unwrap_or(folder))
    });
    cx.spawn(async move |cx| {
        let folder = folder.await;
        cx.update(|cx| match folder {
            Ok(folder) => cx.open_with_system(&folder),
            Err(error) => instances::fail(error, cx),
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_is_changed_within_what_the_computer_has() {
        let total = Some(16 * 1024);
        assert_eq!(more_memory(4096, total), Some(Fix::Memory(6144)));
        assert_eq!(more_memory(3000, total), Some(Fix::Memory(4608)));
        assert_eq!(more_memory(12 * 1024, total), Some(Fix::Memory(14 * 1024)));
        assert_eq!(more_memory(14 * 1024, total), None);
        assert_eq!(more_memory(4096, None), None);
        assert_eq!(less_memory(8192), Some(Fix::Memory(6144)));
        assert_eq!(less_memory(2048), None);
        assert_eq!(amount(4608), "4.5 GB");
        assert_eq!(amount(6144), "6 GB");
    }
}
