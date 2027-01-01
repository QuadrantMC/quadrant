//! The copy that is made, and the modpack it is made of.

use super::*;

#[tokio::test]
async fn the_copy_is_for_the_new_version_and_the_pack_stays() {
    let _guard = set_cache_dir();
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[
            (
                "iris",
                &[("iris-new", "1.21.1", "release", &["sodium", "gone"])],
            ),
            ("sodium", &[("sodium-new", "1.21.1", "release", &[])]),
            ("off", &[("off-new", "1.21.1", "release", &["lib"])]),
            ("lib", &[("lib-new", "1.21.1", "release", &[])]),
            ("late", &[("late-old", "1.20.1", "release", &[])]),
            ("gone", &[("gone-old", "1.20.1", "release", &[])]),
        ],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    let look = content(ModType::ResourcePack, "look.zip");
    let mods = vec![entry("iris"), entry("off"), entry("late"), look];
    let before = seed_pack(
        &mc_folder,
        mods,
        &[
            ("iris-old.jar", "old"),
            ("off-old.jar.disabled", "old"),
            ("late-old.jar", "late"),
            ("resourcepacks/look.zip", "look"),
            ("own.jar", "own"),
            (missing_files_name(), "[]"),
        ],
    );
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let locked = RulesChange {
        locked: Some(true),
        ..RulesChange::default()
    };
    set_rules(&pack, &[PackItem::of(&entry("iris"))], locked).unwrap();
    let files_before = files_in(&pack.path());

    let events = CollectingEvents::default();
    let moved = make(&mc_folder, "alpha 1.21.1", WithoutFile::Off, &events)
        .await
        .unwrap();
    assert_eq!(moved.files, 3);
    let mut off = moved.off.clone();
    off.sort();
    assert_eq!(off, ["LATE", "look.zip", "own.jar"]);
    assert!(moved.left_out.is_empty());

    let copy = PackDir::open(&mc_folder, "alpha 1.21.1").unwrap();
    assert_eq!(
        files_in(&copy.path()),
        [
            ".quadrantPack.json",
            "iris-new.jar",
            "late-old.jar.disabled",
            "modConfigV2.json",
            "off-new.jar.disabled",
            "own.jar.disabled",
            "resourcepacks",
            "sodium-new.jar",
        ]
    );
    assert_eq!(
        files_in(&copy.path().join("resourcepacks")),
        ["look.zip.disabled"]
    );
    let manifest = read_manifest(&mc_folder, "alpha 1.21.1");
    assert_eq!(manifest.version, "1.21.1");
    assert_eq!(manifest.name, "alpha 1.21.1");
    let iris = manifest.mods.iter().find(|it| it.id == "iris").unwrap();
    assert_eq!(iris.sha512, Some(sha512_hex(b"iris-new bytes")));
    assert!(iris.download_url.ends_with("iris-new.jar"));
    assert_eq!(iris.name, "IRIS");
    assert!(copy.rules_of(iris).locked);
    assert!(copy.sync_info().is_none());

    let original = std::fs::read_to_string(pack.path().join("modConfigV2.json")).unwrap();
    assert_eq!(original, before);
    assert_eq!(files_in(&pack.path()), files_before);
    let last = events.all().pop();
    assert!(matches!(
        last,
        Some(HostEvent::ModpackDownloadProgress { modpack, .. }) if modpack == "alpha 1.21.1"
    ));

    let moved = make(&mc_folder, "lean", WithoutFile::LeftOut, &events)
        .await
        .unwrap();
    assert_eq!(moved.left_out.len(), 3);
    let lean = mc_folder.join("modpacks/lean");
    assert!(!lean.join("late-old.jar").exists() && !lean.join("own.jar").exists());
    let ids = read_manifest(&mc_folder, "lean").mods;
    let ids: Vec<_> = ids.iter().map(|it| it.id.as_str()).collect();
    assert_eq!(ids, ["iris", "off", "sodium"]);
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_folder_of_the_pack_stays_as_it_is() {
    let _guard = set_cache_dir();
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[("look", &[("look-new", "1.21.1", "release", &[])])],
    );
    let (dir, mc_folder) = setup_mc_folder();
    let look = InstalledMod {
        mod_type: ModType::ResourcePack.into(),
        ..entry("look")
    };
    let late = content(ModType::ResourcePack, "late.zip");
    seed_pack(&mc_folder, vec![look, late], &[]);
    let shared = dir.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    for name in ["look-old.jar", "late.zip", "own.zip"] {
        std::fs::write(shared.join(name), name).unwrap();
    }
    let link = mc_folder.join("modpacks/alpha/resourcepacks");
    std::os::unix::fs::symlink(&shared, &link).unwrap();
    let before = files_in(&shared);

    for (name, without_file) in [("off", WithoutFile::Off), ("lean", WithoutFile::LeftOut)] {
        let events = CollectingEvents::default();
        make(&mc_folder, name, without_file, &events).await.unwrap();
        assert_eq!(files_in(&shared), before, "{name}");
        assert!(link.is_symlink());
    }
    let of_copy =
        |name: &str| files_in(&mc_folder.join("modpacks").join(name).join("resourcepacks"));
    assert_eq!(of_copy("lean"), ["look-new.jar"]);
    assert_eq!(
        of_copy("off"),
        ["late.zip.disabled", "look-new.jar", "own.zip.disabled"]
    );
}

fn missing_files_name() -> &'static str {
    crate::pack_dir::MISSING_FILES
}

#[tokio::test]
async fn a_failure_leaves_nothing_behind() {
    let _guard = set_cache_dir();
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[
            ("iris", &[("iris-new", "1.21.1", "release", &[])]),
            ("sodium", &[("lost-new", "1.21.1", "release", &[])]),
        ],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![entry("iris"), entry("sodium")], &[]);
    let packs = files_in(&mc_folder.join("modpacks"));

    let events = CollectingEvents::default();
    let failed = make(&mc_folder, "beta", WithoutFile::Off, &events).await;
    assert!(failed.is_err());
    let last = events.all().pop();
    assert!(matches!(
        last,
        Some(HostEvent::ModpackDownloadFailed { modpack }) if modpack == "beta"
    ));
    for name in ["alpha", "con", "a/b", ""] {
        let refused = make(&mc_folder, name, WithoutFile::Off, &events).await;
        assert!(refused.is_err(), "{name:?}");
    }
    assert_eq!(files_in(&mc_folder.join("modpacks")), packs);
}

#[tokio::test]
async fn a_move_that_nobody_waits_for_makes_no_copy() {
    let _guard = set_cache_dir();
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[("slow", &[("slow-new", "1.21.1", "release", &[])])],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![entry("slow")], &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let settings = only_modrinth();
    let plan = plan_move(&pack, &target(), None, &settings).await.unwrap();

    // Held, so that the copy has to wait when the file is there.
    let lock = pack.lock().unwrap();
    let events = CollectingEvents::default();
    let moving = move_modpack(&pack, &plan, "beta", WithoutFile::Off, &settings, &events);
    let waited = tokio::time::timeout(std::time::Duration::from_millis(300), moving);
    assert!(waited.await.is_err());
    drop(lock);
    // The thread has its turn now.
    std::thread::sleep(std::time::Duration::from_millis(100));
    let _lock = pack.lock().unwrap();
    assert_eq!(
        files_in(&mc_folder.join("modpacks")),
        [".modpacks.lock", "alpha"]
    );
}

#[tokio::test]
async fn a_modpack_that_changed_since_is_planned_again() {
    let _guard = set_cache_dir();
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[("iris", &[("iris-new", "1.21.1", "release", &[])])],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![entry("iris")], &[("iris-old.jar", "old")]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let settings = only_modrinth();
    let plan = plan_move(&pack, &target(), None, &settings).await.unwrap();
    let events = CollectingEvents::default();
    let make = || move_modpack(&pack, &plan, "beta", WithoutFile::Off, &settings, &events);

    std::fs::write(pack.path().join("own.jar"), "own").unwrap();
    let code = |error: &crate::Error| ErrorCode::classify(error);
    let error = make().await.unwrap_err();
    assert_eq!(code(&error), Some(ErrorCode::ModpackChanged));
    assert!(!mc_folder.join("modpacks/beta").exists());
    std::fs::remove_file(pack.path().join("own.jar")).unwrap();
    std::fs::rename(
        pack.path().join("iris-old.jar"),
        pack.path().join("iris-old.jar.disabled"),
    )
    .unwrap();
    assert!(make().await.is_err());
    std::fs::rename(
        pack.path().join("iris-old.jar.disabled"),
        pack.path().join("iris-old.jar"),
    )
    .unwrap();
    make().await.unwrap();
}

#[tokio::test]
async fn a_download_that_fails_says_of_what() {
    let _guard = set_cache_dir();
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[("iris", &[("lost-new", "1.21.1", "release", &[])])],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![entry("iris")], &[]);
    let events = CollectingEvents::default();
    let error = make(&mc_folder, "beta", WithoutFile::Off, &events).await;
    let error = error.unwrap_err();
    assert_eq!(error.downcast_ref::<FileFailed>().unwrap().name, "IRIS");
    assert_eq!(ErrorCode::classify(&error), Some(ErrorCode::NotFound));
}

#[tokio::test]
async fn what_the_pack_only_lists_is_not_in_the_copy_without_a_file() {
    let _guard = set_cache_dir();
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[("late", &[("late-old", "1.20.1", "release", &[])])],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    let listed = vec![entry("late")];
    seed_pack(&mc_folder, listed, &[(missing_files_name(), r#"[{}]"#)]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let plan = plan_move(&pack, &target(), None, &only_modrinth()).await;
    assert!(plan.unwrap().mods[0].is_absent);
    let events = CollectingEvents::default();
    let moved = make(&mc_folder, "beta", WithoutFile::Off, &events).await;
    let moved = moved.unwrap();
    assert_eq!((moved.left_out, moved.off.len()), (vec!["LATE".into()], 0));
    assert!(read_manifest(&mc_folder, "beta").mods.is_empty());
}
