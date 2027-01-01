use std::path::Path;

use serde_json::{Value, json};

use super::*;
use crate::{
    cache::file_hash,
    events::HostEvent,
    fs::sha512_hex,
    models::{ModSource, PrereleaseChoice},
    modpacks::items::{RulesChange, set_rules},
    test_support::{
        CollectingEvents, MemorySettings, ProviderServer, content, online_mod, read_manifest,
        seed_pack, set_cache_dir, setup_mc_folder,
    },
};

mod copies;
mod needed;
mod twins;

/// Files of a project at Modrinth: what each is called, its version of
/// Minecraft, its type and what it needs. Modrinth can't say what those of a
/// project without any are.
type Files<'a> = &'a [File<'a>];

type File<'a> = (&'a str, &'a str, &'a str, &'a [&'a str]);

/// Returns what answers for the files of each.
fn serve<'a>(server: &'a ProviderServer, projects: &[(&str, Files)]) -> Vec<httpmock::Mock<'a>> {
    let mut records = Vec::new();
    let mut asked = Vec::new();
    for (id, files) in projects {
        let versions: Vec<Value> = files
            .iter()
            .enumerate()
            .map(|(day, (name, minecraft, kind, needs))| {
                let bytes = format!("{name} bytes");
                let path = format!("/data/{id}/versions/{name}/{name}.jar");
                server.mock(|when, then| {
                    when.path(path.clone());
                    let is_lost = name.starts_with("lost");
                    then.status(if is_lost { 404 } else { 200 }).body(&bytes);
                });
                let needs: Vec<_> = needs
                    .iter()
                    .map(|id| json!({ "project_id": id, "dependency_type": "required" }))
                    .collect();
                json!({
                    "id": name, "project_id": id, "version_number": name,
                    "version_type": kind, "dependencies": needs,
                    "date_published": format!("2026-01-{:02}T00:00:00Z", day + 1),
                    "game_versions": [minecraft], "loaders": ["fabric"],
                    "files": [{
                        "hashes": {
                            "sha1": file_hash(bytes.as_bytes()),
                            "sha512": sha512_hex(bytes.as_bytes()),
                        },
                        "url": server.url(path), "filename": format!("{name}.jar"),
                        "primary": true, "size": bytes.len(),
                    }],
                })
            })
            .collect();
        let minecraft: Vec<_> = files.iter().map(|file| file.1).collect();
        let slug = match *id {
            "qsl" | "fabric-api" => id.to_string(),
            id => format!("{id}-slug"),
        };
        let record = json!({
            "id": id, "slug": slug, "title": id.to_uppercase(),
            "project_type": "mod", "game_versions": minecraft, "loaders": ["fabric"],
        });
        asked.push(server.mock(|when, then| {
            when.path(format!("/v2/project/{id}/version"));
            match versions.is_empty() {
                true => then.status(503),
                false => then.status(200).json_body(json!(versions)),
            };
        }));
        server.mock(|when, then| {
            when.path(format!("/v2/project/{id}"));
            then.status(200).json_body(record.clone());
        });
        records.push(record);
    }
    server.mock(move |when, then| {
        when.path("/v2/projects");
        then.respond_with(move |request| {
            let ids = request.query_params();
            let ids = ids.iter().find(|(name, _)| name == "ids").unwrap();
            let ids: Vec<String> = serde_json::from_str(&ids.1).unwrap();
            let found: Vec<_> = records
                .iter()
                .filter(|record| ids.iter().any(|id| record["id"] == **id))
                .collect();
            httpmock::HttpMockResponse::builder()
                .status(200)
                .header("content-type", "application/json")
                .body(json!(found).to_string())
                .build()
        });
    });
    asked
}

fn entry(id: &str) -> InstalledMod {
    InstalledMod {
        name: id.to_uppercase(),
        slug: format!("{id}-slug"),
        ..InstalledMod::minimal(
            id.into(),
            ModSource::Modrinth,
            format!("https://cdn.modrinth.com/data/{id}/versions/{id}-old/{id}-old.jar"),
        )
    }
}

fn target() -> MoveTarget {
    MoveTarget {
        minecraft: "1.21.1".into(),
        loader: ModLoader::Fabric,
    }
}

/// Without CurseForge, which nothing here answers for.
fn only_modrinth() -> MemorySettings {
    MemorySettings::with(json!({ "curseforge": false }))
}

fn fates(plan: &MovePlan) -> Vec<(&str, Fate)> {
    let mods = plan.mods.iter();
    mods.map(|it| (it.name.as_str(), it.fate.clone())).collect()
}

fn ready(version: &str) -> Fate {
    Fate::Ready {
        version: version.into(),
    }
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

async fn make(
    mc_folder: &Path,
    name: &str,
    without_file: WithoutFile,
    events: &CollectingEvents,
) -> Result<Moved> {
    let pack = PackDir::open(mc_folder, "alpha")?;
    let settings = only_modrinth();
    let plan = plan_move(&pack, &target(), None, &settings).await?;
    move_modpack(&pack, &plan, name, without_file, &settings, events).await
}

#[tokio::test]
async fn a_plan_says_of_everything_what_there_is() {
    let server = ProviderServer::start().await;
    let asked = serve(
        &server,
        &[
            (
                "ready",
                &[
                    ("ready-old", "1.20.1", "release", &[]),
                    ("ready-new", "1.21.1", "release", &[]),
                    ("ready-beta", "1.21.1", "beta", &[]),
                ],
            ),
            ("beta", &[("beta-new", "1.21.1", "beta", &[])]),
            ("late", &[("late-old", "1.20.1", "release", &[])]),
            ("down", &[]),
        ],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(
        &mc_folder,
        vec![
            entry("ready"),
            entry("beta"),
            entry("late"),
            entry("down"),
            online_mod("Linked", "https://example.com/linked.jar".into()),
        ],
        &[("ready-old.jar.disabled", ""), ("own.jar", "")],
    );
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let plan = plan_move(&pack, &target(), None, &only_modrinth())
        .await
        .unwrap();
    let unknown = |why| Fate::Unknown { why };
    assert_eq!(
        fates(&plan),
        [
            (
                "BETA",
                Fate::Prerelease {
                    version: "beta-new".into(),
                    release_type: ReleaseType::Beta
                }
            ),
            ("DOWN", unknown(Why::Failed)),
            ("LATE", Fate::NotYet),
            ("Linked", unknown(Why::Link)),
            ("own.jar", unknown(Why::File)),
            ("READY", ready("ready-new")),
        ]
    );
    assert!(plan.mods[5].is_off && !plan.mods[0].is_off);
    assert!(plan.is_incomplete());
    assert_eq!(plan.downloads(), 2);

    assert_eq!(asked[0].calls(), 1);
    assert_eq!(asked[2].calls(), 0, "its record says that there is nothing");
}

#[tokio::test]
async fn a_locked_mod_keeps_a_file_that_is_for_the_target_too() {
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[(
            "iris",
            &[
                ("iris-old", "1.21.1", "release", &[]),
                ("iris-new", "1.21.1", "release", &[]),
                ("iris-beta", "1.21.1", "beta", &[]),
            ],
        )],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![entry("iris")], &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let plan = async || {
        let plan = plan_move(&pack, &target(), None, &only_modrinth()).await;
        plan.unwrap().mods.remove(0).fate
    };
    assert_eq!(plan().await, ready("iris-new"));
    let decide = |locked, prereleases| {
        let change = RulesChange {
            locked: Some(locked),
            prereleases: Some(prereleases),
        };
        set_rules(&pack, &[PackItem::of(&entry("iris"))], change).unwrap();
    };
    decide(false, PrereleaseChoice::Always);
    assert_eq!(plan().await, ready("iris-beta"));
    decide(true, PrereleaseChoice::Always);
    assert_eq!(plan().await, ready("iris-old"));
}

#[test]
fn a_copy_is_named_after_its_version() {
    let on = |minecraft: &str, loader| MoveTarget {
        minecraft: minecraft.into(),
        loader,
    };
    let (fabric, neoforge) = (ModLoader::Fabric, ModLoader::NeoForge);
    let cases = [
        ("Survival", on("1.21.1", fabric), "Survival 1.21.1"),
        ("Survival 1.20.1", on("1.21.1", fabric), "Survival 1.21.1"),
        ("1.20.1-Fabric", on("1.21.1", neoforge), "1.21.1-NeoForge"),
        ("Fabricated", on("1.20.1", neoforge), "Fabricated NeoForge"),
        ("Pack 1.20.12", on("1.21.1", fabric), "Pack 1.20.12 1.21.1"),
        (
            "Pack v1.20.1.",
            on("1.21.1", fabric),
            "Pack v1.20.1. 1.21.1",
        ),
        ("Same", on("1.20.1", fabric), "Same"),
    ];
    for (name, to, suggested) in cases {
        assert_eq!(suggested_name(name, &on("1.20.1", fabric), &to), suggested);
    }
}

#[tokio::test]
async fn a_target_is_a_version() {
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, Vec::new(), &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    for minecraft in ["", "-", " 1.21", "1.21\n"] {
        let target = MoveTarget {
            minecraft: minecraft.into(),
            ..target()
        };
        let plan = plan_move(&pack, &target, None, &only_modrinth()).await;
        assert!(plan.is_err(), "{minecraft:?}");
    }
}
