//! Copying the files the user wants to where they are added.

use std::path::Path;

use super::{AddTarget, Added, AddedFile, FoundFile, already::same_in_pack};
use crate::{
    Result,
    archive::ArchiveWriter,
    content::copy_dir_into,
    download::safe_download_file_name,
    error::ErrorCode,
    fs::{
        folders::{partial_beside, remove_abandoned},
        hash_file, is_portable_file_name, is_refused_in_names,
        tree::{Item, Links, Tree},
    },
    give_up::GiveUp,
    identify::FileKind,
    install::put_in_pack,
    jar::has_jar_extension,
    models::{ContentKind, FileInPack, InstalledMod, ModType},
    on_off::{file_of, find_file},
    pack_dir::{PackDir, history::Reason},
    placing::put_copy,
};

/// Adds `files`, each by itself, so that one that can't be added keeps none of
/// the others out. A file that changed since it was looked at isn't added.
pub fn add(files: Vec<FoundFile>, target: &AddTarget) -> Vec<AddedFile> {
    let pack = target.pack.as_ref();
    let target = &AddTarget {
        pack: pack.map(|pack| pack.as_one(Reason::AddedFiles)),
        ..target.clone()
    };
    let files = files.into_iter().map(|file| AddedFile {
        result: add_one(&file, target).inspect_err(|error| {
            log::warn!("Can't add {}: {error:#}", file.path.display());
        }),
        path: file.path,
    });
    files.collect()
}

fn add_one(file: &FoundFile, target: &AddTarget) -> Result<Added> {
    let mod_type = file.kind.mod_type();
    let mod_type = mod_type.ok_or(ErrorCode::UnsupportedDownload)?;
    if let Some(kind) = target.game_folder_for(mod_type) {
        return add_to_games(file, kind, target);
    }
    let pack = target.pack.as_ref().ok_or(ErrorCode::ModpackRequired)?;
    if file.path.is_dir() {
        return add_zipped(file, mod_type, pack);
    }
    let sha512 = file.sha512.as_deref().ok_or(ErrorCode::FileAccess)?;
    let same = same_in_pack(file, mod_type, &pack.path());
    if let Some(same) = same.as_ref().filter(|same| lists(pack, &same.file)) {
        return Ok(Added {
            file_name: same.file.to_string(),
            is_listed: true,
        });
    }
    if let Some((entry, listed)) = file.listed_as(mod_type, pack, sha512)? {
        let put = put_in_pack(pack, &file.path, &listed.name, entry)?;
        // The game doesn't start with a mod that is there twice. The two can be
        // one file under names that only look different.
        if let Some(same) = same
            && same.path.canonicalize().is_ok_and(|same| same != put)
        {
            std::fs::remove_file(same.path)?;
        }
        return Ok(Added {
            file_name: listed.to_string(),
            is_listed: true,
        });
    }
    let file_in_pack = match same {
        Some(same) => same.file,
        None => copy_into_pack(&file.path, mod_type, &file.own_name(), sha512, pack)?,
    };
    Ok(Added {
        file_name: file_in_pack.to_string(),
        is_listed: false,
    })
}

fn copy_into_pack(
    from: &Path,
    mod_type: ModType,
    name: &str,
    sha512: &str,
    pack: &PackDir,
) -> Result<FileInPack> {
    let wanted = FileInPack::new(mod_type, name).ok_or(ErrorCode::InvalidRequest)?;
    let lock = pack.lock()?;
    pack.change(&lock, Reason::AddedFiles);
    let name = put_copy(from, &wanted.folder_in(&pack.path()), &wanted.name, sha512)?;
    Ok(wanted.renamed(name))
}

/// Adds an unzipped pack as the one file that a modpack can share.
fn add_zipped(file: &FoundFile, mod_type: ModType, pack: &PackDir) -> Result<Added> {
    let partial = pack
        .path()
        .join(format!(".{}", uuid::Uuid::new_v4().simple()));
    let added = zip_folder(&file.path, &partial).and_then(|()| {
        let sha512 = hash_file(&partial)?.sha512;
        let name = format!("{}.zip", folder_name(&file.path)?);
        copy_into_pack(&partial, mod_type, &name, &sha512, pack)
    });
    let _ = std::fs::remove_file(&partial);
    Ok(Added {
        file_name: added?.to_string(),
        is_listed: false,
    })
}

/// Whether an entry of the pack installed this file.
fn lists(pack: &PackDir, file: &FileInPack) -> bool {
    let manifest = pack.manifest_or_empty();
    manifest.is_ok_and(|manifest| {
        let mut files = manifest.mods.iter().filter_map(file_of);
        files.any(|listed| listed.key() == file.key())
    })
}

impl FoundFile {
    /// The entry to list the file as in `pack`, and where the file is then.
    /// `None` when no provider has it, or when a file that the pack
    /// doesn't list has that name and would be lost.
    fn listed_as(
        &self,
        mod_type: ModType,
        pack: &PackDir,
        sha512: &str,
    ) -> Result<Option<(InstalledMod, FileInPack)>> {
        let Some(entry) = &self.known else {
            return Ok(None);
        };
        let name = safe_download_file_name(&entry.download_url, &entry.source).ok();
        let Some(file) = name.and_then(|name| FileInPack::new(mod_type, &name)) else {
            return Ok(None);
        };
        if hash_file(&self.path)?.sha512 != sha512 {
            return Err(ErrorCode::LocalFileChanged.into());
        }
        let there = find_file(&file.folder_in(&pack.path()), &file.name);
        let is_foreign = there.is_some_and(|there| {
            !lists(pack, &file)
                && hash_file(&there.path).map_or(true, |there| there.sha512 != sha512)
        });
        Ok((!is_foreign).then(|| (entry.clone(), file)))
    }

    /// The name of a file that no provider has: its own, if every system can
    /// have it, and one that the game loads.
    pub(super) fn own_name(&self) -> String {
        let own = self.path.file_name().unwrap_or_default().to_string_lossy();
        let mut name = own.replace(is_refused_in_names, "_");
        if self.kind == FileKind::Mod && !has_jar_extension(&name) {
            let stem = name
                .rsplit_once('.')
                .map_or(name.as_str(), |(stem, _)| stem);
            name = format!("{stem}.jar");
        }
        if is_portable_file_name(&name) && !name.starts_with('.') {
            return name;
        }
        match self.kind {
            FileKind::Mod => "mod.jar".to_string(),
            _ => "pack.zip".to_string(),
        }
    }
}

fn add_to_games(file: &FoundFile, kind: ContentKind, target: &AddTarget) -> Result<Added> {
    if target.games.is_empty() {
        return Err(ErrorCode::NoGameYet.into());
    }
    let name = file.own_name();
    let mut file_name = name.clone();
    for game in &target.games {
        let folder = game.content_folder(kind);
        file_name = match &file.sha512 {
            Some(sha512) => put_copy(&file.path, &folder, &name, sha512)?,
            None if file.path.is_dir() => put_folder(&file.path, &folder)?,
            None => return Err(ErrorCode::FileAccess.into()),
        };
        let there = find_file(&folder, &file_name).map(|there| there.path);
        game.leave_to_player(&target.mc_folder, there.as_slice())?;
    }
    Ok(Added {
        file_name,
        is_listed: false,
    })
}

/// Makes the archive `to` of what is in `folder`, and of no link that leads out
/// of it.
fn zip_folder(folder: &Path, to: &Path) -> Result<()> {
    let tree = Tree {
        root: folder,
        skip: &|_| false,
        links: Links::Inside,
        never: &[],
        is_lenient: false,
    };
    let mut files = Vec::new();
    tree.walk(&mut |path, source, item| {
        if matches!(item, Item::File(_)) {
            let names: Vec<_> = path.iter().map(|name| name.to_string_lossy()).collect();
            files.push((names.join("/"), source.to_path_buf()));
        }
        Ok(!matches!(item, Item::Link(_)))
    })?;
    files.sort();
    let mut archive = ArchiveWriter::create(to)?;
    for (name, source) in files {
        archive.add(&name, std::fs::File::open(source)?, &GiveUp::default())?;
    }
    archive.finish()
}

/// The name of an unzipped pack, as every system can have it.
fn folder_name(folder: &Path) -> Result<String> {
    let own = folder.file_name().unwrap_or_default().to_string_lossy();
    let name = own.replace(is_refused_in_names, "_");
    if !is_portable_file_name(&name) || name.starts_with('.') {
        return Err(ErrorCode::InvalidRequest.into());
    }
    Ok(name)
}

/// Copies an unzipped pack into `to`, under its name or one with a number.
fn put_folder(from: &Path, to: &Path) -> Result<String> {
    let base = folder_name(from)?;
    std::fs::create_dir_all(to)?;
    let numbered = (2..).map(|number| format!("{base}-{number}"));
    let mut names = std::iter::once(base.clone()).chain(numbered);
    let name = names
        .find(|name| find_file(to, name).is_none())
        .ok_or(ErrorCode::InvalidRequest)?;
    remove_abandoned(to);
    let partial = partial_beside(&to.join(&name))?;
    let copied =
        copy_dir_into(from, &partial).and_then(|()| Ok(std::fs::rename(&partial, to.join(&name))?));
    if copied.is_err() {
        let _ = std::fs::remove_dir_all(&partial);
    }
    copied.map(|()| name)
}
