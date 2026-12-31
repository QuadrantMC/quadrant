//! Installing mods with what they need: a plan first, which can be shown, and
//! then all of it at once.

use futures::{StreamExt as _, TryStreamExt as _, stream};
use serde::Serialize;

use super::{Chosen, Download, FileChoice, ProgressOf, ProjectRef, choose, count_installed};
use crate::{
    Result,
    error::ErrorCode,
    models::{InstalledMod, InstalledModpack, ModLoader, ModSource, ModType, NO_VERSION},
    modpacks::{items::switch_mods, needs::RelatedMod},
    on_off::entry_file,
    pack_dir::PackDir,
    ports::{EventSink, SettingsStore},
    providers::{FileTarget, Project, ProjectFile},
};

mod planner;

use planner::Planner;

/// A mod someone asked for.
#[derive(Debug, Clone, PartialEq)]
pub struct Wish {
    pub project: ProjectRef,
    pub file: FileChoice,
}

/// What an install does, and what stands in its way.
#[derive(Serialize)]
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
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedFile {
    pub details: Project,
    /// What its provider says about the file. A file an update check found
    /// long ago may be gone from there.
    pub listed: Option<ProjectFile>,
    /// The names of what needs it, none for what was asked for.
    pub needed_by: Vec<String>,
    #[serde(skip)]
    chosen: Chosen,
    /// The id its progress goes by: the one it was asked for by.
    #[serde(skip)]
    progress_id: String,
    /// What is off needs nothing.
    #[serde(skip)]
    is_off: bool,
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

impl InstallPlan {
    /// The files nobody asked for.
    pub fn came_along(&self) -> impl Iterator<Item = &PlannedFile> {
        self.files.iter().filter(|file| !file.needed_by.is_empty())
    }
}

const LOOKUPS_AT_ONCE: usize = 8;
const DOWNLOADS_AT_ONCE: usize = 6;

/// Finds the files of `wishes` and of everything those need that `pack` doesn't
/// have from either provider. An error when a file that was asked for can't be
/// installed, or when the providers can't be reached.
pub async fn plan_install(
    wishes: &[Wish],
    pack: &PackDir,
    settings: &impl SettingsStore,
) -> Result<InstallPlan> {
    let manifest = pack.manifest_or_empty()?;
    let lookups: Vec<_> = wishes
        .iter()
        .map(|wish| ask(wish, &manifest.mods, pack, settings))
        .collect();
    let asked: Vec<_> = stream::iter(lookups)
        .buffered(LOOKUPS_AT_ONCE)
        .try_collect()
        .await?;
    let target = needed_target(wishes, &manifest, &asked);
    let mut planner = Planner::new(pack, manifest.mods, target, asked, settings).await?;
    planner.follow_all(settings).await?;
    let mut plan = planner.finish();
    plan.files.reverse();
    Ok(plan)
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
    let mut chosen = choose(project, file.clone(), ModType::Mod, Some(pack), settings).await?;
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
    let is_off = details
        .installed_in(mods)
        .and_then(|entry| entry_file(&pack.path(), entry))
        .is_some_and(|file| !file.is_on);
    Ok(PlannedFile {
        details,
        listed: chosen.listed.clone(),
        needed_by: Vec::new(),
        chosen,
        progress_id: project.id.clone(),
        is_off,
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

/// Does what the plan says. Everything is downloaded before the first file goes
/// into the pack, so one that can't be had leaves the pack as it was. Done
/// again after an interruption, it does what is left. `may_change` is asked in
/// between, as the downloads can take long.
pub async fn install_planned(
    plan: &InstallPlan,
    pack: &PackDir,
    settings: &impl SettingsStore,
    events: &impl EventSink,
    may_change: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let progress: Vec<_> = plan
        .files
        .iter()
        .map(|file| ProgressOf {
            mod_id: file.progress_id.clone(),
            modpack: Some(pack.name().to_string()),
            events,
        })
        .collect();
    let files = plan.files.iter().zip(&progress);
    let downloads: Vec<_> = files
        .map(|(file, progress)| Download::start(&file.chosen, progress))
        .collect();
    let downloads: Vec<_> = stream::iter(downloads)
        .buffered(DOWNLOADS_AT_ONCE)
        .try_collect()
        .await?;
    may_change()?;
    let mut counted = Vec::new();
    for ((file, download), progress) in plan.files.iter().zip(downloads).zip(&progress) {
        download.put_in_pack(pack.clone(), progress).await?;
        if !file.chosen.is_update {
            counted.push(file.chosen.project.provider);
        }
    }
    count_installed(settings, &counted);
    if !plan.turned_on.is_empty() {
        let items: Vec<_> = plan.turned_on.iter().map(|it| it.item.clone()).collect();
        let pack = pack.clone();
        tokio::task::spawn_blocking(move || switch_mods(&pack, &items, true)).await??;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{
        cache::file_hash,
        fs::sha512_hex,
        modpacks::items::{PackItem, switch_mods},
        providers::Provider,
        settings,
        test_support::{
            CollectingEvents, MemorySettings, ProviderServer, read_manifest, seed_pack,
            set_cache_dir, setup_mc_folder, zip_of,
        },
    };
    use std::path::Path;

    /// Modrinth with these mods, each with one file of one version called
    /// `<id>-file`, and what that says about others.
    async fn modrinth(mods: &[(&str, Value)]) -> ProviderServer {
        let server = ProviderServer::start().await;
        let project = |id: &str| {
            let kind = if id == "pack" { "resourcepack" } else { "mod" };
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
                then.status(200).body(bytes);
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

    async fn plan(mc_folder: &Path, id: &str) -> InstallPlan {
        let pack = PackDir::open(mc_folder, "alpha").unwrap();
        plan_install(&[wish(id)], &pack, &MemorySettings::default())
            .await
            .unwrap()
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
        install_planned(
            &plan,
            &pack,
            &store,
            &CollectingEvents::default(),
            || Ok(()),
        )
        .await
        .unwrap();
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
    async fn only_mods_come_along() {
        let _guard = set_cache_dir();
        let mods = [("iris", needs("pack")), ("pack", needs(""))];
        let _server = modrinth(&mods).await;
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, Vec::new(), &[]);

        let plan = plan(&mc_folder, "iris").await;
        assert_eq!(files(&plan), [("iris", String::new())]);
        let missing: Vec<_> = plan.missing.iter().map(|it| it.name.as_str()).collect();
        assert_eq!(missing, ["PACK"]);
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
        install_planned(
            &plan,
            &pack,
            &settings,
            &CollectingEvents::default(),
            || Ok(()),
        )
        .await
        .unwrap();
        for name in ["iris.jar", "sodium.jar", "api.jar"] {
            assert!(pack.path().join(name).is_file(), "{name}");
        }
    }

    #[tokio::test]
    async fn an_update_of_a_mod_that_is_off_brings_nothing_along() {
        let _guard = set_cache_dir();
        let _server = modrinth(&[("iris", needs("sodium")), ("sodium", needs(""))]).await;
        let (_dir, mc_folder) = setup_mc_folder();
        let old = InstalledMod {
            download_url: "https://cdn.modrinth.com/data/iris/versions/old/iris-old.jar".into(),
            ..entry("iris")
        };
        for (file, expected) in [("iris-old.jar", 2), ("iris-old.jar.disabled", 1)] {
            let folder = mc_folder.join("modpacks/alpha");
            let _ = std::fs::remove_dir_all(&folder);
            seed_pack(&mc_folder, vec![old.clone()], &[(file, "old")]);
            let pack = PackDir::open(&mc_folder, "alpha").unwrap();
            let settings = MemorySettings::default();
            let target = FileTarget {
                minecraft: Some("1.20.1".into()),
                loader: ModLoader::Fabric,
                mod_type: ModType::Mod,
                prereleases: false,
            };
            let newest = Provider::Modrinth.newest("iris", &target).await.unwrap();
            let update = Wish {
                file: FileChoice::Resolved(newest.file),
                ..wish("iris")
            };
            let plan = plan_install(&[update], &pack, &settings).await.unwrap();
            assert_eq!(plan.files.len(), expected, "{file}");
            install_planned(
                &plan,
                &pack,
                &settings,
                &CollectingEvents::default(),
                || Ok(()),
            )
            .await
            .unwrap();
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
        let mods = [("iris", needs("sodium")), ("sodium", needs(""))];
        let server = modrinth(&mods).await;
        let (_dir, mc_folder) = setup_mc_folder();
        let before = seed_pack(&mc_folder, Vec::new(), &[]);
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let mut plan = plan(&mc_folder, "iris").await;
        plan.files[0].chosen.file.download_url = server.url("/nowhere/sodium.jar");

        let settings = MemorySettings::default();
        let events = CollectingEvents::default();
        assert!(
            install_planned(&plan, &pack, &settings, &events, || Ok(()))
                .await
                .is_err()
        );
        // Nor does one that mustn't change anything by the time it could.
        let plan = super::tests::plan(&mc_folder, "iris").await;
        let refused = || Err(ErrorCode::InstanceRunning.into());
        assert!(
            install_planned(&plan, &pack, &settings, &events, refused)
                .await
                .is_err()
        );
        let manifest = std::fs::read_to_string(pack.path().join("modConfigV2.json")).unwrap();
        assert_eq!(manifest, before);
        assert!(!pack.path().join("iris.jar").exists());
    }
}
