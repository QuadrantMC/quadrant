use std::{fs, io::Write as _};

use super::*;
use crate::{
    game_dir::placed::tests::{Game, entry, is_cut_short},
    models::{InstalledMod, ModSource, ModType},
    test_support::seed_pack_named,
};

fn zip(path: &Path, file: &str, text: &str) {
    let mut zip = zip::ZipWriter::new(fs::File::create(path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file(file, options).unwrap();
    zip.write_all(text.as_bytes()).unwrap();
    zip.finish().unwrap();
}

const NOW: &str = r#"{"world_version": 5141, "pack_version":
    {"resource_major": 104, "resource_minor": 0, "data_major": 129, "data_minor": 0}}"#;
const FOR_NOW: &str = r#"{"pack": {"min_format": 90, "max_format": 104}}"#;

/// Has the modpack `pack` have these resource packs, with their `pack.mcmeta`,
/// and shaders. A file's project is its name up to the first space.
fn seed(game: &Game, resource_packs: &[(&str, &str)], shaders: &[&str]) {
    let project = |name: &str| name.split([' ', '.']).next().unwrap().to_string();
    let resource = resource_packs
        .iter()
        .map(|(name, _)| entry(ModType::ResourcePack, &project(name), name));
    let shader = shaders
        .iter()
        .map(|name| entry(ModType::ShaderPack, &project(name), name));
    game.pack("pack", resource.chain(shader).collect(), &[]);
    for folder in ["resourcepacks", "shaderpacks"] {
        fs::create_dir_all(game.root().join("modpacks/pack").join(folder)).unwrap();
    }
    let folder = game.root().join("modpacks/pack");
    for (name, about) in resource_packs {
        zip(
            &folder.join("resourcepacks").join(name),
            "pack.mcmeta",
            about,
        );
    }
    for name in shaders {
        fs::write(folder.join("shaderpacks").join(name), name).unwrap();
    }
}

struct Version {
    minecraft: &'static str,
    /// `version.json` of the game's jar.
    about: Option<&'static str>,
    loader: Option<ModLoader>,
}

const FABRIC: Version = Version {
    minecraft: "26.4.1",
    about: Some(NOW),
    loader: Some(ModLoader::Fabric),
};

/// What happens before the game of this version starts.
fn start(game: &Game, version: &Version) -> Result<()> {
    let jar = game.root().join("client.jar");
    match version.about {
        Some(about) => zip(&jar, "version.json", about),
        None => zip(&jar, "a.class", ""),
    }
    game.refresh();
    game.game_dir().choose_new_content(
        game.root(),
        GameVersion {
            minecraft: version.minecraft,
            client_jar: &jar,
            loader: version.loader,
        },
    )
}

fn text(game: &Game, file: &str) -> Option<String> {
    fs::read_to_string(game.root().join(file)).ok()
}

#[test]
fn what_is_new_is_switched_on_once() {
    let game = Game::new();
    seed(&game, &[("Look.zip", FOR_NOW)], &["Glow.zip", "Shine.zip"]);
    game.apply("pack");
    assert_eq!(text(&game, "options.txt"), None);
    for _ in 0..2 {
        start(&game, &FABRIC).unwrap();
        assert_eq!(
            text(&game, "options.txt").unwrap(),
            "version:5141\nresourcePacks:[\"file/Look.zip\"]\n"
        );
        assert_eq!(
            text(&game, IRIS).unwrap(),
            "enableShaders=true\nshaderPack=Glow.zip\n"
        );
        assert_eq!(text(&game, OCULUS), None);
    }

    // The player turned both off, and an update doesn't turn them on.
    game.write(
        "options.txt",
        "version:5141\r\nresourcePacks:[\"vanilla\"]\r\nfov:0.0\r\n",
    );
    game.write(IRIS, "shaderPack=\n");
    start(&game, &FABRIC).unwrap();
    seed(
        &game,
        &[("Look 2.zip", FOR_NOW), ("New.zip", FOR_NOW)],
        &["Glow 2.zip"],
    );
    start(&game, &FABRIC).unwrap();
    assert_eq!(
        text(&game, "options.txt").unwrap(),
        "version:5141\r\nresourcePacks:[\"vanilla\",\"file/New.zip\"]\r\nfov:0.0\r\n"
    );
    assert_eq!(text(&game, IRIS).unwrap(), "shaderPack=\n");
}

#[test]
fn what_was_on_when_its_modpack_went_is_on_when_it_is_back() {
    let game = Game::new();
    seed(&game, &[("Look.zip", FOR_NOW), ("Off.zip", FOR_NOW)], &[]);
    game.apply("pack");
    start(&game, &FABRIC).unwrap();
    // The player turns one off. The game forgets a pack whose file is gone.
    game.write("options.txt", "resourcePacks:[\"file/Look.zip\"]\n");
    game.unapply();
    game.write("options.txt", "resourcePacks:[]\n");
    game.apply("pack");
    start(&game, &FABRIC).unwrap();
    assert_eq!(
        text(&game, "options.txt").unwrap(),
        "resourcePacks:[\"file/Look.zip\"]\n"
    );
}

#[test]
fn a_shader_the_player_chose_stays() {
    let chosen = |before: &str, own: &str| {
        let game = Game::new();
        seed(&game, &[], &["Glow.zip"]);
        game.write(&format!("shaderpacks/{own}"), "own");
        game.write(OCULUS, before);
        game.apply("pack");
        start(&game, &FABRIC).unwrap();
        assert_eq!(text(&game, IRIS), None);
        text(&game, OCULUS).unwrap()
    };
    for same in [
        "shaderPack=My\\ Own.zip\n",
        "enableShaders=false\nshaderPack=\n",
    ] {
        assert_eq!(chosen(same, "My Own.zip"), same);
    }
    for none in [
        "shaderPack=\n",
        "shaderPack=(internal)\n",
        "shaderPack=Gone.zip\n",
    ] {
        assert_eq!(chosen(none, "My Own.zip"), "shaderPack=Glow.zip\n");
    }
}

#[test]
fn a_shader_waits_for_a_loader() {
    let game = Game::new();
    seed(&game, &[], &["Glow.zip"]);
    game.apply("pack");
    let none = Version {
        loader: None,
        ..FABRIC
    };
    start(&game, &none).unwrap();
    assert!(!game.root().join("config").exists());
    let forge = Version {
        loader: Some(ModLoader::Forge),
        ..FABRIC
    };
    start(&game, &forge).unwrap();
    assert_eq!(
        text(&game, OCULUS).unwrap(),
        "enableShaders=true\nshaderPack=Glow.zip\n"
    );
}

/// What each version of the game reads of a pack, and that it drops one that is
/// for another version unless both lists have it.
#[test]
fn a_resource_pack_for_another_version_is_switched_on_as_such() {
    let versions = [
        ("1.12.2", None),
        ("1.13.2", None),
        (
            "1.16.5",
            Some(r#"{"world_version": 2586, "pack_version": 6}"#),
        ),
        (
            "1.20.1",
            Some(r#"{"world_version": 3465, "pack_version": {"resource": 15, "data": 15}}"#),
        ),
        (
            "1.21.1",
            Some(r#"{"world_version": 3955, "pack_version": {"resource": 34, "data": 48}}"#),
        ),
        ("26.4.1", Some(NOW)),
    ];
    let packs = [
        (r#"{"pack": {"pack_format": 4}}"#, vec!["1.13.2"]),
        (r#"{"pack": {"pack_format": 6}}"#, vec!["1.16.5"]),
        (
            r#"{"pack": {"pack_format": 15, "supported_formats": [15, 40]}}"#,
            vec!["1.20.1", "1.21.1"],
        ),
        (
            r#"{"pack": {"pack_format": 34, "supported_formats":
                {"min_inclusive": 15, "max_inclusive": 34}, "min_format": 15, "max_format": 104}}"#,
            vec!["1.21.1", "26.4.1"],
        ),
        (
            r#"{"pack": {"min_format": [104, 1], "max_format": [105, 0]}}"#,
            vec![],
        ),
        // As Faithful for 1.21.1 has it.
        (
            r#"{"pack": {"pack_format": 34, "supported_formats":
                {"min_inclusive": 34, "max_inclusive": 33}}}"#,
            vec!["1.21.1"],
        ),
        (
            r#"{"pack": {"pack_format": 34, "supported_formats": 34}}"#,
            vec!["1.21.1"],
        ),
    ];
    for (about, fits) in packs {
        for (minecraft, version) in versions {
            let game = Game::new();
            seed(&game, &[("A.zip", about)], &[]);
            game.write("options.txt", "fov:0.0");
            game.apply("pack");
            let version = Version {
                minecraft,
                about: version,
                loader: None,
            };
            start(&game, &version).unwrap();
            let expected = match (minecraft, fits.contains(&minecraft)) {
                ("1.12.2", _) => {
                    "resourcePacks:[\"A.zip\"]\nincompatibleResourcePacks:[\"A.zip\"]\n"
                }
                (_, true) => "resourcePacks:[\"file/A.zip\"]\n",
                (_, false) => {
                    "resourcePacks:[\"file/A.zip\"]\nincompatibleResourcePacks:[\"file/A.zip\"]\n"
                }
            };
            let options = text(&game, "options.txt").unwrap();
            assert_eq!(
                options,
                format!("fov:0.0\n{expected}"),
                "{minecraft}: {about}"
            );
        }
    }
}

#[test]
fn options_that_cant_be_read_stay_as_they_are() {
    let game = Game::new();
    seed(&game, &[("Look.zip", FOR_NOW)], &["Glow.zip"]);
    let broken = "resourcePacks:[\"vanilla\"\nfov:0.0\n";
    game.write("options.txt", broken);
    game.apply("pack");
    assert!(start(&game, &FABRIC).is_err());
    assert_eq!(text(&game, "options.txt").unwrap(), broken);
    assert!(text(&game, IRIS).unwrap().contains("Glow.zip"));

    // It is new until it was switched on.
    game.write("options.txt", "resourcePacks:\n");
    start(&game, &FABRIC).unwrap();
    assert_eq!(
        text(&game, "options.txt").unwrap(),
        "resourcePacks:[\"file/Look.zip\"]\n"
    );
}

#[test]
fn switching_on_can_be_cut_short() {
    for steps in 0.. {
        let game = Game::new();
        seed(&game, &[("Look.zip", FOR_NOW)], &["Glow.zip"]);
        game.apply("pack");
        let was_cut_short = is_cut_short(steps, || start(&game, &FABRIC).unwrap());
        start(&game, &FABRIC).unwrap();
        assert_eq!(
            text(&game, "options.txt").unwrap(),
            "version:5141\nresourcePacks:[\"file/Look.zip\"]\n"
        );
        assert!(
            text(&game, IRIS)
                .unwrap()
                .ends_with("\nshaderPack=Glow.zip\n")
        );
        if !was_cut_short {
            assert_eq!(steps, 3);
            break;
        }
    }
}

/// A file is the same thing when it becomes known, is told apart by nobody for a
/// while or is from the other provider.
#[test]
fn what_the_player_turned_off_stays_off_whoever_it_is_from() {
    let game = Game::new();
    let packs = [("Look.zip", FOR_NOW)];
    seed(&game, &packs, &["Glow.zip"]);
    let list = |source: Option<ModSource>| {
        let listed = |mod_type, id: &str, file: &str| InstalledMod {
            source: source.clone().unwrap_or(ModSource::Modrinth),
            ..entry(mod_type, id, file)
        };
        let mods = vec![
            listed(ModType::ResourcePack, "look", "Look.zip"),
            listed(ModType::ShaderPack, "glow", "Glow.zip"),
        ];
        let mods = if source.is_some() { mods } else { Vec::new() };
        seed_pack_named(game.root(), "pack", mods, &[]);
    };
    list(None);
    game.apply("pack");
    start(&game, &FABRIC).unwrap();
    assert!(text(&game, IRIS).unwrap().contains("Glow.zip"));

    let options = "version:5141\nresourcePacks:[\"vanilla\"]\n";
    let shaders = "enableShaders=true\nshaderPack=\n";
    game.write("options.txt", options);
    game.write(IRIS, shaders);
    let stays_off = || {
        for _ in 0..2 {
            start(&game, &FABRIC).unwrap();
            assert_eq!(text(&game, "options.txt").unwrap(), options);
            assert_eq!(text(&game, IRIS).unwrap(), shaders);
        }
    };
    for source in [
        Some(ModSource::Modrinth),
        Some(ModSource::CurseForge),
        None,
        Some(ModSource::Modrinth),
    ] {
        list(source);
        stays_off();
    }
    let manifest = game.root().join("modpacks/pack/modConfigV2.json");
    let before = fs::read(&manifest).unwrap();
    fs::write(&manifest, "{").unwrap();
    stays_off();
    fs::write(&manifest, before).unwrap();
    stays_off();
    // Renamed by hand, and only its bytes say what it is.
    list(None);
    stays_off();
    let look = |name: &str| game.root().join("modpacks/pack/resourcepacks").join(name);
    fs::rename(look("Look.zip"), look("Renamed.zip")).unwrap();
    stays_off();
}

/// Some keep one file of settings for several games.
#[cfg(unix)]
#[test]
fn settings_behind_a_link_are_written_where_they_are() {
    let game = Game::new();
    seed(&game, &[("Look.zip", FOR_NOW)], &["Glow.zip"]);
    let files = ["options.txt", IRIS];
    fs::create_dir_all(game.root().join("config")).unwrap();
    for (n, file) in files.iter().enumerate() {
        let shared = game.root().join(format!("shared-{n}"));
        fs::write(&shared, "other:1\n").unwrap();
        std::os::unix::fs::symlink(&shared, game.root().join(file)).unwrap();
    }
    game.apply("pack");
    start(&game, &FABRIC).unwrap();
    seed(&game, &[("Look 2.zip", FOR_NOW)], &["Glow 2.zip"]);
    start(&game, &FABRIC).unwrap();
    for (n, file) in files.iter().enumerate() {
        assert!(game.root().join(file).is_symlink(), "{file}");
        let shared = text(&game, &format!("shared-{n}")).unwrap();
        assert!(shared.starts_with("other:1\n"), "{shared}");
        assert!(shared.contains(" 2.zip"), "{shared}");
    }
}
