use tempfile::TempDir;

use super::*;

fn game(files: &[&str]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for file in files {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "12345").unwrap();
    }
    dir
}

fn parts(game: &Path) -> Vec<(ExportPart, u64)> {
    let parts = find_parts(game, &mut || Ok(())).unwrap().into_iter();
    parts.map(|choice| (choice.part, choice.bytes)).collect()
}

fn names(game: &Path, parts: impl IntoIterator<Item = ExportPart>) -> Vec<String> {
    let parts = parts.into_iter().collect();
    let files = find_files(game, &parts, &mut || Ok(())).unwrap();
    files.into_iter().map(|file| file.name).collect()
}

fn all(game: &Path) -> Vec<ExportPart> {
    parts(game).into_iter().map(|(part, _)| part).collect()
}

fn world(name: &str) -> ExportPart {
    ExportPart::World(name.into())
}

fn other(name: &str) -> ExportPart {
    ExportPart::Other(name.into())
}

#[test]
fn half_a_copy_of_a_pack_is_in_no_export() {
    let game = game(&[
        "resourcepacks/pack/pack.mcmeta",
        "resourcepacks/.quadrant-1.part/pack.mcmeta",
        "resourcepacks/.pack.zip.12.0.tmp",
        "shaderpacks/.quadrant-2.part/shaders/a.fsh",
    ]);
    assert_eq!(parts(game.path()), [(ExportPart::ResourcePacks, 5)]);
}

#[test]
fn every_file_belongs_to_a_part() {
    let game = game(&[
        "saves/Home/level.dat",
        "saves/Away/level.dat",
        "saves/Away/region/r.0.0.mca",
        "mods/mod.jar",
        "config/mod.toml",
        "defaultconfigs/mod.toml",
        "resourcepacks/pack.zip",
        "shaderpacks/pack.zip",
        "screenshots/one.png",
        "backups/2026-12-31_10-00-00_Home.zip",
        "backups/automatic/2026-12-31_10-00-00_Away.zip",
        "options.txt",
        "optionsof.txt",
        "servers.dat",
        "command_history.txt",
        "journeymap/map.bin",
        "mods-backup-1/old.jar",
    ]);
    let parts = parts(game.path());
    let unusual = parts.iter().filter(|(part, _)| !part.is_usual());
    let unusual: Vec<_> = unusual.map(|(part, _)| part.clone()).collect();
    assert_eq!(
        unusual,
        [
            ExportPart::Screenshots,
            ExportPart::WorldBackups,
            other("command_history.txt"),
            other("mods-backup-1")
        ]
    );
    assert_eq!(
        parts,
        [
            (world("Away"), 10),
            (world("Home"), 5),
            (ExportPart::Mods, 5),
            (ExportPart::Config, 10),
            (ExportPart::ResourcePacks, 5),
            (ExportPart::ShaderPacks, 5),
            (ExportPart::Screenshots, 5),
            (ExportPart::WorldBackups, 10),
            (ExportPart::GameOptions, 15),
            (other("command_history.txt"), 5),
            (other("journeymap"), 5),
            (other("mods-backup-1"), 5),
        ]
    );
    assert_eq!(
        names(game.path(), [world("Home"), ExportPart::Config]),
        [
            "config/mod.toml",
            "defaultconfigs/mod.toml",
            "saves/Home/level.dat"
        ]
    );
    assert!(names(game.path(), []).is_empty());
}

#[test]
fn what_lets_others_sign_in_as_the_user_never_is_in_it() {
    let game = game(&[
        "logs/latest.log",
        "crash-reports/crash.txt",
        "hs_err_pid12.log",
        "replay_pid12.log",
        "java_pid12.hprof",
        "core",
        "javacore.20261231.12.0001.txt",
        "heapdump.20261231.12.0001.phd",
        "Snap.20261231.12.0001.trc",
        "launcher_accounts.json",
        "launcher_accounts_microsoft_store.json",
        "essential/microsoft_accounts.json",
        "essential/config.toml",
        "config/ias.json",
        "reauth.toml",
        "reauth-1.toml.bak",
        ".ReAuth.cfg",
        "launcher_msa_credentials.bin",
        "config/bank_accounts.snbt",
        "mods/ReAuth-1.jar",
        "mods/BankAccounts-1.jar",
        "resourcepacks/Bank/gui/accounts.json",
        "config/IAS_DO_NOT_SEND_TO_ANYONE/a.json",
        "mods/quadrantSync.json",
        "mods/.modConfig.json.1.2.tmp",
        "mods/.quadrant-install-1/partial.jar",
        "mods/.index/mod.pw.toml",
        "config/logs/mod.txt",
        "saves/Our accounts/level.dat",
    ]);
    let everything = all(game.path());
    let expected = [
        world("Our accounts"),
        ExportPart::Mods,
        ExportPart::Config,
        ExportPart::ResourcePacks,
        other("essential"),
    ];
    assert_eq!(everything, expected);
    let asked = ["logs", "core", "hs_err_pid12.log"].map(other);
    assert_eq!(
        names(game.path(), everything.into_iter().chain(asked)),
        [
            "config/bank_accounts.snbt",
            "config/logs/mod.txt",
            "essential/config.toml",
            "mods/.index/mod.pw.toml",
            "mods/BankAccounts-1.jar",
            "mods/ReAuth-1.jar",
            "resourcepacks/Bank/gui/accounts.json",
            "saves/Our accounts/level.dat",
        ]
    );
}

#[cfg(unix)]
#[test]
fn the_files_behind_links_are_in_it() {
    use std::os::unix::fs::symlink;
    let pack = game(&[
        "mod.jar",
        ".index/mod.pw.toml",
        ".quadrantNotes.json",
        ".quadrantNotes-damaged.json",
        ".quadrantPack.json",
    ]);
    let game = game(&["options.txt"]);
    symlink(pack.path(), game.path().join("mods")).unwrap();
    symlink(game.path(), game.path().join("around")).unwrap();
    symlink("nowhere", game.path().join("dead")).unwrap();
    let names = names(game.path(), all(game.path()));
    let expected = ["mods/.index/mod.pw.toml", "mods/mod.jar", "options.txt"];
    assert_eq!(names, expected);
}

#[cfg(target_os = "linux")]
#[test]
fn names_that_become_the_same_one_stay_two_files() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt as _};
    let game = game(&["config/a.txt"]);
    for name in [&b"caf\xe8.txt"[..], b"caf\xe9.txt"] {
        let path = game.path().join("config").join(OsStr::from_bytes(name));
        std::fs::write(path, "x").unwrap();
    }
    assert_eq!(
        names(game.path(), [ExportPart::Config]),
        [
            "config/a.txt",
            "config/caf\u{fffd}.txt",
            "config/caf\u{fffd}.txt_"
        ]
    );
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_read_only_keeps_its_own_part_back() {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt as _};
    let game = game(&["config/mod.toml", "config/closed/a.txt", "options.txt"]);
    let closed = game.path().join("config/closed");
    std::fs::set_permissions(&closed, Permissions::from_mode(0o0)).unwrap();
    // The administrator can read it all the same.
    if std::fs::read_dir(&closed).is_ok() {
        return;
    }
    let found = parts(game.path());
    let files = |part| find_files(game.path(), &BTreeSet::from([part]), &mut || Ok(()));
    let (config, options) = (files(ExportPart::Config), files(ExportPart::GameOptions));
    std::fs::set_permissions(&closed, Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        found,
        [(ExportPart::Config, 5), (ExportPart::GameOptions, 5)]
    );
    assert_eq!(options.unwrap().len(), 1);
    let error = format!("{:#}", config.unwrap_err());
    assert!(error.contains("closed"), "{error}");
}

#[test]
fn a_modpacks_resource_packs_are_only_in_the_games_folders() {
    let game = game(&[
        "mods/mod.jar",
        "mods/resourcepacks/pack.zip",
        "mods/shaderpacks/pack.zip",
        "resourcepacks/pack.zip",
        ".quadrantContent.json",
    ]);
    let names = names(game.path(), all(game.path()));
    assert_eq!(names, ["mods/mod.jar", "resourcepacks/pack.zip"]);
}
