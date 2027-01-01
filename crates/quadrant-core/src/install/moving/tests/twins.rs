//! The same mod at the other provider.

use super::*;

/// Nobody answers for anything of these paths but with `status`.
#[cfg(feature = "curseforge")]
fn refuse<'a>(server: &'a ProviderServer, path: &str, status: u16) -> httpmock::Mock<'a> {
    server.mock(|when, then| {
        when.path(path);
        then.status(status);
    })
}

#[cfg(feature = "curseforge")]
#[tokio::test]
async fn the_other_provider_is_asked_for_what_the_first_has_not() {
    let _guard = set_cache_dir();
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[
            ("iris", &[("iris-old", "1.20.1", "release", &[])]),
            ("sodium", &[("sodium-old", "1.20.1", "release", &[])]),
            ("none", &[("none-old", "1.20.1", "release", &[])]),
        ],
    );
    server.mock(|when, then| {
        when.path("/v1/mods/search")
            .query_param("slug", "iris-slug");
        then.status(200).json_body(json!({ "data": [{
            "id": 7, "slug": "iris-slug", "name": "Iris", "classId": 6,
        }]}));
    });
    server.mock(|when, then| {
        when.path("/v1/mods/search")
            .query_param("slug", "sodium-slug");
        then.status(500);
    });
    server.mock(|when, then| {
        when.path("/v1/mods/search");
        then.status(200).json_body(json!({ "data": [] }));
    });
    server.mock(|when, then| {
        when.path_suffix("/members");
        then.status(200).json_body(json!([]));
    });
    server.mock(|when, then| {
        when.path("/v1/mods/7/files");
        then.status(200).json_body(json!({
            "data": [{
                "id": 1002, "modId": 7, "isAvailable": true, "fileName": "iris-cf.jar",
                "displayName": "iris-cf", "fileLength": 2, "releaseType": 1,
                "fileDate": "2026-01-02T00:00:00Z",
                "hashes": [{ "value": file_hash(b"cf"), "algo": 1 }],
                "downloadUrl": server.url("/files/1/2/iris-cf.jar"),
                "gameVersions": ["1.21.1", "Fabric"],
            }],
            "pagination": { "index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1 },
        }));
    });
    server.mock(|when, then| {
        when.path("/files/1/2/iris-cf.jar");
        then.status(200).body("cf");
    });
    let (_dir, mc_folder) = setup_mc_folder();
    let mods = vec![entry("iris"), entry("sodium"), entry("none")];
    seed_pack(&mc_folder, mods, &[("iris-old.jar.disabled", "old")]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let locked = RulesChange {
        locked: Some(true),
        ..RulesChange::default()
    };
    set_rules(&pack, &[PackItem::of(&entry("iris"))], locked).unwrap();

    let settings = MemorySettings::default();
    let plan = plan_move(&pack, &target(), None, &settings).await.unwrap();
    assert_eq!(
        fates(&plan),
        [
            (
                "IRIS",
                Fate::Elsewhere {
                    provider: Provider::CurseForge,
                    name: "Iris".into(),
                    version: "iris-cf".into(),
                    release_type: ReleaseType::Release
                }
            ),
            ("NONE", Fate::NotYet),
            ("SODIUM", Fate::Unknown { why: Why::Failed }),
        ]
    );
    let events = CollectingEvents::default();
    let left_out = WithoutFile::LeftOut;
    move_modpack(&pack, &plan, "beta", left_out, &settings, &events)
        .await
        .unwrap();
    let mods = read_manifest(&mc_folder, "beta").mods;
    assert_eq!(mods.len(), 1);
    assert_eq!(
        (&*mods[0].id, &mods[0].source),
        ("7", &ModSource::CurseForge)
    );
    let copy = PackDir::open(&mc_folder, "beta").unwrap();
    assert!(copy.rules_of(&mods[0]).locked, "it is the same mod");
    assert!(copy.path().join("iris-cf.jar.disabled").is_file());
}

#[cfg(feature = "curseforge")]
#[tokio::test]
async fn a_dependency_the_other_provider_may_have_is_not_missing() {
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[
            ("iris", &[("iris-new", "1.21.1", "release", &["lib"])]),
            ("lib", &[("lib-old", "1.20.1", "release", &[])]),
        ],
    );
    refuse(&server, "/v1/mods/search", 503);
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![entry("iris")], &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let settings = MemorySettings::default();
    let plan = plan_move(&pack, &target(), None, &settings).await.unwrap();
    assert_eq!(plan.unchecked, ["IRIS"]);
    assert!(plan.missing.is_empty());
}

#[cfg(feature = "curseforge")]
#[tokio::test]
async fn a_twin_says_what_it_is_and_whether_it_can_be_had() {
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[
            ("iris", &[("iris-old", "1.20.1", "release", &[])]),
            ("bare", &[("bare-old", "1.20.1", "release", &[])]),
        ],
    );
    refuse(&server, "/v2/project/gone", 404);
    refuse(&server, "/v2/project/gone/version", 404);
    for (id, slug) in [(7, "iris-slug"), (8, "bare-slug")] {
        server.mock(|when, then| {
            when.path("/v1/mods/search").query_param("slug", slug);
            then.status(200).json_body(json!({ "data": [{
                "id": id, "slug": slug, "name": format!("{slug} there"), "classId": 6,
            }]}));
        });
        // The author of Iris lets no other app have it.
        let url = (id == 8).then(|| server.url("/files/1/2/bare.jar"));
        server.mock(|when, then| {
            when.path(format!("/v1/mods/{id}/files"));
            then.status(200).json_body(json!({
                "data": [{
                    "id": 1002, "modId": id, "isAvailable": true, "fileName": "it.jar",
                    "displayName": "it", "fileLength": 2, "releaseType": 1,
                    "fileDate": "2026-01-02T00:00:00Z",
                    "hashes": [{ "value": file_hash(b"cf"), "algo": 1 }],
                    "downloadUrl": url, "gameVersions": ["1.21.1", "Fabric"],
                }],
                "pagination": { "index": 0, "pageSize": 50, "resultCount": 1, "totalCount": 1 },
            }));
        });
    }
    let (_dir, mc_folder) = setup_mc_folder();
    let nameless = |id| InstalledMod {
        name: String::new(),
        slug: String::new(),
        ..entry(id)
    };
    let mods = vec![entry("iris"), nameless("bare"), nameless("gone")];
    seed_pack(&mc_folder, mods, &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let settings = MemorySettings::default();
    let plan = plan_move(&pack, &target(), None, &settings).await.unwrap();
    let fates = fates(&plan);
    let Fate::Elsewhere { name, .. } = &fates[0].1 else {
        panic!("{:?}", fates[0]);
    };
    assert_eq!(name, "bare-slug there");
    assert_eq!(fates[1].1, Fate::Unknown { why: Why::Nameless });
    assert_eq!(fates[2].1, Fate::Unknown { why: Why::Barred });
    assert!(!plan.is_incomplete(), "asking again wouldn't help");
}

#[cfg(not(feature = "curseforge"))]
#[tokio::test]
async fn a_build_without_curseforge_says_so() {
    let (_dir, mc_folder) = setup_mc_folder();
    let theirs = InstalledMod {
        source: ModSource::CurseForge,
        ..entry("7")
    };
    let _server = ProviderServer::start().await;
    seed_pack(&mc_folder, vec![theirs], &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let plan = plan_move(&pack, &target(), None, &only_modrinth()).await;
    let plan = plan.unwrap();
    assert_eq!(
        fates(&plan)[0].1,
        Fate::Unknown {
            why: Why::NoCurseForge
        }
    );
    assert!(!plan.is_incomplete());
}
