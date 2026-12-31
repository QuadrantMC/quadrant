//! Where a pack's own files go: its mods, resource packs and shaders to the
//! modpack, the rest to the game.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use futures::StreamExt as _;

use super::super::DOWNLOAD_CONCURRENCY;
use crate::{
    Result,
    archive::{Archive, relative},
    download::get_file,
    game_dir::placed,
    give_up::GiveUp,
    identify::FileKind,
    models::FileInPack,
    on_off,
    pack_dir::{files::is_of_a_pack, is_own_file},
    pack_file::{PackFile, contents::OtherFile},
};

#[derive(Debug, PartialEq)]
enum Place {
    /// A path in the modpack's folder, whose top is the game's `mods`.
    Pack(String),
    /// A path in the game's own folder.
    Game(String),
    Nowhere,
}

impl Place {
    /// For a path in the game's folder.
    fn of(path: &str) -> Self {
        let (folder, rest) = path.split_once('/').unwrap_or((path, ""));
        if let Some(file) = content(path) {
            return Self::Pack(file.to_string());
        }
        if path.eq_ignore_ascii_case(placed::FILE) {
            return Self::Nowhere;
        }
        if !folder.eq_ignore_ascii_case("mods") {
            return Self::Game(path.to_string());
        }
        let name = rest.split('/').next().unwrap_or_default();
        if name.is_empty() || is_own_file(name) {
            return Self::Nowhere;
        }
        Self::Pack(rest.to_string())
    }
}

/// The resource pack or shader that a path in a game's folder is and that a
/// modpack can have. An unzipped one stays the game's.
fn content(path: &str) -> Option<FileInPack> {
    FileInPack::read(path)
        .filter(|file| file.kind.is_some() && is_of_a_pack(file.mod_type(), &file.name))
}

/// Takes what the archive of `file` brings to `pack` and `game`, but no file
/// that is `listed`, since those are what the providers have. Returns how many
/// files there are for a game when there is none.
pub(super) fn unpack(
    file: &PackFile,
    listed: &HashSet<String>,
    pack: &Path,
    game: Option<&Path>,
    give_up: &GiveUp,
) -> Result<usize> {
    let mut archive = Archive::open(&file.path)?;
    if file.kind == FileKind::QuadrantPack {
        let place = |path: &str| {
            let is_at_the_top = !path.contains('/') && !is_own_file(path);
            let file = content(path).map(|file| file.to_string());
            file.or_else(|| is_at_the_top.then(|| path.to_string()))
        };
        archive.unpack(pack, place, give_up)?;
        return Ok(0);
    }
    let mut left_out = 0;
    for folder in &file.overrides {
        let place = |path: &str| path.strip_prefix(folder.as_str()).map(Place::of);
        archive.unpack(
            pack,
            |path| match place(path)? {
                Place::Pack(path) => {
                    let name = path.to_lowercase();
                    let is_listed = listed.contains(on_off::read_name(&name).0);
                    (!is_listed).then_some(path)
                }
                Place::Game(_) | Place::Nowhere => None,
            },
            give_up,
        )?;
        let for_game = |path: &str| match place(path)? {
            Place::Game(path) => Some(path),
            Place::Pack(_) | Place::Nowhere => None,
        };
        match game {
            Some(game) => {
                archive.unpack(game, for_game, give_up)?;
            }
            None => {
                let entries = archive.entries().iter();
                left_out += entries
                    .filter(|entry| for_game(&entry.path).is_some())
                    .count();
            }
        }
    }
    Ok(left_out)
}

/// Downloads `files` to where they go in `pack` and `game`. Returns how many
/// were left out because there is no game.
pub(super) async fn download_others(
    files: &[OtherFile],
    pack: &Path,
    game: Option<&Path>,
    give_up: &GiveUp,
    done: impl Fn(u64),
) -> Result<usize> {
    let mut downloads = Vec::new();
    let mut left_out = 0;
    for file in files {
        let (folder, path) = match Place::of(&file.path) {
            Place::Pack(path) => (pack, path),
            Place::Game(path) => match game {
                Some(game) => (game, path),
                None => {
                    left_out += 1;
                    continue;
                }
            },
            Place::Nowhere => continue,
        };
        let Some(path) = relative(&path)? else {
            log::warn!("Leaving out {path:?}, which not every system can have");
            continue;
        };
        downloads.push(download_to(file, folder.join(path), give_up.clone()));
    }
    let skipped = (files.len() - downloads.len()) as u64;
    let mut downloads = futures::stream::iter(downloads).buffer_unordered(DOWNLOAD_CONCURRENCY);
    let mut finished = skipped;
    while let Some(result) = downloads.next().await {
        result?;
        finished += 1;
        done(finished);
    }
    Ok(left_out)
}

async fn download_to(file: &OtherFile, to: PathBuf, give_up: GiveUp) -> Result<()> {
    let downloaded = get_file(file.file.clone(), |_| {}).await?;
    tokio::task::spawn_blocking(move || {
        let _writing = give_up.writing()?;
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::copy(downloaded, to)?;
        Ok(())
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_the_mods_folder_go_to_the_pack() {
        let pack = |path: &str| Place::Pack(path.to_string());
        let game = |path: &str| Place::Game(path.to_string());
        assert_eq!(Place::of("mods/a.jar"), pack("a.jar"));
        assert_eq!(Place::of("Mods/a/b.txt"), pack("a/b.txt"));
        assert_eq!(Place::of("config/mods/a.txt"), game("config/mods/a.txt"));
        assert_eq!(Place::of("options.txt"), game("options.txt"));
        assert_eq!(
            Place::of("resourcepacks/Look.zip"),
            pack("resourcepacks/Look.zip")
        );
        assert_eq!(
            Place::of("ShaderPacks/Glow.zip.disabled"),
            pack("shaderpacks/Glow.zip.disabled")
        );
        for games in [
            "resourcepacks/Unzipped/pack.mcmeta",
            "resourcepacks/deep/Look.zip",
            "shaderpacks/Glow.zip.txt",
            "shaderpacks/.Glow.zip",
        ] {
            assert_eq!(Place::of(games), game(games));
        }
        for nowhere in [
            "mods",
            "mods/.quadrantMissing.json",
            "mods/MODCONFIGV2.json",
            ".quadrantContent.json",
        ] {
            assert_eq!(Place::of(nowhere), Place::Nowhere, "{nowhere}");
        }
    }
}
