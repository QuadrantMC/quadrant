use std::path::PathBuf;

use serde_json::{Value, json};
use tempfile::TempDir;

use super::*;
use crate::{
    cache::file_hash,
    fs::sha512_hex,
    models::ModSource,
    modpacks::items::switch_mods,
    test_support::{
        CacheDirGuard, ProviderServer, seed_pack, set_cache_dir, setup_mc_folder, zip_of,
    },
};

/// The jar of the Fabric mod `id`.
fn jar(id: &str, version: &str, depends: Value) -> Vec<u8> {
    let about = json!({
        "schemaVersion": 1, "id": id, "version": version, "depends": depends,
    });
    zip_of(&[("fabric.mod.json", about.to_string().as_bytes())])
}

/// A file on Modrinth, called `<project>-<version>` there.
struct Listed {
    version: &'static str,
    minecraft: &'static str,
    jar: Vec<u8>,
    /// The projects that it says it needs.
    needs: &'static [&'static str],
}

fn listed(version: &'static str, minecraft: &'static str, jar: Vec<u8>) -> Listed {
    Listed {
        version,
        minecraft,
        jar,
        needs: &[],
    }
}

/// The modpack "alpha", for Minecraft 1.20.1 with Fabric.
struct Pack {
    server: ProviderServer,
    mc_folder: PathBuf,
    _dir: TempDir,
    _cache: CacheDirGuard,
}

impl Pack {
    /// It has a jar of each of `mods`, from the project of the same id.
    async fn with(mods: &[(&str, &str, Vec<u8>)]) -> Self {
        let cache = set_cache_dir();
        let server = ProviderServer::start().await;
        let (dir, mc_folder) = setup_mc_folder();
        let entries = mods.iter().map(|(project, version, _)| InstalledMod {
            name: project.to_string(),
            ..InstalledMod::minimal(
                project.to_string(),
                ModSource::Modrinth,
                format!(
                    "https://cdn.modrinth.com/data/{project}/versions/{project}-{version}/{project}.jar"
                ),
            )
        });
        seed_pack(&mc_folder, entries.collect(), &[]);
        for (project, _, jar) in mods {
            let file = mc_folder.join(format!("modpacks/alpha/{project}.jar"));
            std::fs::write(file, jar).unwrap();
        }
        Self {
            server,
            mc_folder,
            _dir: dir,
            _cache: cache,
        }
    }

    /// Has Modrinth list these files, the newest first.
    fn project(&self, project: &'static str, files: Vec<Listed>) {
        let versions = files.iter().enumerate().map(|(age, file)| {
            let id = format!("{project}-{}", file.version);
            let path = format!("/data/{project}/versions/{id}/{project}.jar");
            let needs = file.needs.iter();
            let needs = needs.map(|id| json!({"project_id": id, "dependency_type": "required"}));
            let version = json!({
                "id": id, "project_id": project, "version_number": file.version,
                "date_published": format!("2026-01-{:02}T00:00:00Z", 28 - age),
                "dependencies": needs.collect::<Vec<_>>(),
                "game_versions": [file.minecraft], "loaders": ["fabric"],
                "files": [{
                    "hashes": {"sha1": file_hash(&file.jar), "sha512": sha512_hex(&file.jar)},
                    "url": self.server.url(&path),
                    "filename": format!("{project}.jar"), "primary": true, "size": file.jar.len()
                }]
            });
            self.server.mock(|when, then| {
                when.path(path);
                then.status(200).body(&file.jar);
            });
            self.server.mock(|when, then| {
                when.path(format!("/v2/version/{id}"));
                then.status(200).json_body(version.clone());
            });
            version
        });
        let versions: Vec<_> = versions.collect();
        self.server.mock(|when, then| {
            when.path(format!("/v2/project/{project}/version"));
            then.status(200).json_body(json!(versions));
        });
        self.server.mock(|when, then| {
            when.path("/v2/projects")
                .query_param("ids", format!("[\"{project}\"]"));
            then.status(200).json_body(json!([{
                "id": project, "slug": project, "title": project, "project_type": "mod",
            }]));
        });
    }

    async fn find(&self, repair: Repair, tried: &[&str]) -> Remedy {
        let runs_on = Game {
            minecraft: "1.20.1".into(),
            loader: Some(ModLoader::Quilt),
        };
        let pack = PackDir::open(&self.mc_folder, "alpha").unwrap();
        let tried: Vec<_> = tried.iter().map(|it| it.to_string()).collect();
        find(&repair, &runs_on, &tried, &pack, false).await.unwrap()
    }
}

fn install(id: &str) -> Repair {
    Repair::Install { id: id.into() }
}

fn change(project: &str) -> Repair {
    Repair::Change {
        file: format!("{project}.jar"),
    }
}

/// The version that is taken, and what it takes the place of.
#[track_caller]
fn taken(remedy: Remedy) -> (String, String, Option<String>) {
    match remedy {
        Remedy::Install {
            wish,
            version,
            replaces,
        } => (wish.project.id, version, replaces),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_missing_mod_comes_from_what_the_mod_that_needs_it_names() {
    let asks = jar("sky", "1", json!({"cloth_lib": ">=2 <3"}));
    let pack = Pack::with(&[("sky", "1", asks.clone())]).await;
    let needs = &["AbCd"];
    pack.project(
        "sky",
        vec![Listed {
            needs,
            ..listed("1", "1.20.1", asks)
        }],
    );
    // Its slug isn't the id in the jar, and the newest is too new for "sky".
    pack.project(
        "AbCd",
        vec![
            listed("3.0", "1.20.1", jar("cloth_lib", "3.0", json!({}))),
            listed("2.5", "1.20.1", jar("cloth_lib", "2.5", json!({}))),
            listed("2.0", "1.20.1", jar("cloth_lib", "2.0", json!({}))),
        ],
    );
    let found = taken(pack.find(install("cloth_lib"), &[]).await);
    assert_eq!(found, ("AbCd".into(), "2.5".into(), None));
    let next = taken(pack.find(install("cloth_lib"), &["AbCd-2.5"]).await);
    assert_eq!(next.1, "2.0");

    let unknown = pack.find(install("another"), &[]).await;
    assert_eq!(unknown, Remedy::None(Lack::Unknown));
    assert_eq!(pack.find(install("sky"), &[]).await, Remedy::Nothing);
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_missing_mod_that_is_only_off_is_turned_on() {
    let pack = Pack::with(&[
        ("sky", "1", jar("sky", "1", json!({"lib": "*"}))),
        ("lib", "1", jar("lib", "1", json!({}))),
    ])
    .await;
    let dir = PackDir::open(&pack.mc_folder, "alpha").unwrap();
    let lib = PackItem::of(&dir.manifest().unwrap().unwrap().mods[1]);
    switch_mods(&dir, std::slice::from_ref(&lib), false).unwrap();
    let found = pack.find(install("lib"), &[]).await;
    assert_eq!(found, Remedy::TurnOn(vec![lib]));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn another_version_is_one_that_the_game_and_the_other_mods_take() {
    let pack = Pack::with(&[
        ("lib", "1", jar("lib", "1.0", json!({}))),
        ("sky", "1", jar("sky", "1", json!({"lib": ">=2"}))),
    ])
    .await;
    pack.project(
        "lib",
        vec![
            // Listed for the game, but its jar knows better.
            listed(
                "2.2",
                "1.20.1",
                jar("lib", "2.2", json!({"minecraft": ">=1.21"})),
            ),
            // It asks for another "sky", so it is only the second choice.
            listed("2.1", "1.20.1", jar("lib", "2.1", json!({"sky": ">=5"}))),
            listed(
                "2.0",
                "1.20.1",
                jar("lib", "2.0", json!({"minecraft": "1.20.x"})),
            ),
            listed("1.0", "1.20.1", jar("lib", "1.0", json!({}))),
        ],
    );
    let found = taken(pack.find(change("lib"), &[]).await);
    assert_eq!(found, ("lib".into(), "2.0".into(), Some("lib-1".into())));
    let second = taken(pack.find(change("lib"), &["lib-2.0"]).await);
    assert_eq!(second.1, "2.1");
    let none = pack.find(change("lib"), &["lib-2.0", "lib-2.1"]).await;
    assert_eq!(none, Remedy::None(Lack::NoneFits));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_mod_without_a_version_for_the_game_is_told_apart() {
    let pack = Pack::with(&[("lib", "1", jar("lib", "1", json!({})))]).await;
    pack.project(
        "lib",
        vec![listed("2", "1.21.1", jar("lib", "2", json!({})))],
    );
    let found = pack.find(change("lib"), &[]).await;
    assert_eq!(found, Remedy::None(Lack::NoneForGame));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_version_that_may_only_be_downloaded_by_hand_is_named_as_such() {
    let pack = Pack::with(&[("lib", "1", jar("lib", "1", json!({})))]).await;
    pack.server.mock(|when, then| {
        when.path("/v2/project/lib/version");
        then.status(200).json_body(json!([{
            "id": "lib-2", "project_id": "lib", "version_number": "2.0",
            "date_published": "2026-01-01T00:00:00Z", "dependencies": [],
            "game_versions": ["1.20.1"], "loaders": ["fabric"],
            "files": [{
                "hashes": {"sha1": "", "sha512": ""}, "url": "",
                "filename": "lib.jar", "primary": true, "size": 1
            }]
        }]));
    });
    let found = pack.find(change("lib"), &[]).await;
    assert_eq!(found, Remedy::None(Lack::Barred));
}

#[tokio::test]
#[allow(clippy::await_holding_lock)]
async fn a_pack_that_names_no_game_gets_mods_for_the_one_it_ran_in() {
    let pack = Pack::with(&[("lib", "1", jar("lib", "1", json!({})))]).await;
    let manifest = pack.mc_folder.join("modpacks/alpha/modConfigV2.json");
    let mut stated: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
    stated["version"] = json!("-");
    stated["modLoader"] = json!(ModLoader::Unknown);
    std::fs::write(manifest, stated.to_string()).unwrap();
    pack.project(
        "lib",
        vec![
            listed("3", "1.21.1", jar("lib", "3", json!({}))),
            listed("2", "1.20.1", jar("lib", "2", json!({}))),
        ],
    );
    let found = taken(pack.find(change("lib"), &[]).await);
    assert_eq!(found.1, "2");
}
