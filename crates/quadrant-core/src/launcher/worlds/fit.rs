//! What a world would lose in another game: blocks of mods that aren't there,
//! or everything a newer Minecraft wrote.

use std::{collections::BTreeMap, path::Path};

use serde::Serialize;

use super::{level::Level, world_path};
use crate::{
    Result,
    archive::Archive,
    jar::{about::About, has_jar_extension},
    launcher::manifest::{VersionList, is_older},
    models::{ModLoader, Side},
};

/// What to warn of before a world is copied. Nothing of it keeps the copy from
/// being made.
#[derive(Serialize, Debug, Clone, Default, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorldFit {
    /// The Minecraft version of the world, where the other game's is older. It
    /// most likely can't open the world.
    pub newer_world: Option<String>,
    /// The same, where the other game's is newer. It changes the world, which
    /// then can't go back.
    pub older_world: Option<String>,
    /// The names of the mods that only the world's own game has, except for
    /// those that do nothing to worlds.
    pub missing_mods: Vec<String>,
}

/// Compares the game that a world is in with another one, which has the
/// Minecraft version `to_version`. Releases are compared without `versions`.
pub fn fit(
    game_folder: &Path,
    folder: &str,
    to_game: &Path,
    to_version: &str,
    versions: Option<&VersionList>,
) -> Result<WorldFit> {
    let world = Level::open(&world_path(game_folder, folder)?)?;
    let mut fit = WorldFit::default();
    if let Some(version) = world.version() {
        if came_before(to_version, &version, versions) {
            fit.newer_world = Some(version);
        } else if came_before(&version, to_version, versions) {
            fit.older_world = Some(version);
        }
    }
    let there = mods(&to_game.join("mods"));
    fit.missing_mods = mods(&game_folder.join("mods"))
        .into_iter()
        .filter(|(id, _)| !there.contains_key(id))
        .map(|(_, name)| name)
        .collect();
    fit.missing_mods.sort_by_key(|name| name.to_lowercase());
    Ok(fit)
}

fn came_before(version: &str, than: &str, versions: Option<&VersionList>) -> bool {
    let released = |id: &str| Some(versions?.find(id).ok()?.release_time);
    match released(version).zip(released(than)) {
        Some((version, than)) => version < than,
        None => is_older(version, than),
    }
}

/// The names of the mods in a folder by their ids. One that doesn't say what it
/// is goes by its file.
fn mods(folder: &Path) -> BTreeMap<String, String> {
    let mut mods = BTreeMap::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        if !has_jar_extension(&file_name) {
            continue;
        }
        match about(&entry.path()) {
            Some(about) if about.is_empty() => {
                mods.insert(file_name.clone(), file_name);
            }
            Some(about) => mods.extend(about),
            None => {}
        }
    }
    mods
}

/// The ids and names of the mods in a jar, or `None` if they only are for what
/// a player sees and hears.
fn about(jar: &Path) -> Option<Vec<(String, String)>> {
    let mut archive = Archive::open(jar).ok();
    let about = archive
        .as_mut()
        .and_then(|archive| About::read(archive, ModLoader::Unknown))
        .unwrap_or_default();
    let mods = about.mods.iter();
    let names = mods.map(|it| (it.id.clone(), it.name().to_string()));
    let is_client = about.side == Some(Side::Client) || about.seems_client;
    (!is_client).then(|| names.collect())
}

#[cfg(test)]
mod tests {
    use super::super::tests::make_world;
    use super::*;
    use crate::test_support::zip_of;
    use tempfile::tempdir;

    fn jar(game: &Path, name: &str, file: &str, contents: &str) {
        let mods = game.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join(name), zip_of(&[(file, contents.as_bytes())])).unwrap();
    }

    #[test]
    fn mods_are_compared_by_what_they_are_and_not_by_their_files() {
        let (game, other) = (tempdir().unwrap(), tempdir().unwrap());
        make_world(game.path(), "Hill", "Hill", "1.21.1");
        let create = |name| {
            format!(
                "modLoader=\"javafml\"\n[[mods]] # one\nmodId = \"create\"\ndisplayName='{name}'\n[[dependencies.create]]\nmodId=\"forge\"\n"
            )
        };
        jar(
            game.path(),
            "create-1.jar",
            "META-INF/mods.toml",
            &create("Create"),
        );
        jar(
            other.path(),
            "Create 2.jar",
            "META-INF/neoforge.mods.toml",
            &create("Create"),
        );
        jar(
            game.path(),
            "a.jar",
            "fabric.mod.json",
            r#"{"id": "terralith", "name": "Terralith"}"#,
        );
        jar(
            game.path(),
            "sodium.jar",
            "fabric.mod.json",
            r#"{"id": "sodium", "environment": "client"}"#,
        );
        jar(
            game.path(),
            "q.jar",
            "quilt.mod.json",
            r#"{"quilt_loader": {"id": "quark", "metadata": {"name": "Quark"}}}"#,
        );
        jar(
            game.path(),
            "old.jar",
            "mcmod.info",
            r#"[{"modid": "ic2", "name": "Industrial"}]"#,
        );
        jar(
            game.path(),
            "b.jar.disabled",
            "fabric.mod.json",
            r#"{"id": "off"}"#,
        );
        std::fs::write(game.path().join("mods/broken.jar"), "no zip").unwrap();

        let compared = fit(game.path(), "Hill", other.path(), "1.21.1", None).unwrap();
        let expected = ["broken.jar", "Industrial", "Quark", "Terralith"];
        assert_eq!(compared.missing_mods, expected);
        assert_eq!((compared.newer_world, compared.older_world), (None, None));
        let same = fit(game.path(), "Hill", game.path(), "1.21.1", None).unwrap();
        assert_eq!(same, WorldFit::default());
    }

    #[test]
    fn an_older_game_is_told_from_a_newer_one() {
        let game = tempdir().unwrap();
        make_world(game.path(), "Hill", "Hill", "1.21.1");
        make_world(game.path(), "Snap", "Snap", "24w14a");
        let list: VersionList = serde_json::from_value(serde_json::json!({
            "latest": { "release": "1.21.1", "snapshot": "24w14a" },
            "versions": [
                { "id": "1.21.1", "type": "release", "url": "", "sha1": "", "releaseTime": "2024-08-08T12:24:45+00:00" },
                { "id": "24w14a", "type": "snapshot", "url": "", "sha1": "", "releaseTime": "2024-04-03T11:49:39+00:00" }
            ]
        }))
        .unwrap();
        let fit = |world, version, list| {
            let fit = fit(game.path(), world, game.path(), version, list).unwrap();
            (fit.newer_world.is_some(), fit.older_world.is_some())
        };
        assert_eq!(fit("Hill", "1.20.4", None), (true, false));
        assert_eq!(fit("Hill", "26.1", None), (false, true));
        assert_eq!(fit("Snap", "1.21.1", None), (false, false), "nobody knows");
        assert_eq!(fit("Snap", "1.21.1", Some(&list)), (false, true));
        assert_eq!(fit("Hill", "24w14a", Some(&list)), (true, false));
    }
}
