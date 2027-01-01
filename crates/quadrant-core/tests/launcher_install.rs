//! Installs real versions from the real servers. It downloads about 1.5 GB into
//! `quadrant-launcher/install-test` in the user's cache folder and keeps them
//! there, so a second run is quick. Run it by hand:
//!
//! `cargo test -p quadrant-core --features launcher --test launcher_install -- --ignored --nocapture --test-threads 1`
#![cfg(feature = "launcher")]

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

use futures::StreamExt as _;
use quadrant_core::{
    Result,
    launcher::{
        files::{Check, FileJob, fetch_all},
        install::{Installed, install_java, install_version},
        java::{self, Java},
        library,
        manifest::{RECENT, VersionList},
        platform::{Arch, Os, Platform},
        shared::Shared,
        sources::Sources,
        version::{JavaRequirement, Version},
    },
    models::{InstallProgress, JavaChoice},
};

fn data_dir() -> PathBuf {
    let cache = dirs::cache_dir().expect("a cache folder");
    cache.join("quadrant-launcher").join("install-test")
}

async fn install(shared: &Shared, id: &str, check: Check) -> Result<(Installed, Java)> {
    let started = Instant::now();
    let steps = Mutex::new(Vec::<InstallProgress>::new());
    let report = |progress: InstallProgress| {
        let mut steps = steps.lock().unwrap();
        match steps.last_mut().filter(|last| last.step == progress.step) {
            Some(last) => *last = progress,
            None => steps.push(progress),
        }
    };
    let installed = install_version(shared, id, check, &report).await?;
    let java = install_java(
        shared,
        &JavaChoice::default(),
        &installed.version.java,
        &installed.platform,
        check,
        &report,
    )
    .await?;
    println!("{id} ({check:?}) in {:?}", started.elapsed());
    for progress in steps.into_inner().unwrap() {
        println!("  {progress:?}");
        let transfer = progress.transfer;
        assert_eq!(transfer.files_done, transfer.files);
        assert_eq!(transfer.bytes_done, transfer.bytes);
    }
    Ok((installed, java))
}

/// The same files, with every list too old to be used without asking and
/// nobody there to ask.
fn offline() -> Shared {
    fn age(folder: &Path) {
        for entry in std::fs::read_dir(folder).unwrap().flatten() {
            let path = entry.path();
            if path
                .extension()
                .is_some_and(|extension| extension == "json")
            {
                let file = std::fs::File::options().write(true).open(&path).unwrap();
                let old = SystemTime::now() - Duration::from_secs(30 * 24 * 60 * 60);
                file.set_modified(old).unwrap();
            }
        }
    }
    let shared = Shared::new(&data_dir());
    age(&shared.root().join("versions"));
    age(&shared.runtimes());
    let nobody = "https://127.0.0.1:1".to_string();
    Shared::with_sources(
        &data_dir(),
        Sources {
            version_list: nobody.clone(),
            java: nobody.clone(),
            adoptium: nobody.clone(),
            assets: nobody.clone(),
            libraries: nobody.clone(),
            maven_central: nobody,
            ..Sources::default()
        },
    )
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads the game"]
async fn real_versions_install_with_their_java() {
    let shared = Shared::new(&data_dir());
    let newest = VersionList::load(&shared, RECENT).await.unwrap();
    let newest = newest.latest.release;
    for (id, major, natives, folder) in [
        (newest.as_str(), 25, false, "launcher/assets"),
        ("1.12.2", 8, true, "launcher/assets"),
        ("1.8.9", 8, true, "launcher/assets"),
        ("1.6.4", 8, true, "launcher/assets/virtual/legacy"),
        ("b1.7.3", 8, true, "game/resources"),
    ] {
        let (installed, java) = install(&shared, id, Check::Quick).await.unwrap();
        assert!(java.major >= major && installed.version.java.accepts(java.major));
        assert!(installed.client_jar.is_file());
        for library in &installed.libraries {
            assert!(library.job.path.is_file(), "{}", library.name);
        }
        let unpacked = std::fs::read_dir(&installed.natives).unwrap().count();
        assert_eq!(unpacked > 0, natives, "{id} has {unpacked} natives");
        let game = data_dir().join("game");
        installed.assets.place(&game).await.unwrap();
        let assets = installed.assets.game_assets(&game);
        assert_eq!(assets, data_dir().join(folder));
        assert!(assets.is_dir());
        // Mojang's list has its files, links and permissions right only if it
        // starts.
        let answer = java::check(&java.program).await.unwrap();
        println!("  runs {answer:?}");
        assert_eq!(answer.major, java.major);

        // Everything is there, so nothing is fetched, network or not.
        let (again, same_java) = install(&offline(), id, Check::Quick).await.unwrap();
        assert_eq!(again.client_jar, installed.client_jar);
        assert_eq!(same_java, java);
    }
    // None of these tests installs it, or one with the same assets.
    let missing = install(&offline(), "1.14.4", Check::Quick).await;
    println!("offline and not there: {:#}", missing.err().unwrap());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads the game"]
async fn a_damaged_install_is_repaired() {
    let shared = Shared::new(&data_dir());
    let (installed, java) = install(&shared, "1.8.9", Check::Quick).await.unwrap();
    let library = &installed.libraries[0].job;
    let whole = std::fs::read(&library.path).unwrap();
    std::fs::write(&library.path, vec![0; whole.len()]).unwrap();
    std::fs::remove_file(&java.program).unwrap();
    install(&shared, "1.8.9", Check::Quick).await.unwrap();
    java::check(&java.program).await.unwrap();
    assert_ne!(std::fs::read(&library.path).unwrap(), whole);
    install(&shared, "1.8.9", Check::Full).await.unwrap();
    assert_eq!(std::fs::read(&library.path).unwrap(), whole);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads Java"]
async fn temurin_fills_the_gaps() {
    let shared = Shared::new(&data_dir());
    let arm = Platform {
        os: Os::Linux,
        arch: Arch::Arm64,
        os_version: String::new(),
    };
    // 16 is only there with its compiler.
    for major in [8, 16, 25] {
        let required = JavaRequirement {
            major,
            ..JavaRequirement::default()
        };
        let java = install_java(
            &shared,
            &JavaChoice::default(),
            &required,
            &arm,
            Check::Quick,
            &|_| {},
        )
        .await
        .unwrap();
        println!("{java:?}");
        assert!(java.program.is_file());
        assert_eq!(java.major, major);
    }
    let majors = java::available(&shared, Platform::current()).await;
    println!("{majors:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads four Javas"]
async fn every_vendor_has_a_java_that_works() {
    let shared = Shared::new(&data_dir());
    let platform = Platform::current();
    for (vendor, majors) in java::available(&shared, platform).await {
        let choice = JavaChoice::Managed {
            vendor,
            major: majors[0],
            version: None,
        };
        let required = JavaRequirement::default();
        let java = install_java(&shared, &choice, &required, platform, Check::Quick, &|_| {});
        let java = java.await.unwrap();
        let said = java::check(&java.program).await.unwrap();
        println!("{java:?}\n{said:?}");
        assert_eq!((java.major, said.major), (majors[0], majors[0]));
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads every version file"]
async fn every_listed_version_can_be_read() {
    let shared = Shared::new(&data_dir());
    let list = VersionList::load(&shared, RECENT).await.unwrap();
    println!("{} versions", list.versions.len());
    assert!(list.versions.len() > 900);
    let versions: Vec<_> = futures::stream::iter(&list.versions)
        .map(|listed| Version::load(&shared, &listed.id))
        .buffer_unordered(16)
        .collect()
        .await;
    let linux = Platform::current();
    let on = |os, arch| Platform {
        os,
        arch,
        os_version: "10.0.26100".to_string(),
    };
    let computers = [
        linux.clone(),
        on(Os::Linux, Arch::Arm64),
        on(Os::MacOs, Arch::X64),
        on(Os::MacOs, Arch::Arm64),
        on(Os::Windows, Arch::X64),
        on(Os::Windows, Arch::Arm64),
    ];
    let mut upstream = std::collections::BTreeMap::<String, FileJob>::new();
    for computer in &computers {
        let (mut native, mut emulated, mut unsupported) = (0, 0, 0);
        for version in &versions {
            let version = version.as_ref().unwrap();
            let Ok(platform) = library::platform_for(&version.libraries, computer) else {
                unsupported += 1;
                continue;
            };
            if platform == *computer {
                native += 1;
            } else {
                emulated += 1;
            }
            let picked = library::pick(&shared, &version.libraries, &platform).unwrap();
            assert!(!picked.classpath.is_empty(), "{}", version.id);
            for job in picked.jobs() {
                let url = job.url.clone().unwrap();
                if url.contains("repo1.maven.org") {
                    upstream.insert(url, job.clone());
                }
            }
        }
        println!("{computer:?}: {native} native, {emulated} emulated, {unsupported} not");
    }
    // LWJGL's own builds for ARM are all there.
    println!("{} files from Maven Central", upstream.len());
    let transfers = |_| {};
    fetch_all(upstream.into_values().collect(), Check::Quick, &transfers)
        .await
        .unwrap();
}
