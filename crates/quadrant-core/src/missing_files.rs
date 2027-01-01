//! The files that an imported modpack still needs and that only the player can
//! get, such as mods whose authors let no app download them. The pack
//! remembers which they are in a hidden file. A file is taken for one of them
//! only when its hash says so.

use std::path::{Path, PathBuf};

use crate::{
    Error, Result,
    archive::relative,
    error::ErrorCode,
    fs::{Hashes, hash_file, is_portable_file_name, write_file_atomically},
    game_dir::GameDir,
    models::ContentKind,
    pack_dir::{MISSING_FILES, PackDir, history::Reason},
    pack_file::missing::{Missing, MissingFile, describe},
    placing::put_copy,
};

/// Notes what the pack in `folder` misses.
pub(crate) fn write(folder: &Path, missing: &[Missing]) -> Result<()> {
    let path = folder.join(MISSING_FILES);
    if missing.is_empty() {
        return match std::fs::remove_file(path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        };
    }
    Ok(write_file_atomically(
        path,
        serde_json::to_vec_pretty(missing)?,
    )?)
}

fn read(folder: &Path) -> Vec<Missing> {
    let Ok(text) = std::fs::read(folder.join(MISSING_FILES)) else {
        return Vec::new();
    };
    serde_json::from_slice(&text).unwrap_or_else(|error| {
        log::warn!("Can't read what {} misses: {error}", folder.display());
        Vec::new()
    })
}

/// How many files the pack `modpack` misses. Asks nobody.
pub fn count(mc_folder: &Path, modpack: &str) -> Result<usize> {
    Ok(read(&PackDir::open(mc_folder, modpack)?.path()).len())
}

/// The files that the pack `modpack` misses. Asks CurseForge what they are.
pub async fn list(mc_folder: &Path, modpack: &str) -> Result<Vec<MissingFile>> {
    describe(&read(&PackDir::open(mc_folder, modpack)?.path())).await
}

/// What came of looking for missing files in a folder.
#[derive(Debug, Default)]
pub struct LookedInto {
    /// The keys of those that the pack has now.
    pub taken: Vec<String>,
    /// Why the first of those that were found can't be taken.
    pub refused: Option<Error>,
}

/// Takes `file` for the one of `wanted` that it is, and returns that one's key.
/// A mod, resource pack or shader goes into the pack, where no entry lists it,
/// and anything else into each of `games`. The file itself stays where it is.
///
/// Fails with [`ErrorCode::WrongFile`] when it is none of them, and with
/// [`ErrorCode::NoGameYet`] when it needs a game and there is none.
pub fn take(
    mc_folder: &Path,
    modpack: &str,
    wanted: &[MissingFile],
    file: &Path,
    games: &[GameDir],
) -> Result<String> {
    let pack = PackDir::open(mc_folder, modpack)?;
    let (found, hashes) = recognize(wanted, file)?.ok_or(ErrorCode::WrongFile)?;
    put(&pack, found, file, &hashes, games)?;
    Ok(found.key.clone())
}

/// [`take`] for every file right in `folder` that is one of `wanted`. The
/// others are left alone, and `folder` isn't looked at again.
pub fn look_into(
    mc_folder: &Path,
    modpack: &str,
    wanted: &[MissingFile],
    folder: &Path,
    games: &[GameDir],
) -> Result<LookedInto> {
    let pack = PackDir::open(mc_folder, modpack)?.as_one(Reason::AddedFiles);
    let mut looked = LookedInto::default();
    for entry in std::fs::read_dir(folder)?.flatten() {
        let file = entry.path();
        match recognize(wanted, &file) {
            Ok(Some((found, hashes))) if !looked.taken.contains(&found.key) => {
                match put(&pack, found, &file, &hashes, games) {
                    Ok(()) => looked.taken.push(found.key.clone()),
                    Err(error) => {
                        log::warn!("Can't take {}: {error:#}", file.display());
                        looked.refused.get_or_insert(error);
                    }
                }
            }
            Ok(_) => {}
            // Another program may just be downloading it.
            Err(error) => log::warn!("Can't look at {}: {error:#}", file.display()),
        }
    }
    Ok(looked)
}

/// Stops asking for the files with these keys.
pub fn leave_out(mc_folder: &Path, modpack: &str, keys: &[String]) -> Result<()> {
    let pack = PackDir::open(mc_folder, modpack)?;
    let _lock = pack.lock()?;
    let mut missing = read(&pack.path());
    missing.retain(|missing| !keys.contains(&missing.key()));
    write(&pack.path(), &missing)
}

/// Which of `wanted` the file is. Only one of the right size is read.
fn recognize<'a>(
    wanted: &'a [MissingFile],
    file: &Path,
) -> Result<Option<(&'a MissingFile, Hashes)>> {
    let metadata = std::fs::metadata(file)?;
    let fits = |wanted: &&MissingFile| {
        wanted.can_be_taken() && (wanted.size == 0 || wanted.size == metadata.len())
    };
    if !metadata.is_file() || !wanted.iter().any(|wanted| fits(&wanted)) {
        return Ok(None);
    }
    let hashes = hash_file(file)?;
    let is_it = |wanted: &&MissingFile| {
        let sha1 = wanted.sha1.as_deref();
        sha1.is_some_and(|sha1| sha1.eq_ignore_ascii_case(&hashes.sha1))
    };
    let found = wanted.iter().filter(fits).find(is_it);
    Ok(found.map(|found| (found, hashes)))
}

fn put(
    pack: &PackDir,
    found: &MissingFile,
    file: &Path,
    hashes: &Hashes,
    games: &[GameDir],
) -> Result<()> {
    let own_name = || {
        file.file_name()
            .map(|name| name.to_string_lossy().into_owned())
    };
    let name = Some(found.file_name.clone())
        .filter(|name| is_portable_file_name(name))
        .or_else(|| own_name().filter(|name| is_portable_file_name(name)))
        .ok_or(ErrorCode::InvalidRequest)?;
    let folder = found.folder.as_deref().unwrap_or_default();
    let (first, rest) = folder.split_once('/').unwrap_or((folder, ""));
    let is_mod = first.eq_ignore_ascii_case("mods");
    let kinds = ContentKind::ALL.into_iter();
    let is_in_pack = is_mod || kinds.map(ContentKind::folder).any(|it| it == folder);
    let within = if is_mod { rest } else { folder };
    let within = if within.is_empty() {
        PathBuf::new()
    } else {
        relative(within)?.ok_or(ErrorCode::InvalidRequest)?
    };

    let lock = pack.lock()?;
    if is_in_pack {
        pack.change(&lock, Reason::AddedFiles);
        put_copy(file, &pack.path().join(within), &name, &hashes.sha512)?;
    } else {
        if games.is_empty() {
            return Err(ErrorCode::NoGameYet.into());
        }
        for game in games {
            put_copy(file, &game.root().join(&within), &name, &hashes.sha512)?;
        }
    }
    let mut missing = read(&pack.path());
    missing.retain(|missing| missing.key() != found.key);
    write(&pack.path(), &missing)?;
    drop(lock);
    log::info!("Took {} for {}", file.display(), found.key);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::ModType,
        providers::FileRef,
        test_support::{seed_pack, setup_mc_folder},
    };

    fn missing(path: &str, contents: &[u8]) -> Missing {
        Missing::Elsewhere {
            path: path.to_string(),
            sha1: Hashes::of(contents).sha1,
            size: contents.len() as u64,
            is_optional: false,
        }
    }

    #[tokio::test]
    async fn only_a_file_with_the_right_hash_is_taken() {
        let (dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, vec![], &[]);
        let pack = mc_folder.join("modpacks/alpha");
        write(
            &pack,
            &[
                missing("mods/a.jar", b"right"),
                missing("resourcepacks/r.zip", b"pack"),
                missing("config/c.toml", b"settings"),
            ],
        )
        .unwrap();
        let wanted = list(&mc_folder, "alpha").await.unwrap();
        assert_eq!(wanted[0].mod_type, ModType::Mod);

        let downloads = dir.path().join("Downloads");
        std::fs::create_dir(&downloads).unwrap();
        let wrong = downloads.join("a.jar");
        std::fs::write(&wrong, "wrong").unwrap();
        let error = take(&mc_folder, "alpha", &wanted, &wrong, &[]).unwrap_err();
        assert_eq!(ErrorCode::classify(&error), Some(ErrorCode::WrongFile));
        assert_eq!(count(&mc_folder, "alpha").unwrap(), 3);

        // Browsers number a second download.
        std::fs::write(downloads.join("a (1).jar"), "right").unwrap();
        std::fs::write(downloads.join("other.zip"), "pack").unwrap();
        std::fs::write(downloads.join("c.toml"), "settings").unwrap();
        let games = [GameDir::minecraft(&mc_folder)];
        let looked = look_into(&mc_folder, "alpha", &wanted, &downloads, &games).unwrap();
        assert!(looked.refused.is_none());
        let mut taken = looked.taken;
        taken.sort();
        assert_eq!(
            taken,
            ["config/c.toml", "mods/a.jar", "resourcepacks/r.zip"]
        );
        assert_eq!(std::fs::read(pack.join("a.jar")).unwrap(), b"right");
        assert_eq!(
            std::fs::read(pack.join("resourcepacks/r.zip")).unwrap(),
            b"pack"
        );
        assert!(!mc_folder.join("resourcepacks").exists());
        assert_eq!(
            std::fs::read(mc_folder.join("config/c.toml")).unwrap(),
            b"settings"
        );
        assert_eq!(count(&mc_folder, "alpha").unwrap(), 0);
        assert!(!pack.join(MISSING_FILES).exists());
        assert!(
            downloads.join("a (1).jar").exists(),
            "the file is only copied"
        );
    }

    #[test]
    fn a_file_never_lands_outside_of_the_pack() {
        let (dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, vec![], &[]);
        let file = dir.path().join("a.jar");
        std::fs::write(&file, "right").unwrap();
        let wanted = [missing("mods/../../../a.jar", b"right").unnamed()];
        let error = take(&mc_folder, "alpha", &wanted, &file, &[]).unwrap_err();
        assert_eq!(ErrorCode::classify(&error), Some(ErrorCode::UnsafeArchive));
    }

    #[test]
    fn what_is_left_out_is_not_asked_for_again() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, vec![], &[]);
        let numbers = FileRef {
            project: 1,
            file: 2,
        };
        let curseforge = Missing::CurseForge {
            numbers,
            is_optional: false,
        };
        let pack = mc_folder.join("modpacks/alpha");
        write(&pack, &[curseforge, missing("mods/a.jar", b"a")]).unwrap();
        leave_out(&mc_folder, "alpha", &["curseforge:1:2".to_string()]).unwrap();
        assert_eq!(read(&pack), [missing("mods/a.jar", b"a")]);
    }
}
