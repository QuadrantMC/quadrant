//! Resource packs, shaders and data packs: files that no manifest lists.
//!
//! Where one comes from is found out by its hashes when somebody asks, with
//! [`look_up`], which also finds a newer file. [`rules`] keeps what was decided
//! about one. Putting the newer file in the place of the old one is up to
//! [`content`](crate::content) and the launcher's worlds, because other files
//! name them.

pub mod rules;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::SystemTime,
};

use chrono::{DateTime, Utc};
use futures::{StreamExt as _, stream};
use once_cell::sync::Lazy;
use serde::Serialize;

use crate::{
    Result,
    download::{get_file, safe_download_file_name},
    error::ErrorCode,
    events::{HostEvent, ModProgress, ModStage, Progress},
    fs::{Hashes, hash_file, is_single_path_component},
    install::count_installed,
    models::{ModSource, ModType},
    on_off::{DiskFile, find_file},
    ports::{EventSink, SettingsStore},
    providers::{
        FileQuery, IdentifiedMod, ProjectFile, Provider, ReleaseType, UnknownJar,
        curseforge_fingerprint::compute_hash, identify_jars,
    },
    settings::Setting,
    twins::enabled_providers,
};
use rules::{LooseRules, rules_in};

/// Whether prereleases are offered of what has no rule of its own.
static PRERELEASES: Setting<bool> = Setting::new("modPrereleases", || false);

/// The largest file that is looked up. It is read as a whole for that.
const MAX_FILE: u64 = 1024 * 1024 * 1024;
/// How many projects are asked about at once.
const AT_ONCE: usize = 6;

/// What a file is on a provider.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LooseProject {
    pub source: ModSource,
    pub id: String,
    /// The file's name if the provider didn't tell the project's.
    pub name: String,
    pub icon_url: String,
    pub url: String,
}

/// A newer file of a project.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LooseUpdate {
    pub file_id: String,
    pub name: String,
    pub file_name: String,
    pub release_type: ReleaseType,
    pub published: DateTime<Utc>,
    /// In bytes.
    pub size: u64,
    /// False when its author bars other apps from downloading it, so that it has
    /// to be got from the project's page.
    #[serde(rename = "downloadable")]
    pub distributable: bool,
}

/// What is known of a file.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LooseFile {
    /// As the listing has it.
    pub file_name: String,
    /// What was looked up, to notice when the file is another one by then.
    #[serde(skip)]
    pub(crate) sha512: String,
    /// `None` if no provider has exactly this file.
    pub project: Option<LooseProject>,
    pub rules: LooseRules,
    /// Always `None` for a locked one.
    pub update: Option<LooseUpdate>,
}

/// The answer of [`look_up`].
#[derive(Serialize, Debug, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LooseFiles {
    pub files: Vec<LooseFile>,
    /// A provider didn't answer something, so more may be known of a file.
    pub provider_check_failed: bool,
}

/// What an update has to be for.
#[derive(Debug, Clone, Copy)]
pub struct WantedFiles<'a> {
    pub mod_type: ModType,
    /// `None` for whatever the newest is made for.
    pub minecraft: Option<&'a str>,
}

/// Whether the settings want prereleases of whatever has no rule of its own.
pub(crate) fn offers_prereleases(settings: &impl SettingsStore) -> Result<bool> {
    settings.get(&PRERELEASES)
}

/// Finds out which projects the files of `folder` belong to, by what is in them,
/// and whether those have newer ones. A folder that was unzipped is nobody's.
pub async fn look_up(
    folder: &Path,
    file_names: Vec<String>,
    wanted: WantedFiles<'_>,
    settings: &impl SettingsStore,
) -> Result<LooseFiles> {
    let providers = enabled_providers(&settings.entries()?);
    let prereleases = offers_prereleases(settings)?;
    let own_folder = folder.to_path_buf();
    let names = file_names.clone();
    let unknown = tokio::task::spawn_blocking(move || {
        let files = names.into_iter();
        files
            .filter_map(|name| read_unknown(&own_folder, name))
            .collect::<Vec<_>>()
    })
    .await?;
    let has = |provider| providers.contains(&provider);
    let found = identify_jars(&unknown, has(Provider::CurseForge), has(Provider::Modrinth)).await;
    if let Some(error) = &found.modrinth_error {
        log::warn!("Modrinth could not identify the files: {error:#}");
    }
    let all_rules = rules_in(folder);
    let checks = file_names.into_iter().map(|file_name| {
        let preferred = providers.iter().find_map(|provider| {
            found.mods.iter().find(|it| {
                it.file_name == file_name && it.installed_mod.source.site() == Some(*provider)
            })
        });
        let all_rules = &all_rules;
        async move {
            let Some(found) = preferred else {
                let file = LooseFile {
                    file_name,
                    sha512: String::new(),
                    project: None,
                    rules: LooseRules::default(),
                    update: None,
                };
                return (file, true);
            };
            let entry = &found.installed_mod;
            let rules = all_rules.of(&entry.source, &entry.id);
            let (project, update) = tokio::join!(
                describe(found),
                find_update(found, wanted, rules, prereleases)
            );
            let has_all = project.is_some() && update.is_ok();
            let file = LooseFile {
                project: Some(project.unwrap_or_else(|| LooseProject {
                    source: entry.source.clone(),
                    id: entry.id.clone(),
                    name: file_name.clone(),
                    icon_url: String::new(),
                    url: String::new(),
                })),
                file_name,
                sha512: entry.sha512.clone().unwrap_or_default(),
                rules,
                update: update.unwrap_or_else(|error| {
                    log::warn!("Couldn't look for a newer file: {error:#}");
                    None
                }),
            };
            (file, has_all)
        }
    });
    let checked: Vec<_> = stream::iter(checks).buffered(AT_ONCE).collect().await;
    let has_failed = found.modrinth_error.is_some()
        || found.curseforge_failed
        || checked.iter().any(|(_, has_all)| !has_all);
    Ok(LooseFiles {
        files: checked.into_iter().map(|(file, _)| file).collect(),
        provider_check_failed: has_failed,
    })
}

impl LooseFile {
    /// Downloads what [`look_up`] found and returns its name and where it is.
    pub(crate) async fn download_update(
        &self,
        settings: &impl SettingsStore,
        events: &impl EventSink,
    ) -> Result<(String, PathBuf)> {
        let found = self.project.as_ref().zip(self.update.as_ref());
        let (project, update) = found.ok_or(ErrorCode::NoVersion)?;
        let provider = project.source.provider()?;
        download(
            provider,
            &project.id,
            &update.file_id,
            false,
            settings,
            events,
        )
        .await
    }
}

async fn describe(found: &IdentifiedMod) -> Option<LooseProject> {
    let entry = &found.installed_mod;
    let project = entry.source.site()?.project(&entry.id).await;
    let project = project
        .inspect_err(|error| log::warn!("Couldn't ask what {} is: {error:#}", found.file_name))
        .ok()?;
    Some(LooseProject {
        source: project.source,
        id: project.id,
        name: project.name,
        icon_url: project.mod_icon_url,
        url: project.url,
    })
}

async fn find_update(
    found: &IdentifiedMod,
    wanted: WantedFiles<'_>,
    rules: LooseRules,
    prereleases: bool,
) -> Result<Option<LooseUpdate>> {
    let entry = &found.installed_mod;
    let Some((provider, installed)) = entry.source.site().zip(found.published) else {
        return Ok(None);
    };
    if rules.locked {
        return Ok(None);
    }
    let minecraft = wanted.minecraft.map(String::from);
    let files = files_of(provider, &entry.id, wanted.mod_type, minecraft).await?;
    let newest = pick(&files, rules.prereleases.allows(prereleases));
    let newest = newest.filter(|file| file.published > installed);
    Ok(newest.map(|file| LooseUpdate {
        file_id: file.id.clone(),
        name: file.name.clone(),
        file_name: file.file_name.clone(),
        release_type: file.release_type,
        published: file.published,
        size: file.size,
        distributable: file.distributable,
    }))
}

/// The newest files of a project. Modrinth has a data pack among the versions of
/// a mod, told apart by its loader.
pub(crate) async fn files_of(
    provider: Provider,
    id: &str,
    mod_type: ModType,
    minecraft: Option<String>,
) -> Result<Vec<ProjectFile>> {
    let page = if mod_type == ModType::DataPack {
        provider.data_pack_files(id, minecraft).await?
    } else {
        let query = FileQuery {
            minecraft,
            loader: None,
            offset: 0,
        };
        provider.files(id, query).await?
    };
    Ok(page.files)
}

/// The newest release, or with `prereleases` the newest file. Where there is no
/// release at all, the newest prerelease has to do.
pub(crate) fn pick(files: &[ProjectFile], prereleases: bool) -> Option<&ProjectFile> {
    let newest = |any: bool| {
        files
            .iter()
            .filter(|file| any || file.release_type == ReleaseType::Release)
            .max_by_key(|file| file.published)
    };
    newest(prereleases).or_else(|| newest(true))
}

/// Downloads one of a project's files and returns its name and where it is.
/// [`HostEvent::ModProgress`] tells how far it is. One that wasn't there before
/// counts as usage.
pub(crate) async fn download(
    provider: Provider,
    id: &str,
    file_id: &str,
    is_new: bool,
    settings: &impl SettingsStore,
    events: &impl EventSink,
) -> Result<(String, PathBuf)> {
    let file = provider.release(id, file_id).await?.file;
    if file.is_barred() {
        return Err(ErrorCode::ThirdPartyDownloadDisabled.into());
    }
    let file_name = safe_download_file_name(&file.download_url, &provider.into())?;
    let report = |progress| {
        events.publish(HostEvent::ModProgress(ModProgress {
            mod_id: id.to_string(),
            modpack: None,
            stage: ModStage::Download,
            progress,
        }))
    };
    let path = get_file(file, |progress: Progress| report(progress)).await?;
    if is_new {
        count_installed(settings, &[provider]);
    }
    Ok((file_name, path))
}

/// Whether the file at `path` is what [`look_up`] called it: the provider's file
/// at this address, and none that somebody else has put there.
pub(crate) fn is_file(path: &Path, sha512: &str) -> bool {
    hash_file(path).is_ok_and(|hashes| hashes.sha512.eq_ignore_ascii_case(sha512))
}

/// Hashes that were taken before, for as long as the file doesn't change.
type Known = HashMap<(PathBuf, u64, SystemTime), Arc<(Hashes, u32)>>;
static KNOWN: Lazy<Mutex<Known>> = Lazy::new(Mutex::default);

fn read_unknown(folder: &Path, file_name: String) -> Option<UnknownJar> {
    if !is_single_path_component(&file_name) {
        return None;
    }
    let DiskFile { path, is_on } = find_file(folder, &file_name)?;
    let metadata = path.metadata().ok()?;
    if !metadata.is_file() || metadata.len() > MAX_FILE {
        return None;
    }
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let key = (path.clone(), metadata.len(), metadata.modified().ok()?);
    let before = known().get(&key).cloned();
    let hashes = match before {
        Some(hashes) => hashes,
        None => {
            let contents = std::fs::read(&path)
                .inspect_err(|error| log::warn!("Can't read {}: {error}", path.display()))
                .ok()?;
            let hashes = Arc::new((Hashes::of(&contents), compute_hash(&contents)));
            known().insert(key, hashes.clone());
            hashes
        }
    };
    let (Hashes { sha1, sha512 }, fingerprint) = &*hashes;
    Some(UnknownJar {
        file_name,
        size: metadata.len(),
        is_jar: false,
        sha1: sha1.clone(),
        sha512: sha512.clone(),
        fingerprint: *fingerprint,
        is_on,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        models::ModLoader,
        test_support::{MemorySettings, ProviderServer},
    };
    use httpmock::Method::{GET, POST};
    use rules::{PrereleaseChoice, set_rules};
    use serde_json::json;

    pub fn file(id: &str, day: u32, release_type: ReleaseType) -> ProjectFile {
        ProjectFile {
            id: id.into(),
            name: id.into(),
            file_name: format!("{id}.zip"),
            minecraft_versions: vec!["1.21.1".into()],
            loaders: Vec::<ModLoader>::new(),
            release_type,
            published: format!("2026-01-{day:02}T00:00:00Z").parse().unwrap(),
            download_count: 0,
            size: 1,
            distributable: true,
        }
    }

    #[test]
    fn a_prerelease_is_only_picked_when_wanted_or_when_nothing_else_is_there() {
        use ReleaseType::{Alpha, Beta, Release};
        let files = [
            file("old", 1, Release),
            file("beta", 3, Beta),
            file("new", 2, Release),
        ];
        let id = |file: Option<&ProjectFile>| file.map(|file| file.id.clone()).unwrap();
        assert_eq!(id(pick(&files, false)), "new");
        assert_eq!(id(pick(&files, true)), "beta");
        let early = [file("a", 1, Alpha), file("b", 2, Beta)];
        assert_eq!(id(pick(&early, false)), "b");
        assert_eq!(pick(&[], true), None);
    }

    /// Modrinth with the project `project`, whose `old` file is from 2026-01-02.
    pub fn modrinth_with(
        server: &ProviderServer,
        project: &str,
        old: &[u8],
        versions: serde_json::Value,
    ) {
        let sha1 = Hashes::of(old).sha1;
        let old = json!({
            "id": "old", "project_id": project, "date_published": "2026-01-02T00:00:00Z",
            "files": [{
                "hashes": { "sha1": sha1, "sha512": Hashes::of(old).sha512 },
                "url": "https://cdn.modrinth.com/data/x/Old.zip",
                "filename": "Old.zip", "primary": true, "size": 3
            }]
        });
        server.mock(|when, then| {
            when.method(POST).path("/v2/version_files");
            then.status(200).json_body(json!({ sha1: old }));
        });
        server.mock(|when, then| {
            when.method(GET).path("/v2/projects");
            then.status(200)
                .json_body(json!([{ "id": project, "status": "approved" }]));
        });
        server.mock(|when, then| {
            when.method(GET).path(format!("/v2/project/{project}"));
            then.status(200).json_body(json!({
                "id": project, "project_type": "resourcepack", "slug": "faithful",
                "title": "Faithful", "icon_url": "https://cdn.modrinth.com/icon.png"
            }));
        });
        server.mock(|when, then| {
            when.method(GET)
                .path(format!("/v2/project/{project}/version"))
                .query_param("game_versions", "[\"1.21.1\"]");
            then.status(200).json_body(versions);
        });
    }

    pub fn version(
        id: &str,
        day: u32,
        kind: &str,
        url: &str,
        contents: &[u8],
    ) -> serde_json::Value {
        let Hashes { sha1, sha512 } = Hashes::of(contents);
        json!({
            "id": id, "project_id": "P", "name": id, "version_type": kind,
            "date_published": format!("2026-01-{day:02}T00:00:00Z"),
            "files": [{
                "hashes": { "sha1": sha1, "sha512": sha512 }, "url": url,
                "filename": url.rsplit('/').next(), "primary": true, "size": contents.len()
            }]
        })
    }

    #[tokio::test]
    async fn a_file_is_recognised_by_what_is_in_it_and_gets_newer_ones_only() {
        let server = ProviderServer::start().await;
        let url = "https://cdn.modrinth.com/data/x/New.zip";
        let versions = json!([
            version("beta", 9, "beta", url, b"beta"),
            version("new", 5, "release", url, b"new"),
        ]);
        modrinth_with(&server, "P", b"old", versions);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("renamed.zip.disabled"), "old").unwrap();
        std::fs::write(dir.path().join("own.zip"), "own").unwrap();
        std::fs::create_dir(dir.path().join("folder")).unwrap();
        let settings = MemorySettings::with(json!({ "curseforge": false }));
        let look = async || {
            let names = ["renamed.zip", "own.zip", "folder", "../own.zip"];
            let names = names.map(String::from).to_vec();
            let wanted = WantedFiles {
                mod_type: ModType::ResourcePack,
                minecraft: Some("1.21.1"),
            };
            look_up(dir.path(), names, wanted, &settings).await.unwrap()
        };

        let found = look().await;
        assert!(!found.provider_check_failed);
        assert_eq!(found.files.len(), 4);
        let faithful = &found.files[0];
        assert_eq!(faithful.project.as_ref().unwrap().name, "Faithful");
        assert_eq!(faithful.update.as_ref().unwrap().file_id, "new");
        assert!(found.files[1..].iter().all(|file| file.project.is_none()));

        let rule = |locked, prereleases| LooseRules {
            locked,
            prereleases,
        };
        let set = |rules| set_rules(dir.path(), &ModSource::Modrinth, "P", rules).unwrap();
        set(rule(false, PrereleaseChoice::Always));
        let found = look().await;
        assert_eq!(found.files[0].update.as_ref().unwrap().file_id, "beta");
        set(rule(true, PrereleaseChoice::Always));
        let found = look().await;
        assert!(found.files[0].rules.locked);
        assert_eq!(found.files[0].update, None);
    }

    #[tokio::test]
    async fn an_older_file_is_no_update() {
        let server = ProviderServer::start().await;
        let url = "https://cdn.modrinth.com/data/x/Older.zip";
        let versions = json!([version("older", 1, "release", url, b"older")]);
        modrinth_with(&server, "P", b"old", versions);
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.zip"), "old").unwrap();
        let settings = MemorySettings::with(json!({ "curseforge": false }));
        let wanted = WantedFiles {
            mod_type: ModType::ResourcePack,
            minecraft: Some("1.21.1"),
        };
        let names = vec!["a.zip".to_string()];
        let found = look_up(dir.path(), names, wanted, &settings).await.unwrap();
        assert!(found.files[0].project.is_some());
        assert_eq!(found.files[0].update, None);
    }
}
