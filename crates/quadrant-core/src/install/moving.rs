//! Taking a modpack to another version of Minecraft or to another mod loader.
//!
//! [`plan_move`] says for everything in it whether there is a file for the
//! target, and [`move_modpack`] makes a copy with those files. The pack itself
//! never changes. What has no file for the target is off in the copy or not in
//! it, as the user likes.

use serde::Serialize;

use super::{
    ProjectRef,
    plan::{Clash, LOOKUPS_AT_ONCE, PlannedFile, Unavailable, plan_around},
};
use crate::{
    Result,
    error::ErrorCode,
    models::{InstalledMod, ModLoader, ModType, stated_version},
    modpacks::{items::PackItem, jars::unlisted},
    on_off::entry_file,
    pack_dir::{PackDir, files::pack_files},
    ports::SettingsStore,
    providers::{FileTarget, Provider, ReleaseType},
    settings,
    twins::enabled_providers,
};
use find::Search;
use futures::{StreamExt as _, stream};

mod carry_out;
mod find;

pub use carry_out::{Moved, WithoutFile, move_modpack};

/// What a modpack is to be for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveTarget {
    pub minecraft: String,
    pub loader: ModLoader,
}

impl MoveTarget {
    /// The loaders whose files run there, the best first. Quilt runs Fabric's
    /// mods too, and few are listed for it.
    fn loaders(&self) -> Vec<ModLoader> {
        match self.loader {
            ModLoader::Quilt => vec![ModLoader::Quilt, ModLoader::Fabric],
            loader => vec![loader],
        }
    }

    fn check(&self) -> Result<()> {
        // It goes into addresses and a manifest.
        let is_one = stated_version(&self.minecraft).is_some()
            && self.minecraft.len() <= 64
            && self.minecraft.trim() == self.minecraft
            && !self.minecraft.contains(char::is_control);
        if is_one {
            Ok(())
        } else {
            Err(ErrorCode::InvalidRequest.into())
        }
    }
}

/// What there is of a modpack for another version or loader.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovePlan {
    pub target: MoveTarget,
    /// Everything in the pack, by name.
    pub mods: Vec<PlannedMove>,
    /// What the new files need and the pack doesn't have. It comes along.
    pub needed: Vec<PlannedFile>,
    /// What they need and nobody has a file of for the target.
    pub missing: Vec<Unavailable>,
    pub clashes: Vec<Clash>,
    /// The names of those whose needs nobody could be asked for.
    pub unchecked: Vec<String>,
}

/// Something in the pack, and what there is of it for the target.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedMove {
    pub item: PackItem,
    pub name: String,
    pub mod_type: ModType,
    pub icon_url: String,
    /// Whether it is off in the pack, and so in the copy.
    pub is_off: bool,
    #[serde(flatten)]
    pub fate: Fate,
    #[serde(skip)]
    file: Option<PlannedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Fate {
    Ready {
        version: String,
    },
    /// There is no release yet.
    Prerelease {
        version: String,
        release_type: ReleaseType,
    },
    /// Only the other provider has a file.
    Elsewhere {
        provider: Provider,
        version: String,
        release_type: ReleaseType,
    },
    /// Every provider it can be from says that there is none.
    NotYet,
    Unknown {
        why: Why,
    },
}

/// Why nobody can tell whether there is a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Why {
    /// It is from a link.
    Link,
    /// Somebody uploaded it to Quadrant.
    Upload,
    /// It is a file that no list names.
    File,
    /// There is one, but its author bars other apps from downloading it.
    Barred,
    /// A provider didn't answer.
    Failed,
}

impl Fate {
    /// Whether the copy gets a file for the target.
    pub fn has_file(&self) -> bool {
        !matches!(self, Self::NotYet | Self::Unknown { .. })
    }
}

impl MovePlan {
    /// Those that the copy gets no file of.
    pub fn without_file(&self) -> impl Iterator<Item = &PlannedMove> {
        self.mods.iter().filter(|it| !it.fate.has_file())
    }

    /// Whether asking again may say more.
    pub fn is_incomplete(&self) -> bool {
        let failed = Fate::Unknown { why: Why::Failed };
        !self.unchecked.is_empty() || self.mods.iter().any(|it| it.fate == failed)
    }

    /// How many files have to be there before the copy is made.
    pub fn downloads(&self) -> usize {
        self.mods.iter().filter(|it| it.fate.has_file()).count() + self.needed.len()
    }
}

/// Finds out what there is for `target` of everything in `pack`. Changes
/// nothing.
pub async fn plan_move(
    pack: &PackDir,
    target: &MoveTarget,
    settings: &impl SettingsStore,
) -> Result<MovePlan> {
    target.check()?;
    let values = settings.entries()?;
    let manifest = pack.manifest()?.ok_or(ErrorCode::ModpackMissing)?;
    log::info!("What is there of \"{}\" for {target:?}?", pack.name());
    let search = Search::start(
        target,
        &manifest.mods,
        pack.rules(),
        settings::MOD_PRERELEASES.read(&values),
        enabled_providers(&values),
    )
    .await;
    let folder = pack.path();
    let lookups: Vec<_> = manifest
        .mods
        .iter()
        .map(|entry| search.find(entry))
        .collect();
    let found: Vec<_> = stream::iter(lookups)
        .buffered(LOOKUPS_AT_ONCE)
        .collect()
        .await;
    let mut mods: Vec<PlannedMove> = Vec::new();
    for (entry, (fate, file)) in manifest.mods.iter().zip(found) {
        let is_off = entry_file(&folder, entry).is_some_and(|file| !file.is_on);
        mods.push(PlannedMove {
            item: PackItem::of(entry),
            name: entry.display_name().to_string(),
            mod_type: entry.content_type(),
            icon_url: entry.mod_icon_url.clone(),
            is_off,
            fate,
            file: file.map(|(details, chosen)| PlannedFile::asked(details, chosen, is_off)),
        });
    }

    let files: Vec<_> = mods.iter().filter_map(|it| it.file.clone()).collect();
    let (first, also) = match target.loaders()[..] {
        [first, also, ..] => (first, Some(also)),
        _ => (target.loader, None),
    };
    let needs = FileTarget {
        minecraft: Some(target.minecraft.clone()),
        loader: first,
        mod_type: ModType::Mod,
        prereleases: false,
    };
    let around = plan_around(&files, pack, &needs, also, settings).await?;

    mods.extend(files_of_nobody(pack, &manifest.mods)?);
    mods.sort_by_key(|it| it.name.to_lowercase());
    Ok(MovePlan {
        target: target.clone(),
        mods,
        needed: around.needed,
        missing: around.missing,
        clashes: around.clashes,
        unchecked: around.unchecked,
    })
}

/// The files of the pack that its manifest doesn't name.
fn files_of_nobody(pack: &PackDir, mods: &[InstalledMod]) -> Result<Vec<PlannedMove>> {
    let folder = pack.path();
    let files = unlisted(&folder, pack_files(&folder)?, mods).into_iter();
    Ok(files
        .map(|there| {
            let name = there.file.to_string();
            PlannedMove {
                item: PackItem::File(name.clone()),
                name,
                mod_type: there.file.mod_type(),
                icon_url: String::new(),
                is_off: !there.is_on,
                fate: Fate::Unknown { why: Why::File },
                file: None,
            }
        })
        .collect())
}

/// What a copy of the pack `name`, which is for `from`, can be called once it is
/// for `to`: the version or the loader in the name becomes the new one, or
/// comes after it.
pub fn suggested_name(name: &str, from: &MoveTarget, to: &MoveTarget) -> String {
    let (old, new) = (from.loader.to_string(), to.loader.to_string());
    let with_loader = match from.loader != to.loader && from.loader != ModLoader::Unknown {
        true => with_word_replaced(name, &old, &new),
        false => None,
    };
    let renamed = with_loader.as_deref().unwrap_or(name);
    if from.minecraft != to.minecraft {
        with_word_replaced(renamed, &from.minecraft, &to.minecraft)
            .unwrap_or_else(|| format!("{renamed} {}", to.minecraft))
    } else if with_loader.is_none() && from.loader != to.loader {
        format!("{name} {new}")
    } else {
        renamed.to_string()
    }
}

/// `text` with its first `word` replaced, unless it is part of a longer one, as
/// "1.20" is of "1.20.1".
fn with_word_replaced(text: &str, word: &str, by: &str) -> Option<String> {
    let goes_on = |rest: &str| {
        let mut rest = rest.chars();
        match rest.next() {
            Some('.') => rest.next().is_some_and(char::is_alphanumeric),
            next => next.is_some_and(char::is_alphanumeric),
        }
    };
    let begins_before = |before: &str| {
        let last = before.chars().next_back();
        last.is_some_and(|last| last == '.' || last.is_alphanumeric())
    };
    if word.is_empty() {
        return None;
    }
    let mut places = text.match_indices(word);
    let (at, _) = places
        .find(|(at, _)| !goes_on(&text[at + word.len()..]) && !begins_before(&text[..*at]))?;
    Some(format!("{}{by}{}", &text[..at], &text[at + word.len()..]))
}

#[cfg(test)]
mod tests {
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
    use std::path::Path;

    /// Files of a project at Modrinth: what each is called, its version of
    /// Minecraft, its type and what it needs. Modrinth can't say what those of a
    /// project without any are.
    type Files<'a> = &'a [(&'a str, &'a str, &'a str, &'a [&'a str])];

    /// Returns what answers for the files of each.
    fn serve<'a>(
        server: &'a ProviderServer,
        projects: &[(&str, Files)],
    ) -> Vec<httpmock::Mock<'a>> {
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
            let record = json!({
                "id": id, "slug": format!("{id}-slug"), "title": id.to_uppercase(),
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
        let plan = plan_move(&pack, &target(), &settings).await?;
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
        let plan = plan_move(&pack, &target(), &only_modrinth()).await.unwrap();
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
    async fn what_the_new_files_need_is_looked_for_too() {
        let server = ProviderServer::start().await;
        serve(
            &server,
            &[
                (
                    "iris",
                    &[("iris-new", "1.21.1", "release", &["sodium", "gone"])],
                ),
                ("sodium", &[("sodium-new", "1.21.1", "release", &[])]),
                ("menu", &[("menu-new", "1.21.1", "release", &["down"])]),
                ("gone", &[("gone-old", "1.20.1", "release", &[])]),
                ("down", &[]),
            ],
        );
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, vec![entry("iris"), entry("menu")], &[]);
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let plan = plan_move(&pack, &target(), &only_modrinth()).await.unwrap();
        let needed: Vec<_> = plan.needed.iter().map(|it| &*it.details.name).collect();
        assert_eq!(needed, ["SODIUM"]);
        let missing: Vec<_> = plan
            .missing
            .iter()
            .map(|it| (&*it.name, &*it.needed_by[0]))
            .collect();
        assert_eq!(missing, [("GONE", "IRIS")]);
        assert_eq!(plan.unchecked, ["MENU"]);
        assert!(plan.is_incomplete());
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
        let plan = plan_move(&pack, &target(), &settings).await.unwrap();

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
            let plan = plan_move(&pack, &target(), &only_modrinth()).await;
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
        let plan = plan_move(&pack, &target(), &settings).await.unwrap();
        assert_eq!(
            fates(&plan),
            [
                (
                    "IRIS",
                    Fate::Elsewhere {
                        provider: Provider::CurseForge,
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
            let plan = plan_move(&pack, &target, &only_modrinth()).await;
            assert!(plan.is_err(), "{minecraft:?}");
        }
    }
}
