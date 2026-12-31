//! Resource packs, shaders and data packs: files that no manifest lists.
//!
//! Where one comes from is found out by its hashes when somebody asks, with
//! [`look_up`], which also finds a newer file. Putting the newer file in the place of the old one is up to
//! [`content`](crate::content) and the launcher's worlds, because other files
//! name them.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use futures::{StreamExt as _, stream};
use serde::Serialize;

use crate::{
    Result,
    download::{get_file, safe_download_file_name},
    error::ErrorCode,
    events::{HostEvent, ModProgress, ModStage, Progress},
    fs::{hash_file, is_single_path_component, lock_file},
    install::count_installed,
    models::{ModLoader, ModSource, ModType},
    on_off::{DiskFile, find_file},
    ports::{EventSink, SettingsStore},
    providers::{
        FileTarget, IdentifiedMod, ProjectFile, Provider, Release, ReleaseType, UnknownJar,
        identify_jars, release::pick_newer,
    },
    rules::{Rules, RulesFile},
    settings,
    twins::enabled_providers,
};

const RULES_LOCK: &str = ".quadrantPack.json.lock";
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
    /// What its author numbers it, or its name when there is no number.
    pub version: String,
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
    /// What the installed file is among those of the project.
    pub file_id: Option<String>,
    pub version: Option<String>,
    pub rules: Rules,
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

/// Finds out which projects the files of `folder` belong to, by what is in them,
/// and whether those have newer ones. A folder that was unzipped is nobody's.
pub async fn look_up(
    folder: &Path,
    file_names: Vec<String>,
    wanted: WantedFiles<'_>,
    settings: &impl SettingsStore,
) -> Result<LooseFiles> {
    let providers = enabled_providers(&settings.entries()?);
    let prereleases = settings.get(&settings::MOD_PRERELEASES)?;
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
    let all_rules = RulesFile::read(folder);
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
                    file_id: None,
                    version: None,
                    rules: Rules::default(),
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
                file_id: entry
                    .source
                    .site()
                    .and_then(|provider| provider.file_id_in(&entry.download_url)),
                version: found.version.clone(),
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

/// Decides about the project with this id, whichever of its files `folder` has.
pub(crate) fn set_rules(folder: &Path, source: &ModSource, id: &str, rules: Rules) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    let _lock = lock_file(&folder.join(RULES_LOCK))?;
    let mut file = RulesFile::read(folder);
    file.set(source, id, rules);
    file.write(folder)
}

impl From<ProjectFile> for LooseUpdate {
    fn from(file: ProjectFile) -> Self {
        Self {
            file_id: file.id,
            name: file.name,
            version: file.version,
            file_name: file.file_name,
            release_type: file.release_type,
            published: file.published,
            size: file.size,
            distributable: file.distributable,
        }
    }
}

impl LooseFile {
    /// The same file with this one of its project's as what replaces it, which
    /// can also be an older one.
    pub fn changed_to(&self, chosen: ProjectFile) -> Self {
        Self {
            update: Some(chosen.into()),
            ..self.clone()
        }
    }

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
    rules: Rules,
    prereleases: bool,
) -> Result<Option<LooseUpdate>> {
    let entry = &found.installed_mod;
    let Some((provider, installed)) = entry.source.site().zip(found.published) else {
        return Ok(None);
    };
    if rules.locked {
        return Ok(None);
    }
    let target = FileTarget {
        minecraft: wanted.minecraft.map(String::from),
        loader: ModLoader::Unknown,
        mod_type: wanted.mod_type,
        prereleases: rules.prereleases.allows(prereleases),
    };
    let releases = provider.releases_for(&entry.id, &target).await?;
    let newer = pick_newer(releases, &target, installed);
    Ok(newer.map(|Release { listed, .. }| listed.into()))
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

fn read_unknown(folder: &Path, file_name: String) -> Option<UnknownJar> {
    if !is_single_path_component(&file_name) {
        return None;
    }
    let DiskFile { path, is_on } = find_file(folder, &file_name)?;
    if !path.is_file() {
        return None;
    }
    let file = UnknownJar::read(&path, file_name)
        .inspect_err(|error| log::warn!("Can't read {}: {error}", path.display()))
        .ok()?;
    Some(UnknownJar { is_on, ..file })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{
        fs::Hashes,
        models::PrereleaseChoice,
        test_support::{MemorySettings, ProviderServer},
    };
    use httpmock::Method::{GET, POST};
    use serde_json::json;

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
            "name": "Faithful 1", "version_number": "1",
            "files": [{
                "hashes": { "sha1": sha1, "sha512": Hashes::of(old).sha512 },
                "url": "https://cdn.modrinth.com/data/x/versions/old/Old.zip",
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
        assert_eq!(faithful.version.as_deref(), Some("1"));
        assert_eq!(faithful.file_id.as_deref(), Some("old"));
        let update = faithful.update.as_ref().unwrap();
        // Without a number it goes by its name.
        assert_eq!((&update.file_id[..], &update.version[..]), ("new", "new"));
        assert!(found.files[1..].iter().all(|file| file.project.is_none()));

        let rule = |locked, prereleases| Rules {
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
