use std::path::Path;

use super::{test_support::*, *};

fn listed(version: &str, stable: bool, recommended: bool) -> ListedLoader {
    ListedLoader {
        version: version.to_string(),
        stable,
        recommended,
        published_as: version.to_string(),
    }
}

#[test]
fn a_choice_prefers_what_is_meant_for_everybody() {
    let chosen = |listed: &[ListedLoader], wanted: &LoaderVersion| {
        choose(listed, wanted).map(|loader| loader.version.clone())
    };
    let exact = |version: &str| LoaderVersion::Exact {
        version: version.to_string(),
    };
    let all = [
        listed("4-beta", false, false),
        listed("3", true, false),
        listed("2", true, true),
    ];
    let some = |version: &str| Some(version.to_string());
    assert_eq!(chosen(&all, &LoaderVersion::Latest), some("3"));
    assert_eq!(chosen(&all, &LoaderVersion::Recommended), some("2"));
    assert_eq!(chosen(&all, &exact("4-beta")), some("4-beta"));
    assert_eq!(chosen(&all, &exact("5")), None);
    assert_eq!(chosen(&all[..2], &LoaderVersion::Recommended), some("3"));
    assert_eq!(chosen(&all[..1], &LoaderVersion::Latest), some("4-beta"));
    assert_eq!(chosen(&[], &LoaderVersion::Latest), None);
}

#[tokio::test]
async fn a_version_that_is_listed_but_missing_makes_room_for_the_one_before() {
    let servers = Servers::new();
    servers.has_fabric(&["0.30.1", "0.30.2", "0.31.0-beta.1"]);
    servers.has_fabric_profile("0.30.1");
    let shared = servers.shared();
    let installed = get(&shared, "1.12.2", &latest(ModLoader::Fabric)).await;
    let installed = installed.unwrap();
    let loader = installed.loader.unwrap();
    assert_eq!(loader.version, "0.30.1");
    assert!(loader.stable && !loader.is_fallback);
    let version = installed.game.version;
    assert_eq!(version.id, "fabric-0.30.1-1.12.2");
    assert_eq!(
        (&*version.minecraft, &*version.main_class),
        ("1.12.2", "Knot")
    );

    let missing = exactly(ModLoader::Fabric, "0.30.2");
    assert_eq!(code(&shared, "1.12.2", &missing).await, "errorNotFound");
    let unlisted = exactly(ModLoader::Fabric, "1");
    let unavailable = "errorLoaderUnavailable";
    assert_eq!(code(&shared, "1.12.2", &unlisted).await, unavailable);
    let fabric = latest(ModLoader::Fabric);
    assert_eq!(code(&shared, "1.5.2", &fabric).await, unavailable);
    let rift = latest(ModLoader::Rift);
    assert_eq!(code(&shared, "1.12.2", &rift).await, unavailable);
}

#[tokio::test]
async fn an_installed_version_does_while_a_newer_one_can_not_be_fetched() {
    let servers = Servers::new();
    servers.has_fabric(&["0.30.1"]);
    servers.has_fabric_profile("0.30.1");
    let fabric = latest(ModLoader::Fabric);
    // Nothing is there yet.
    assert_eq!(
        code(&servers.offline(), "1.12.2", &fabric).await,
        "errorNetwork"
    );
    get(&servers.shared(), "1.12.2", &fabric).await.unwrap();

    let offline = servers.offline();
    let loader = async |shared: &Shared, wanted: &InstanceLoader| {
        let installed = get(shared, "1.12.2", wanted).await.unwrap();
        let loader = installed.loader.unwrap();
        (loader.version, loader.is_fallback)
    };
    let same = |is_fallback| ("0.30.1".to_string(), is_fallback);
    assert_eq!(loader(&offline, &fabric).await, same(false));
    servers.forget_lists();
    assert_eq!(loader(&offline, &fabric).await, same(true));
    let exact = exactly(ModLoader::Fabric, "0.30.1");
    assert_eq!(loader(&offline, &exact).await, same(false));
    let other = exactly(ModLoader::Fabric, "0.30.0");
    assert_eq!(code(&offline, "1.12.2", &other).await, "errorNetwork");
    let quilt = latest(ModLoader::Quilt);
    assert_eq!(code(&offline, "1.12.2", &quilt).await, "errorNetwork");
}

#[tokio::test]
async fn a_version_file_for_another_minecraft_is_refused() {
    let servers = Servers::new();
    servers.has_fabric(&["1"]);
    let path = "/fabric/versions/loader/1.12.2/1/profile/json";
    servers.has(path, r#"{"id": "x", "inheritsFrom": "1.5.2"}"#);
    let shared = servers.shared();
    let fabric = latest(ModLoader::Fabric);
    assert_eq!(code(&shared, "1.12.2", &fabric).await, "errorBadResponse");
    assert!(Record::all(&shared).is_empty());
}

#[tokio::test]
async fn replaced_versions_go_unless_an_instance_wants_them() {
    let servers = Servers::new();
    servers.has_fabric(&["1", "2", "3"]);
    let shared = servers.shared();
    for version in ["1", "2", "3"] {
        servers.has_fabric_profile(version);
        let fabric = exactly(ModLoader::Fabric, version);
        get(&shared, "1.12.2", &fabric).await.unwrap();
    }
    let used = exactly(ModLoader::Fabric, "1");
    assert_eq!(delete_replaced(&shared, &[("1.12.2", &used)]), 1);
    let left: Vec<_> = Record::all(&shared)
        .into_iter()
        .map(|record| record.version)
        .collect();
    assert_eq!(left, ["3", "1"]);
    let is_there = |id: &str| Path::new(&shared.version_file(id).unwrap()).exists();
    assert!(is_there("fabric-1-1.12.2") && !is_there("fabric-2-1.12.2"));
    assert!(is_there("1.12.2"));
    // Those that are left and nothing else.
    let natives = std::fs::read_dir(shared.natives()).unwrap();
    assert_eq!(natives.count(), 2);
}

#[tokio::test]
async fn forge_is_a_beta_until_a_version_is_recommended() {
    let servers = Servers::new();
    let list = "<version>1.12.2-14.23.5.2864</version><version>1.5.2-7.8.1.738</version>";
    let path = "/forge/net/minecraftforge/forge/maven-metadata.xml";
    servers.has(path, list);
    let marks =
        r#"{"promos": {"1.12.2-recommended": "14.23.5.2859", "1.5.2-latest": "7.8.1.738"}}"#;
    servers.has("/forge-marks.json", marks);
    let shared = servers.shared();
    for (minecraft, stable) in [("1.12.2", true), ("1.5.2", false)] {
        let listed = versions(&shared, ModLoader::Forge, minecraft, AT_START).await;
        let listed = listed.unwrap();
        assert_eq!((listed[0].stable, listed[0].recommended), (stable, false));
    }
}

#[tokio::test]
async fn a_damaged_version_file_is_written_again() {
    let servers = Servers::new();
    servers.has_fabric(&["1"]);
    servers.has_fabric_profile("1");
    let (shared, fabric) = (servers.shared(), latest(ModLoader::Fabric));
    get(&shared, "1.12.2", &fabric).await.unwrap();
    let file = shared.version_file("fabric-1-1.12.2").unwrap();
    let right = std::fs::read(&file).unwrap();
    let other = String::from_utf8(right.clone()).unwrap();
    for damaged in [String::new(), other.replace("Knot", "Wrong")] {
        std::fs::write(&file, damaged).unwrap();
        let game = get(&shared, "1.12.2", &fabric).await.unwrap().game;
        assert_eq!(game.version.main_class, "Knot");
        assert!(std::fs::read(&file).unwrap() == right);
    }
}

#[tokio::test]
async fn what_an_instance_follows_stays_beside_a_newer_beta() {
    let left = |shared: &Shared| {
        let records = Record::all(shared).into_iter();
        records.map(|record| record.version).collect::<Vec<_>>()
    };
    let servers = Servers::new();
    servers.has_fabric(&["1.0", "2.0-beta.1"]);
    let shared = servers.shared();
    for version in ["1.0", "2.0-beta.1"] {
        servers.has_fabric_profile(version);
        let fabric = exactly(ModLoader::Fabric, version);
        get(&shared, "1.12.2", &fabric).await.unwrap();
    }
    let latest = latest(ModLoader::Fabric);
    let beta = exactly(ModLoader::Fabric, "2.0-beta.1");
    let used = [("1.12.2", &latest), ("1.12.2", &beta)];
    assert_eq!(delete_replaced(&shared, &used), 0);
    assert_eq!(delete_replaced(&shared, &used[..1]), 1);
    assert_eq!(left(&shared), ["1.0"]);
}

#[test]
fn only_forge_of_some_versions_wants_an_old_java() {
    let forge = |minecraft| wants_old_java(ModLoader::Forge, minecraft);
    assert!(forge("1.16.5") && forge("1.13.2") && forge("1.14"));
    assert!(!forge("1.12.2") && !forge("1.17.1") && !forge("1.8.9") && !forge("26.1"));
    assert!(!wants_old_java(ModLoader::Fabric, "1.16.5"));
}

#[tokio::test]
async fn another_launcher_gets_the_version_that_starts_here() {
    let servers = Servers::new();
    servers.has_fabric(&["0.30.1", "0.31.0-beta.1"]);
    servers.has_fabric_profile("0.30.1");
    let shared = servers.shared();
    let fabric = latest(ModLoader::Fabric);
    let listed = pin(&shared, "1.12.2", &fabric).await.unwrap();
    assert_eq!(listed.version, "0.30.1");
    get(&shared, "1.12.2", &fabric).await.unwrap();

    let offline = servers.offline();
    servers.forget_lists();
    assert_eq!(pin(&offline, "1.12.2", &fabric).await.unwrap(), listed);
    let file = version_file(&offline, "1.12.2", &listed).await.unwrap();
    assert_eq!(file["mainClass"], "Knot");
    let exact = exactly(ModLoader::Forge, "14.23.5.2859");
    let exact = pin(&offline, "1.12.2", &exact).await.unwrap();
    assert_eq!(exact.version, "14.23.5.2859");

    for kind in [ModLoader::Rift, ModLoader::Quilt] {
        assert!(pin(&offline, "1.12.2", &latest(kind)).await.is_err());
    }
}
