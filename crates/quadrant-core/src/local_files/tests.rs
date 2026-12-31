use std::path::Path;

use httpmock::Method::{GET, POST};
use serde_json::{Value, json};

use super::*;
use crate::{
    error::ErrorCode,
    fs::{Hashes, sha512_hex},
    test_support::{
        ProviderServer, game_with_packs, hashed, online_mod, read_manifest, seed_pack,
        setup_mc_folder, without_its_modpack, zip_of,
    },
};

fn fabric_jar(name: &str, version: &str) -> Vec<u8> {
    let info = json!({
        "schemaVersion": 1, "id": name, "name": name, "version": version,
        "depends": {"minecraft": ">=1.20 <1.21"}
    });
    zip_of(&[
        ("fabric.mod.json", info.to_string().as_bytes()),
        ("a/Mod.class", b"code"),
    ])
}

fn forge_jar() -> Vec<u8> {
    let info = br#"modLoader = "javafml"
[[mods]]
modId = "big"
displayName = "Big"
version = "1"
"#;
    zip_of(&[("META-INF/mods.toml", info), ("a/Mod.class", b"code")])
}

/// Modrinth with one file, as the project `ABCD` called Sodium.
async fn modrinth_with(jar: &[u8], url_name: &str) -> ProviderServer {
    let server = ProviderServer::start().await;
    let Hashes { sha1, sha512 } = Hashes::of(jar);
    let version = json!({
        "id": "v1", "project_id": "ABCD", "name": "1", "version_number": "1",
        "date_published": "2026-01-01T00:00:00Z", "downloads": 1, "version_type": "release",
        "loaders": ["fabric"], "game_versions": ["1.20.1"],
        "files": [{
            "hashes": {"sha1": sha1, "sha512": sha512}, "primary": true, "size": jar.len(),
            "url": server.url(format!("/data/ABCD/{url_name}")), "filename": url_name
        }]
    });
    server.mock(|when, then| {
        when.method(POST).path("/v2/version_files");
        then.status(200).json_body(json!({ sha1.clone(): version }));
    });
    let project = json!({
        "id": "ABCD", "slug": "sodium", "title": "Sodium", "project_type": "mod",
        "description": "", "status": "approved", "downloads": 1,
        "updated": "2026-01-01T00:00:00Z"
    });
    server.mock(|when, then| {
        when.method(GET).path("/v2/projects");
        then.status(200)
            .json_body(Value::Array(vec![project.clone()]));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v2/project/ABCD");
        then.status(200).json_body(project.clone());
    });
    server
}

fn target(mc_folder: &Path) -> AddTarget {
    AddTarget {
        pack: Some(PackDir::open(mc_folder, "alpha").unwrap()),
        games: Vec::new(),
        mc_folder: mc_folder.to_path_buf(),
    }
}

fn results(added: Vec<AddedFile>) -> Vec<Added> {
    added.into_iter().map(|file| file.result.unwrap()).collect()
}

#[tokio::test]
async fn a_known_mod_is_listed_and_an_unknown_one_stays_on_this_computer() {
    let (dir, mc_folder) = setup_mc_folder();
    let old = hashed(
        InstalledMod {
            slug: "sodium".to_string(),
            name: "Sodium".to_string(),
            ..online_mod("x", "https://a.example/old.jar".to_string())
        },
        b"old",
    );
    seed_pack(&mc_folder, vec![old], &[("old.jar", "old")]);
    let sodium = fabric_jar("sodium", "2");
    let _server = modrinth_with(&sodium, "sodium-2.jar").await;
    let known = dir.path().join("sodium (1).jar");
    std::fs::write(&known, &sodium).unwrap();
    let own = dir.path().join("My mod.zip");
    std::fs::write(&own, forge_jar()).unwrap();
    let notes = dir.path().join("notes.txt");
    std::fs::write(&notes, "hello").unwrap();

    let target = target(&mc_folder);
    let paths = vec![known.clone(), own, notes];
    let found = look_at(paths, &target, &[Provider::Modrinth])
        .await
        .unwrap();
    assert_eq!(found[0].name, "Sodium");
    assert_eq!(found[0].version.as_deref(), Some("2"));
    assert!(found[0].known.is_some() && found[0].misfit.is_none());
    assert_eq!(
        found[0].already,
        Some(Already::OtherVersion("Sodium".to_string()))
    );
    assert!(found[0].replaces());
    assert_eq!(
        (found[1].kind, found[1].known.is_some()),
        (FileKind::Mod, false)
    );
    assert_eq!(
        found[1].misfit,
        Some(Misfit::Loader(vec![ModLoader::Forge]))
    );
    assert_eq!(found[2].kind, FileKind::Unknown);
    assert!(!found[2].can_be_added());

    let added = results(add(found[..2].to_vec(), &target));
    assert_eq!(
        added,
        [
            Added {
                file_name: "sodium-2.jar".to_string(),
                is_listed: true
            },
            Added {
                file_name: "My mod.jar".to_string(),
                is_listed: false
            }
        ]
    );
    let pack = mc_folder.join("modpacks/alpha");
    assert!(
        !pack.join("old.jar").exists(),
        "the old version is replaced"
    );
    let mods = read_manifest(&mc_folder, "alpha").mods;
    assert_eq!((mods.len(), mods[0].id.as_str()), (1, "ABCD"));
    assert_eq!(mods[0].sha512, Some(sha512_hex(&sodium)));
    assert!(known.exists(), "the file is only copied");

    let again = look_at(vec![known], &target, &[Provider::Modrinth])
        .await
        .unwrap();
    assert_eq!(again[0].already, Some(Already::Same));
}

#[tokio::test]
async fn a_mod_for_another_minecraft_says_so() {
    let (dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![], &[]);
    let mut manifest = read_manifest(&mc_folder, "alpha");
    manifest.version = "1.21.1".to_string();
    crate::test_support::write_manifest(&mc_folder, &manifest);
    let file = dir.path().join("a.jar");
    std::fs::write(&file, fabric_jar("a", "1")).unwrap();
    let found = look_at(vec![file], &target(&mc_folder), &[]).await.unwrap();
    assert!(
        matches!(&found[0].misfit, Some(Misfit::Minecraft(_))),
        "{:?}",
        found[0].misfit
    );
}

#[tokio::test]
async fn nothing_that_is_there_gets_lost() {
    let (dir, mc_folder) = setup_mc_folder();
    seed_pack(
        &mc_folder,
        vec![],
        &[("sodium-2.jar", "mine"), ("a.jar", "mine too")],
    );
    let sodium = fabric_jar("sodium", "2");
    let _server = modrinth_with(&sodium, "sodium-2.jar").await;
    let [known, own] = ["sodium-2.jar", "a.jar"].map(|name| dir.path().join(name));
    std::fs::write(&known, &sodium).unwrap();
    std::fs::write(&own, forge_jar()).unwrap();
    let target = target(&mc_folder);
    let found = look_at(vec![known, own], &target, &[Provider::Modrinth])
        .await
        .unwrap();
    assert!(found.iter().all(|it| it.already == Some(Already::SameName)));
    let added = results(add(found, &target));
    let pack = mc_folder.join("modpacks/alpha");
    assert_eq!(std::fs::read(pack.join("sodium-2.jar")).unwrap(), b"mine");
    assert_eq!(std::fs::read(pack.join("a.jar")).unwrap(), b"mine too");
    assert_eq!(added[0].file_name, "sodium-2-2.jar");
    assert_eq!(added[1].file_name, "a-2.jar");
}

#[tokio::test]
async fn a_mod_that_is_there_under_another_name_is_not_there_twice() {
    let (dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![], &[]);
    let pack = mc_folder.join("modpacks/alpha");
    let sodium = fabric_jar("sodium", "2");
    std::fs::write(pack.join("renamed.jar"), &sodium).unwrap();
    let _server = modrinth_with(&sodium, "sodium-2.jar").await;
    let file = dir.path().join("sodium.jar");
    std::fs::write(&file, &sodium).unwrap();
    let target = target(&mc_folder);
    let known = look_at(vec![file.clone()], &target, &[Provider::Modrinth]);
    let added = results(add(known.await.unwrap(), &target));
    assert!(added[0].is_listed);
    assert!(pack.join("sodium-2.jar").exists() && !pack.join("renamed.jar").exists());

    // Nobody is asked, and the listed one stays.
    let unknown = look_at(vec![file], &target, &[]).await.unwrap();
    let added = results(add(unknown, &target));
    assert_eq!(added[0].file_name, "sodium-2.jar");
    assert!(added[0].is_listed);
}

#[tokio::test]
async fn a_known_mod_that_is_off_keeps_its_new_file() {
    let (dir, mc_folder) = setup_mc_folder();
    let old = InstalledMod {
        slug: "sodium".to_string(),
        ..online_mod("x", "https://a.example/old.jar".to_string())
    };
    seed_pack(&mc_folder, vec![old], &[("old.jar.disabled", "old")]);
    let pack = mc_folder.join("modpacks/alpha");
    let sodium = fabric_jar("sodium", "2");
    std::fs::write(pack.join("sodium-2.jar.disabled"), &sodium).unwrap();
    let _server = modrinth_with(&sodium, "sodium-2.jar").await;
    let file = dir.path().join("sodium-2.jar");
    std::fs::write(&file, &sodium).unwrap();

    let target = target(&mc_folder);
    let found = look_at(vec![file], &target, &[Provider::Modrinth]);
    let added = results(add(found.await.unwrap(), &target));

    assert!(added[0].is_listed);
    assert_eq!(
        std::fs::read(pack.join("sodium-2.jar.disabled")).unwrap(),
        sodium
    );
    assert!(!pack.join("sodium-2.jar").exists() && !pack.join("old.jar.disabled").exists());
}

#[tokio::test]
async fn a_file_that_changed_since_is_not_added() {
    let (dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![], &[]);
    let file = dir.path().join("a.jar");
    std::fs::write(&file, forge_jar()).unwrap();
    let target = target(&mc_folder);
    let found = look_at(vec![file.clone()], &target, &[]).await.unwrap();
    std::fs::write(&file, fabric_jar("other", "1")).unwrap();
    let error = add(found, &target).remove(0).result.unwrap_err();
    assert_eq!(
        ErrorCode::classify(&error),
        Some(ErrorCode::LocalFileChanged)
    );
    assert!(!mc_folder.join("modpacks/alpha/a.jar").exists());
}

#[tokio::test]
async fn packs_go_into_every_game_zipped_or_not() {
    let (dir, mc_folder) = setup_mc_folder();
    let zipped = dir.path().join("Look.zip");
    std::fs::write(
        &zipped,
        zip_of(&[("pack.mcmeta", b"{}"), ("assets/a.png", b"x")]),
    )
    .unwrap();
    let folder = dir.path().join("Shine");
    std::fs::create_dir_all(folder.join("shaders")).unwrap();
    std::fs::write(folder.join("shaders/a.fsh"), "x").unwrap();
    let other = dir.path().join("other");
    let target = AddTarget {
        pack: None,
        games: vec![GameDir::minecraft(&mc_folder), GameDir::minecraft(&other)],
        mc_folder: mc_folder.clone(),
    };
    let paths = vec![zipped, folder];
    let found = look_at(paths.clone(), &target, &[]).await.unwrap();
    assert_eq!(found[1].kind, FileKind::ShaderPack);
    results(add(found, &target));
    for game in [&mc_folder, &other] {
        assert!(game.join("resourcepacks/Look.zip").is_file());
        assert!(game.join("shaderpacks/Shine/shaders/a.fsh").is_file());
    }
    let found = look_at(paths, &target, &[]).await.unwrap();
    assert_eq!(found[0].already, Some(Already::Same));
    let added = results(add(found, &target));
    assert_eq!(added[1].file_name, "Shine-2");
}

#[tokio::test]
async fn a_pack_added_over_a_modpacks_stays_after_it() {
    let (dir, mc_folder) = setup_mc_folder();
    let look = zip_of(&[("pack.mcmeta", b"{}"), ("assets/a.png", b"x")]);
    let added = dir.path().join("Look.zip");
    std::fs::write(&added, &look).unwrap();
    let game = game_with_packs(&mc_folder, &[("Look.zip", ""), ("Own.zip", "own")]);
    let of_pack = mc_folder.join("modpacks/of-game/resourcepacks/Look.zip");
    std::fs::remove_file(&of_pack).unwrap();
    std::fs::write(of_pack, &look).unwrap();
    game.refresh_content(&mc_folder).unwrap();
    let target = AddTarget {
        pack: None,
        games: vec![game],
        mc_folder: mc_folder.clone(),
    };
    let found = look_at(vec![added], &target, &[]).await.unwrap();
    assert_eq!(found[0].already, Some(Already::Same));
    results(add(found, &target));
    assert_eq!(without_its_modpack(&mc_folder), ["Look.zip"]);
}

#[tokio::test]
async fn packs_go_into_the_modpack_and_only_what_a_provider_has_is_listed() {
    let (dir, mc_folder) = setup_mc_folder();
    seed_pack(
        &mc_folder,
        vec![],
        &[("shaderpacks/Shine.zip", "mine"), ("Look.zip", "no mod")],
    );
    let look = zip_of(&[("pack.mcmeta", b"{}"), ("assets/a.png", b"x")]);
    let _server = modrinth_with(&look, "Look.zip").await;
    let zipped = dir.path().join("download.zip");
    std::fs::write(&zipped, &look).unwrap();
    let folder = dir.path().join("Shine");
    std::fs::create_dir_all(folder.join("shaders")).unwrap();
    std::fs::write(folder.join("shaders/a.fsh"), "x").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&zipped, folder.join("elsewhere.zip")).unwrap();
    let target = target(&mc_folder);
    let paths = vec![zipped.clone(), folder.clone()];

    let found = look_at(paths.clone(), &target, &[Provider::Modrinth]);
    let added = results(add(found.await.unwrap(), &target));

    let named = |added: &[Added]| -> Vec<_> {
        let names = added.iter();
        names
            .map(|added| (added.file_name.clone(), added.is_listed))
            .collect()
    };
    assert_eq!(
        named(&added),
        [
            ("resourcepacks/Look.zip".to_string(), true),
            ("shaderpacks/Shine-2.zip".to_string(), false)
        ]
    );
    let pack = mc_folder.join("modpacks/alpha");
    let read = |file: &str| std::fs::read(pack.join(file)).unwrap();
    assert_eq!(read("resourcepacks/Look.zip"), look);
    assert_eq!(read("Look.zip"), b"no mod");
    assert_eq!(read("shaderpacks/Shine.zip"), b"mine");
    let archive = zip::ZipArchive::new(std::io::Cursor::new(read("shaderpacks/Shine-2.zip")));
    let mut archive = archive.unwrap();
    assert_eq!(archive.len(), 1, "nothing from outside the folder");
    assert!(archive.by_name("shaders/a.fsh").is_ok());
    // Where the provider's record says it is a mod, the file knows better.
    let mods = read_manifest(&mc_folder, "alpha").mods;
    assert_eq!(mods[0].content_type(), ModType::ResourcePack);
    assert!(folder.is_dir() && zipped.is_file());

    // Again, nothing comes twice.
    let found = look_at(paths, &target, &[]).await.unwrap();
    assert_eq!(found[0].already, Some(Already::Same));
    let again = results(add(found, &target));
    assert_eq!(named(&again), named(&added));
    let shaders = std::fs::read_dir(pack.join("shaderpacks")).unwrap();
    assert_eq!(shaders.count(), 2);
}
