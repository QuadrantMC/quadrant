//! Installing mods with what they need: a plan first, which can be shown, and
//! then all of it at once.

use serde::Serialize;

use super::{Chosen, FileChoice, ProjectRef, choose};
use crate::{
    Result,
    error::ErrorCode,
    models::{InstalledMod, InstalledModpack, ModLoader, ModSource, ModType, NO_VERSION},
    modpacks::{items::PackItem, needs::RelatedMod},
    on_off::entry_file,
    pack_dir::PackDir,
    ports::SettingsStore,
    providers::{FileTarget, Project, ProjectFile},
};

mod around;
mod carry_out;
mod planner;
mod rest;

pub(super) use around::plan_around;
pub use carry_out::install_with_needed;
pub(super) use planner::Answers;
use rest::Rest;

/// A mod someone asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Wish {
    pub project: ProjectRef,
    pub file: FileChoice,
}

impl Wish {
    fn is_update(&self) -> bool {
        matches!(self.file, FileChoice::Resolved(_))
    }
}

/// What an install does, and what stands in its way.
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallPlan {
    /// The files that come into the pack, what the others need first.
    pub files: Vec<PlannedFile>,
    /// What they need and the pack has.
    pub present: Vec<Project>,
    /// Of those, what is off, with what that needs in turn. It is turned on.
    pub turned_on: Vec<RelatedMod>,
    /// What goes well with them. None of it is installed.
    pub optional: Vec<Project>,
    pub clashes: Vec<Clash>,
    /// What they need and nobody has a file of. The rest is installed.
    pub missing: Vec<Unavailable>,
    /// The updates that can't be had, or whose needs can't. They are left out.
    pub failed: Vec<FailedUpdate>,
    /// The point in the pack's [history](crate::pack_dir::history) from before,
    /// once it is done and if one could be kept.
    pub point: Option<u32>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedFile {
    pub details: Project,
    /// What its provider says about the file. A file an update check found
    /// long ago may be gone from there.
    pub listed: Option<ProjectFile>,
    /// The names of what needs it, none for what was asked for.
    pub needed_by: Vec<String>,
    /// What it is in the pack.
    #[serde(skip)]
    mod_type: ModType,
    #[serde(skip)]
    pub(super) chosen: Chosen,
    /// The id its progress goes by: the one it was asked for by.
    #[serde(skip)]
    progress_id: String,
    /// What is off needs nothing.
    #[serde(skip)]
    pub(super) is_off: bool,
    /// Whether the pack had no file of it, from either provider.
    #[serde(skip)]
    is_new: bool,
}

impl PlannedFile {
    /// A file that was asked for.
    pub(super) fn asked(details: Project, chosen: Chosen, is_off: bool) -> Self {
        Self {
            listed: chosen.listed.clone(),
            needed_by: Vec::new(),
            mod_type: details.mod_type,
            progress_id: chosen.project.id.clone(),
            is_new: true,
            details,
            chosen,
            is_off,
        }
    }
}

/// What takes an install back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Undo {
    /// What came into the pack.
    pub installed: Vec<PackItem>,
    pub turned_on: Vec<PackItem>,
}

/// Two mods of which one says that they don't work together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Clash {
    pub name: String,
    pub with: String,
}

/// A mod that is needed and can't be installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Unavailable {
    pub name: String,
    /// Its page, empty without one.
    pub url: String,
    pub needed_by: Vec<String>,
    /// The key of an [`ErrorCode`], or the error's own words.
    pub reason: String,
}

/// An update that isn't installed, so that the pack keeps the file it has, or
/// one of several new mods that can't be.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FailedUpdate {
    /// As in its [`Wish`].
    pub id: String,
    pub name: String,
    /// The key of an [`ErrorCode`], or the error's own words.
    pub reason: String,
}

impl InstallPlan {
    /// The files nobody asked for.
    pub fn came_along(&self) -> impl Iterator<Item = &PlannedFile> {
        self.files.iter().filter(|file| !file.needed_by.is_empty())
    }

    /// How to take back what it did, unless it took the place of a file, which
    /// is gone.
    pub fn undo(&self) -> Option<Undo> {
        let is_new = !self.files.is_empty() && self.files.iter().all(|file| file.is_new);
        let items = self.files.iter().map(|file| PackItem::Mod {
            source: file.details.source.clone(),
            id: file.details.id.clone(),
        });
        let turned_on = self.turned_on.iter().map(|related| related.item.clone());
        is_new.then(|| Undo {
            installed: items.collect(),
            turned_on: turned_on.collect(),
        })
    }
}

pub(super) const LOOKUPS_AT_ONCE: usize = 8;

/// Finds the files of `wishes` and of everything those need that `pack` doesn't
/// have from either provider. An error when a file that was asked for can't be
/// installed, or when the providers can't be reached. Of several updates only
/// those are left out that this is true of.
pub async fn plan_install(
    wishes: &[Wish],
    pack: &PackDir,
    settings: &impl SettingsStore,
) -> Result<InstallPlan> {
    Rest::of(wishes, pack)?.plan(settings).await
}

/// [`plan_install`] for many new mods, of which those that have no file are left
/// out too, and are in [`InstallPlan::failed`].
pub(super) async fn plan_what_exists(
    wishes: &[Wish],
    pack: &PackDir,
    settings: &impl SettingsStore,
) -> Result<InstallPlan> {
    Rest::of_what_exists(wishes, pack)?.plan(settings).await
}

/// What was asked for: a mod, a resource pack or a shader. The pack or the
/// project's record knows it.
async fn type_of(wish: &Wish, mods: &[InstalledMod]) -> Result<ModType> {
    let ProjectRef { provider, id } = &wish.project;
    let source = ModSource::from(*provider);
    let mut entries = mods.iter();
    let entry = entries.find(|entry| {
        entry.id == *id && entry.source == source && (!entry.name.is_empty() || wish.is_update())
    });
    let mod_type = match (&wish.file, entry) {
        (
            FileChoice::Newest {
                record: Some(record),
                ..
            },
            _,
        ) => record.mod_type,
        (_, Some(entry)) => entry.content_type(),
        _ => provider.project(id).await?.mod_type,
    };
    if !mod_type.is_in_modpacks() {
        return Err(ErrorCode::UnsupportedDownload.into());
    }
    Ok(mod_type)
}

/// The file `wish` means. An update that was found earlier is looked up again,
/// for what it needs.
async fn ask(
    wish: &Wish,
    mods: &[InstalledMod],
    pack: &PackDir,
    settings: &impl SettingsStore,
) -> Result<PlannedFile> {
    let Wish { project, file } = wish;
    let mod_type = type_of(wish, mods).await?;
    let mut chosen = choose(project, file.clone(), mod_type, Some(pack), settings).await?;
    if chosen.file.is_barred() {
        return Err(ErrorCode::ThirdPartyDownloadDisabled.into());
    }
    let provider = chosen.project.provider;
    if chosen.listed.is_none()
        && let Some(file_id) = provider.file_id_in(&chosen.file.download_url)
    {
        let release = provider.release(&chosen.project.id, &file_id).await?;
        chosen.listed = Some(release.listed);
        chosen.dependencies = release.dependencies;
    }
    let source = ModSource::from(provider);
    let entry = mods.iter().find(|entry| {
        entry.id == chosen.project.id && entry.source == source && !entry.name.is_empty()
    });
    let details = match entry {
        Some(entry) => Project::from(entry),
        None => provider.project(&chosen.project.id).await?,
    };
    let entry = details.installed_in(mods);
    let is_new = entry.is_none();
    let is_off = entry
        .and_then(|entry| entry_file(&pack.path(), entry))
        .is_some_and(|file| !file.is_on);
    Ok(PlannedFile {
        details,
        listed: chosen.listed.clone(),
        needed_by: Vec::new(),
        mod_type,
        chosen,
        progress_id: project.id.clone(),
        is_off,
        is_new,
    })
}

/// What the files that are needed have to be for: what was asked for, or else
/// the pack, or else what the first file is for.
fn needed_target(
    wishes: &[Wish],
    manifest: &InstalledModpack,
    asked: &[PlannedFile],
) -> FileTarget {
    let named = wishes.iter().find_map(|wish| match &wish.file {
        FileChoice::Newest {
            minecraft, loader, ..
        } => Some((minecraft.clone(), *loader)),
        _ => None,
    });
    let (mut minecraft, mut loader) =
        named.unwrap_or_else(|| (manifest.version.clone(), manifest.mod_loader));
    let listed = asked.iter().find_map(|file| file.listed.as_ref());
    if let Some(listed) = listed {
        if (minecraft == NO_VERSION || minecraft.is_empty())
            && let Some(version) = listed.minecraft_versions.last()
        {
            minecraft.clone_from(version);
        }
        if loader == ModLoader::Unknown {
            loader = listed.loaders.first().copied().unwrap_or(loader);
        }
    }
    FileTarget {
        minecraft: Some(minecraft),
        loader,
        mod_type: ModType::Mod,
        prereleases: false,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        cache::file_hash,
        fs::sha512_hex,
        install::several::plan_several,
        models::UniversalModFile,
        modpacks::items::switch_mods,
        providers::Provider,
        settings,
        test_support::{
            CollectingEvents, MemorySettings, ProviderServer, read_manifest, seed_pack,
            set_cache_dir, setup_mc_folder, zip_of,
        },
    };
    use std::path::Path;

    /// Modrinth with these mods, each with one file of one version called
    /// `<id>-file`, and what that says about others. The files of those called
    /// `lost` something are gone.
    async fn modrinth(mods: &[(&str, Value)]) -> ProviderServer {
        let server = ProviderServer::start().await;
        let project = |id: &str| {
            let kind = match id {
                "pack" => "resourcepack",
                "bundle" => "modpack",
                _ => "mod",
            };
            json!({ "id": id, "slug": format!("{id}-slug"), "title": id.to_uppercase(),
                "project_type": kind })
        };
        for (id, dependencies) in mods {
            let bytes = format!("{id} bytes");
            let version = json!({
                "id": format!("{id}-file"), "project_id": id,
                "date_published": "2026-01-01T00:00:00Z", "dependencies": dependencies,
                "game_versions": ["1.20.1"], "loaders": ["fabric"],
                "files": [{
                    "hashes": {
                        "sha1": file_hash(bytes.as_bytes()), "sha512": sha512_hex(bytes.as_bytes())
                    },
                    "url": server.url(format!("/data/{id}/versions/{id}-file/{id}.jar")),
                    "filename": format!("{id}.jar"), "primary": true, "size": bytes.len()
                }]
            });
            server.mock(|when, then| {
                when.path(format!("/v2/project/{id}/version"));
                then.status(200).json_body(json!([version]));
            });
            server.mock(|when, then| {
                when.path(format!("/v2/version/{id}-file"));
                then.status(200).json_body(version.clone());
            });
            server.mock(|when, then| {
                when.path(format!("/v2/project/{id}"));
                then.status(200).json_body(project(id));
            });
            server.mock(|when, then| {
                when.path(format!("/data/{id}/versions/{id}-file/{id}.jar"));
                let is_lost = id.starts_with("lost");
                then.status(if is_lost { 404 } else { 200 }).body(bytes);
            });
        }
        let known: Vec<String> = mods.iter().map(|(id, _)| id.to_string()).collect();
        server.mock(move |when, then| {
            when.path("/v2/projects");
            then.respond_with(move |request| {
                let asked = request
                    .query_params()
                    .iter()
                    .find(|(name, _)| name == "ids")
                    .map(|(_, ids)| serde_json::from_str::<Vec<String>>(ids).unwrap())
                    .unwrap();
                let found: Vec<_> = asked
                    .iter()
                    .filter(|id| known.contains(id))
                    .map(|id| project(id))
                    .collect();
                httpmock::HttpMockResponse::builder()
                    .status(200)
                    .header("content-type", "application/json")
                    .body(json!(found).to_string())
                    .build()
            });
        });
        server
    }

    fn names(ids: &str, kind: &str) -> Vec<Value> {
        ids.split_whitespace()
            .map(|id| json!({ "project_id": id, "dependency_type": kind }))
            .collect()
    }

    fn needs(ids: &str) -> Value {
        json!(names(ids, "required"))
    }

    fn wish(id: &str) -> Wish {
        Wish {
            project: ProjectRef {
                provider: Provider::Modrinth,
                id: id.into(),
            },
            file: FileChoice::Newest {
                minecraft: "1.20.1".into(),
                loader: ModLoader::Fabric,
                record: None,
            },
        }
    }

    fn entry(id: &str) -> InstalledMod {
        InstalledMod {
            name: id.to_uppercase(),
            slug: format!("{id}-slug"),
            ..InstalledMod::minimal(
                id.into(),
                ModSource::Modrinth,
                format!("https://cdn.modrinth.com/data/{id}/versions/{id}-file/{id}.jar"),
            )
        }
    }

    /// `id` before its update.
    fn old_entry(id: &str) -> InstalledMod {
        InstalledMod {
            download_url: format!("https://cdn.modrinth.com/data/{id}/versions/old/{id}-old.jar"),
            ..entry(id)
        }
    }

    /// What a check for updates leads to.
    async fn update(id: &str) -> Wish {
        let target = FileTarget {
            minecraft: Some("1.20.1".into()),
            loader: ModLoader::Fabric,
            mod_type: ModType::Mod,
            prereleases: false,
        };
        let newest = Provider::Modrinth.newest(id, &target).await.unwrap();
        Wish {
            file: FileChoice::Resolved(newest.file),
            ..wish(id)
        }
    }

    async fn plan(mc_folder: &Path, id: &str) -> InstallPlan {
        let pack = PackDir::open(mc_folder, "alpha").unwrap();
        plan_install(&[wish(id)], &pack, &MemorySettings::default())
            .await
            .unwrap()
    }

    async fn install(
        pack: &PackDir,
        settings: &MemorySettings,
        wishes: &[Wish],
    ) -> Result<InstallPlan> {
        let events = CollectingEvents::default();
        install_with_needed(wishes, pack, settings, &events, |_| Ok(())).await
    }

    fn files(plan: &InstallPlan) -> Vec<(&str, String)> {
        plan.files
            .iter()
            .map(|file| (file.details.id.as_str(), file.needed_by.join(", ")))
            .collect()
    }

    #[tokio::test]
    async fn what_a_mod_needs_comes_along_and_is_followed_to_the_end() {
        let _guard = set_cache_dir();
        let mut iris = names("sodium api gone", "required");
        iris.extend(names("menu", "optional"));
        iris.extend(names("optifine rubidium", "incompatible"));
        let _server = modrinth(&[
            ("iris", json!(iris)),
            ("sodium", needs("api iris")),
            ("api", needs("")),
            ("menu", needs("")),
            ("optifine", needs("")),
            ("rubidium", needs("")),
        ])
        .await;
        let (_dir, mc_folder) = setup_mc_folder();
        let rubidium = entry("rubidium");
        seed_pack(
            &mc_folder,
            vec![rubidium.clone()],
            &[("rubidium.jar", "here")],
        );

        let plan = plan(&mc_folder, "iris").await;
        assert_eq!(
            files(&plan),
            [
                ("api", "IRIS, SODIUM".to_string()),
                ("sodium", "IRIS".to_string()),
                ("iris", String::new()),
            ]
        );
        let optional: Vec<_> = plan.optional.iter().map(|it| it.id.as_str()).collect();
        assert_eq!(optional, ["menu"]);
        assert_eq!(
            plan.clashes,
            [Clash {
                name: "IRIS".into(),
                with: "RUBIDIUM".into()
            }],
            "nothing incompatible is offered, and what isn't here doesn't matter"
        );
        assert_eq!(plan.missing.len(), 1);
        assert_eq!(plan.missing[0].name, "gone");

        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let store = MemorySettings::default();
        install(&pack, &store, &[wish("iris")]).await.unwrap();
        let ids: Vec<_> = read_manifest(&mc_folder, "alpha")
            .mods
            .into_iter()
            .map(|entry| entry.id)
            .collect();
        assert_eq!(ids, ["rubidium", "api", "sodium", "iris"]);
        assert!(pack.path().join("api.jar").is_file());
        assert_eq!(store.get(&settings::MODRINTH_USAGE).unwrap(), 3);

        // Whoever turned the other one off has no clash.
        switch_mods(&pack, &[PackItem::of(&rubidium)], false).unwrap();
        assert!(
            super::tests::plan(&mc_folder, "iris")
                .await
                .clashes
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_resource_pack_comes_along_into_its_folder_and_a_modpack_does_not() {
        let _guard = set_cache_dir();
        let mods = [
            ("iris", needs("pack bundle")),
            ("pack", needs("")),
            ("bundle", needs("")),
        ];
        let _server = modrinth(&mods).await;
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, Vec::new(), &[]);
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let store = MemorySettings::default();

        let error = install(&pack, &store, &[wish("bundle")]).await.err();
        let code = error.and_then(|error| ErrorCode::classify(&error));
        assert_eq!(code, Some(ErrorCode::UnsupportedDownload));
        let plan = install(&pack, &store, &[wish("iris")]).await.unwrap();

        assert_eq!(
            files(&plan),
            [("pack", "IRIS".to_string()), ("iris", String::new())]
        );
        let missing: Vec<_> = plan.missing.iter().map(|it| it.name.as_str()).collect();
        assert_eq!(missing, ["bundle"]);
        let mods = read_manifest(&mc_folder, "alpha").mods;
        assert_eq!(mods[0].content_type(), ModType::ResourcePack);
        assert!(pack.path().join("resourcepacks/pack.jar").is_file());
        assert!(pack.path().join("iris.jar").is_file());

        // It is there from now on, and gets its update there.
        let plan = super::tests::plan(&mc_folder, "iris").await;
        assert_eq!(files(&plan), [("iris", String::new())]);
        install(&pack, &store, &[update("pack").await])
            .await
            .unwrap();
        assert!(pack.path().join("resourcepacks/pack.jar").is_file());
        assert!(!pack.path().join("pack.jar").exists());
    }

    #[tokio::test]
    async fn what_the_pack_has_stays_and_is_turned_on() {
        let _guard = set_cache_dir();
        let _server = modrinth(&[
            ("iris", needs("sodium loose")),
            ("sodium", needs("")),
            ("loose", needs("")),
        ])
        .await;
        let (_dir, mc_folder) = setup_mc_folder();
        // From the other provider, so that only its slug tells.
        let sodium = InstalledMod {
            source: ModSource::CurseForge,
            slug: "sodium-slug".into(),
            name: "Sodium".into(),
            ..InstalledMod::minimal(
                "394468".into(),
                ModSource::CurseForge,
                "https://edge.forgecdn.net/files/1/2/sodium.jar".into(),
            )
        };
        seed_pack(&mc_folder, vec![sodium.clone(), entry("api")], &[]);
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let jar = |metadata: &[u8]| zip_of(&[("fabric.mod.json", metadata)]);
        let sodium_jar = jar(br#"{"id":"sodium","depends":{"api":"*"}}"#);
        let api_jar = jar(br#"{"id":"api"}"#);
        std::fs::write(pack.path().join("sodium.jar.disabled"), sodium_jar).unwrap();
        std::fs::write(pack.path().join("api.jar.disabled"), api_jar).unwrap();
        // A jar nobody listed, with the mod in it.
        let loose = jar(br#"{"id":"loose_slug"}"#);
        std::fs::write(pack.path().join("loose.jar"), loose).unwrap();

        let plan = plan(&mc_folder, "iris").await;
        assert_eq!(files(&plan), [("iris", String::new())]);
        let present: Vec<_> = plan.present.iter().map(|it| it.id.as_str()).collect();
        assert_eq!(present, ["sodium", "loose"]);
        let turned_on: Vec<_> = plan
            .turned_on
            .iter()
            .map(|it| (it.name.as_str(), it.because_of.join(", ")))
            .collect();
        assert_eq!(
            turned_on,
            [("Sodium", "IRIS".into()), ("API", "Sodium".to_string())]
        );

        let settings = MemorySettings::default();
        let done = install(&pack, &settings, &[wish("iris")]).await.unwrap();
        for name in ["iris.jar", "sodium.jar", "api.jar"] {
            assert!(pack.path().join(name).is_file(), "{name}");
        }
        let undo = done.undo().unwrap();
        assert_eq!(undo.installed, [PackItem::of(&entry("iris"))]);
        let turned_on = [PackItem::of(&sodium), PackItem::of(&entry("api"))];
        assert_eq!(undo.turned_on, turned_on);
        let again = install(&pack, &settings, &[wish("iris")]).await.unwrap();
        assert_eq!(again.undo(), None, "what was there before is gone");
    }

    #[tokio::test]
    async fn what_only_the_replaced_jar_brings_comes_along() {
        let _guard = set_cache_dir();
        let mut iris = names("sodium", "required");
        iris.extend(names("menu", "optional"));
        let _server = modrinth(&[
            ("iris", json!(iris)),
            ("sodium", needs("")),
            ("menu", needs("")),
        ])
        .await;
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, vec![old_entry("iris")], &[]);
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let about = br#"{"id":"iris","provides":["sodium-slug","menu-slug"]}"#;
        let jar = zip_of(&[("fabric.mod.json", about)]);
        std::fs::write(pack.path().join("iris-old.jar"), jar).unwrap();

        let settings = MemorySettings::default();
        let plan = install(&pack, &settings, &[update("iris").await])
            .await
            .unwrap();

        assert_eq!(
            files(&plan),
            [("sodium", "IRIS".into()), ("iris", String::new())]
        );
        assert!(plan.present.is_empty());
        let optional: Vec<_> = plan.optional.iter().map(|it| it.id.as_str()).collect();
        assert_eq!(optional, ["menu"]);
        assert!(pack.path().join("sodium.jar").is_file());
    }

    #[tokio::test]
    async fn an_update_of_a_mod_that_is_off_brings_nothing_along() {
        let _guard = set_cache_dir();
        let _server = modrinth(&[("iris", needs("sodium")), ("sodium", needs(""))]).await;
        let (_dir, mc_folder) = setup_mc_folder();
        let old = old_entry("iris");
        for (file, expected) in [("iris-old.jar", 2), ("iris-old.jar.disabled", 1)] {
            let folder = mc_folder.join("modpacks/alpha");
            let _ = std::fs::remove_dir_all(&folder);
            seed_pack(&mc_folder, vec![old.clone()], &[(file, "old")]);
            let pack = PackDir::open(&mc_folder, "alpha").unwrap();
            let settings = MemorySettings::default();
            let plan = install(&pack, &settings, &[update("iris").await])
                .await
                .unwrap();
            assert_eq!(plan.files.len(), expected, "{file}");
            assert_eq!(
                pack.path().join("iris.jar").exists(),
                file == "iris-old.jar"
            );
            // Only what came along is new.
            let counted = settings.get(&settings::MODRINTH_USAGE).unwrap();
            assert_eq!(counted, expected as i64 - 1);
        }
    }

    #[tokio::test]
    async fn an_install_that_cannot_go_on_leaves_the_pack_as_it_was() {
        let _guard = set_cache_dir();
        let _server = modrinth(&[
            ("iris", needs("lost")),
            ("lost", needs("")),
            ("fine", needs("")),
        ])
        .await;
        let (_dir, mc_folder) = setup_mc_folder();
        let before = seed_pack(&mc_folder, vec![old_entry("lost")], &[]);
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();

        let settings = MemorySettings::default();
        // One of these isn't an update, and the other has nothing beside it.
        for wishes in [vec![wish("lost"), wish("fine")], vec![update("lost").await]] {
            assert!(install(&pack, &settings, &wishes).await.is_err());
        }
        // Nor does one that mustn't change anything by the time it could.
        let asked = std::cell::Cell::new(0);
        let refused = |_: &InstallPlan| {
            asked.set(asked.get() + 1);
            match asked.get() {
                1 => Ok(()),
                _ => Err(ErrorCode::InstanceRunning.into()),
            }
        };
        let (wishes, events) = ([wish("fine")], CollectingEvents::default());
        let install = install_with_needed(&wishes, &pack, &settings, &events, refused);
        assert!(install.await.is_err());
        let manifest = std::fs::read_to_string(pack.path().join("modConfigV2.json")).unwrap();
        assert_eq!(manifest, before);
        assert!(!pack.path().join("fine.jar").exists());
    }

    #[tokio::test]
    async fn an_update_that_cannot_be_had_does_not_hold_back_the_others() {
        let _guard = set_cache_dir();
        let server = modrinth(&[
            ("iris", needs("sodium api")),
            ("sodium", needs("")),
            ("api", needs("")),
            ("lost", needs("menu")),
            ("menu", needs("")),
            ("needy", needs("api between")),
            ("between", needs("lostlib")),
            ("lostlib", needs("")),
        ])
        .await;
        let (_dir, mc_folder) = setup_mc_folder();
        let names = ["iris", "lost", "needy", "unlisted"];
        let jars: Vec<_> = names.iter().map(|name| format!("{name}-old.jar")).collect();
        let jars: Vec<_> = jars.iter().map(|jar| (jar.as_str(), "old")).collect();
        seed_pack(&mc_folder, names.map(old_entry).to_vec(), &jars);
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let mut wishes = Vec::new();
        for name in ["iris", "lost", "needy"] {
            wishes.push(update(name).await);
        }
        // Its provider doesn't know it any more.
        wishes.push(match update("api").await.file {
            FileChoice::Resolved(file) => Wish {
                file: FileChoice::Resolved(UniversalModFile {
                    download_url: server.url("/data/unlisted/versions/gone/unlisted.jar"),
                    ..file
                }),
                ..wish("unlisted")
            },
            _ => unreachable!(),
        });

        let done = install(&pack, &MemorySettings::default(), &wishes).await;
        let done = done.unwrap();
        let needed_by_iris = "IRIS".to_string();
        assert_eq!(
            files(&done),
            [
                ("api", needed_by_iris.clone()),
                ("sodium", needed_by_iris),
                ("iris", String::new()),
            ]
        );
        let mut failed: Vec<_> = done.failed.iter().map(|it| it.name.as_str()).collect();
        failed.sort();
        assert_eq!(failed, ["LOST", "NEEDY", "UNLISTED"]);
        for (jar, is_there) in [
            ("iris.jar", true),
            ("sodium.jar", true),
            ("lost-old.jar", true),
            ("needy-old.jar", true),
            ("menu.jar", false),
            ("between.jar", false),
            ("iris-old.jar", false),
        ] {
            assert_eq!(pack.path().join(jar).is_file(), is_there, "{jar}");
        }
    }

    #[tokio::test]
    async fn of_several_new_mods_those_are_named_that_the_pack_cannot_have() {
        let _guard = set_cache_dir();
        let server = modrinth(&[("iris", needs("api")), ("api", needs(""))]).await;
        server.mock(|when, then| {
            when.path("/v2/project/old/version");
            then.status(200).json_body(json!([]));
        });
        let mut down = server.mock(|when, then| {
            when.path("/v2/project/down/version");
            then.status(503);
        });
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, vec![entry("there")], &[("there.jar", "jar")]);
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let settings = MemorySettings::default();
        let liked = |ids: &[&str]| -> Vec<Project> {
            ids.iter().map(|id| Project::from(&entry(id))).collect()
        };

        let bundle = Project {
            mod_type: ModType::Modpack,
            ..liked(&["bundle"]).remove(0)
        };
        let asked = [liked(&["iris", "there", "old", "iris"]), vec![bundle]].concat();
        let several = plan_several(asked, &pack, &settings).await.unwrap();
        let names = |projects: &[FailedUpdate]| -> Vec<_> {
            projects.iter().map(|it| it.name.clone()).collect()
        };
        assert_eq!(several.present, liked(&["there"]));
        assert_eq!(names(&several.unavailable), ["BUNDLE", "OLD"]);
        assert_eq!(several.unavailable[1].reason, "noVersion");
        assert_eq!(
            files(&several.plan),
            [("api", "IRIS".to_string()), ("iris", String::new())]
        );
        assert!(!pack.path().join("iris.jar").exists());
        let done = install(&pack, &settings, &several.wishes).await.unwrap();
        assert_eq!(done.files.len(), 2);
        assert!(pack.path().join("iris.jar").exists());

        // One that nobody could ask about isn't one that doesn't exist.
        let error = plan_several(liked(&["down"]), &pack, &settings).await;
        assert!(crate::error::is_temporary(&error.err().unwrap()));
        down.delete();
        let none = plan_several(liked(&["old"]), &pack, &settings)
            .await
            .unwrap();
        assert!(none.wishes.is_empty() && none.plan.files.is_empty());

        // Nor is one that the other provider may have.
        #[cfg(feature = "curseforge")]
        for first in ["modrinth", "curseforge"] {
            let _down = server.mock(|when, then| {
                when.path_prefix("/v1/mods");
                then.status(503);
            });
            settings
                .edit(|values| drop(values.insert("preferredProvider".into(), json!(first))))
                .unwrap();
            let old = Project {
                slug: "old".into(),
                ..liked(&["old"]).remove(0)
            };
            let error = plan_several(vec![old], &pack, &settings).await;
            let error = error.err().expect(first);
            assert!(crate::error::is_temporary(&error), "{first}: {error:#}");
        }
    }
}
