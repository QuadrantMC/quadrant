//! A project's files.

use chrono::{DateTime, Utc};
use serde::Deserialize;

use super::{
    super::{
        DependencyKind, FileDependency, FilePage, FileQuery, ProjectFile, Release, ReleaseType,
        changelog::Markup,
        check_provider_id,
        files::{FILES_PER_PAGE, known_loaders},
    },
    API, Answer,
};
use crate::{
    Result,
    http::List,
    models::{ModLoader, UniversalModFile},
};

#[derive(Clone, Deserialize, Debug)]
#[serde(rename_all = "camelCase")]
pub(in super::super) struct ModFile {
    pub id: u64,
    pub mod_id: u64,
    pub is_available: bool,
    file_name: String,
    display_name: Option<String>,
    hashes: Vec<Hash>,
    pub file_date: DateTime<Utc>,
    file_length: u64,
    download_url: Option<String>,
}

#[derive(Clone, Deserialize, Debug)]
struct Hash {
    value: String,
    algo: u8,
}

impl ModFile {
    /// CurseForge returns a null `downloadUrl` when the author opted out of
    /// third-party distribution.
    pub fn url(&self) -> Option<&str> {
        self.download_url
            .as_deref()
            .filter(|url| !url.trim().is_empty())
    }

    /// The nearest thing to a version, which CurseForge doesn't know: the name of
    /// the file, without what only says that it is one.
    pub fn version(&self) -> &str {
        let name = self.name();
        let is_zip = |end: &str| end.eq_ignore_ascii_case(".zip");
        match name
            .len()
            .checked_sub(4)
            .and_then(|at| name.split_at_checked(at))
        {
            Some((version, end)) if is_zip(end) && !version.is_empty() => version,
            _ => name,
        }
    }

    fn name(&self) -> &str {
        self.display_name.as_deref().unwrap_or(&self.file_name)
    }

    pub fn sha1(&self) -> Option<&str> {
        let sha1 = self.hashes.iter().find(|hash| hash.algo == 1)?;
        Some(&sha1.value)
    }
}

impl From<ModFile> for UniversalModFile {
    fn from(file: ModFile) -> Self {
        Self {
            id: Some(file.id.to_string()),
            download_url: file.url().unwrap_or_default().to_string(),
            sha1: file.sha1().unwrap_or_default().to_string(),
            sha512: None,
            size: file.file_length,
            file_name: file.file_name,
        }
    }
}

/// A file as a list of them or its own route has it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListedFile {
    #[serde(flatten)]
    file: ModFile,
    release_type: Option<u8>,
    download_count: Option<i64>,
    /// Minecraft versions, loaders, sides and Java versions, all in one list.
    game_versions: Option<List<String>>,
    dependencies: Option<List<Dependency>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dependency {
    mod_id: u64,
    relation_type: u8,
}

impl Dependency {
    /// The other kinds come inside the file, or are tools for its author.
    fn into_named(self) -> Option<FileDependency> {
        let kind = match self.relation_type {
            2 => DependencyKind::Optional,
            3 => DependencyKind::Required,
            5 => DependencyKind::Incompatible,
            _ => return None,
        };
        Some(FileDependency {
            project_id: self.mod_id.to_string(),
            file_id: None,
            kind,
        })
    }
}

impl From<ListedFile> for Release {
    fn from(listed: ListedFile) -> Self {
        let tags = listed.game_versions.map(|tags| tags.0).unwrap_or_default();
        let file = listed.file;
        Self {
            listed: ProjectFile {
                id: file.id.to_string(),
                name: file.name().to_string(),
                version: file.version().to_string(),
                file_name: file.file_name.clone(),
                loaders: known_loaders(&tags),
                minecraft_versions: tags
                    .into_iter()
                    .filter(|tag| tag.starts_with(|first: char| first.is_ascii_digit()))
                    .collect(),
                release_type: match listed.release_type {
                    Some(2) => ReleaseType::Beta,
                    Some(3) => ReleaseType::Alpha,
                    _ => ReleaseType::Release,
                },
                published: file.file_date,
                download_count: listed.download_count.unwrap_or_default(),
                size: file.file_length,
                distributable: file.url().is_some(),
            },
            file: file.into(),
            dependencies: listed
                .dependencies
                .into_iter()
                .flatten()
                .filter_map(Dependency::into_named)
                .collect(),
        }
    }
}

pub(in super::super) async fn releases(id: &str, query: FileQuery) -> Result<FilePage<Release>> {
    let mut params = vec![
        ("index", query.offset.to_string()),
        ("pageSize", FILES_PER_PAGE.to_string()),
    ];
    if let Some(version) = query.minecraft {
        params.push(("gameVersion", version));
    }
    if let Some(loader) = query.loader.filter(|it| *it != ModLoader::Unknown) {
        let Some(loader) = loader.curseforge_id() else {
            return Ok(FilePage::new(Vec::new(), query.offset, 0));
        };
        params.push(("modLoaderType", loader.to_string()));
    }
    let path = format!("/v1/mods/{}/files", check_provider_id(id, true)?);
    let found: Answer<List<ListedFile>> = API.get(&path, &params).await?;
    let listed = found.data.0.len();
    let mut files: Vec<Release> = found
        .data
        .into_iter()
        .filter(|listed| listed.file.is_available)
        .map(Release::from)
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.listed.published));
    Ok(FilePage::new(files, query.offset, listed))
}

pub(in super::super) async fn release(id: &str, file_id: &str) -> Result<Release> {
    let (id, file_id) = (
        check_provider_id(id, true)?,
        check_provider_id(file_id, true)?,
    );
    let file: Answer<ListedFile> = API
        .get(&format!("/v1/mods/{id}/files/{file_id}"), &[])
        .await?;
    Ok(file.data.into())
}

/// What the author wrote about the file.
pub(in super::super) async fn changelog(id: &str, file_id: &str) -> Result<Markup> {
    let (id, file_id) = (
        check_provider_id(id, true)?,
        check_provider_id(file_id, true)?,
    );
    let path = format!("/v1/mods/{id}/files/{file_id}/changelog");
    let text: Answer<Option<String>> = API.get(&path, &[]).await?;
    Ok(Markup::Html(text.data.unwrap_or_default()))
}

/// The file in `…/files/5101/66/name.jar`, which is 5101066.
pub(in super::super) fn file_id_in(url: &url::Url) -> Option<String> {
    let mut parts = url.path_segments()?.skip_while(|part| *part != "files");
    parts.next()?;
    let (thousands, rest) = (parts.next()?, parts.next()?);
    parts.next()?;
    let (thousands, rest): (u64, u64) = (thousands.parse().ok()?, rest.parse().ok()?);
    (rest < 1000)
        .then(|| thousands.checked_mul(1000)?.checked_add(rest))?
        .map(|id| id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_known_by_its_name_without_an_ending() {
        let version = |display_name: Option<&str>| {
            let file: ModFile = serde_json::from_value(serde_json::json!({
                "id": 1, "modId": 2, "isAvailable": true, "fileName": "a.zip",
                "displayName": display_name, "hashes": [], "fileLength": 3,
                "fileDate": "2026-01-02T00:00:00Z", "downloadUrl": null
            }))
            .unwrap();
            file.version().to_string()
        };
        assert_eq!(version(None), "a");
        assert_eq!(version(Some("Fresh v1.ZIP")), "Fresh v1");
        assert_eq!(version(Some("Свіжий")), "Свіжий");
        assert_eq!(version(Some(".zip")), ".zip");
    }

    #[test]
    fn the_address_of_a_file_names_it() {
        let id = |url: &str| file_id_in(&url.parse().unwrap());
        assert_eq!(
            id("https://edge.forgecdn.net/files/5101/66/jei.jar").as_deref(),
            Some("5101066")
        );
        assert_eq!(id("https://edge.forgecdn.net/files/5101/jei.jar"), None);
        assert_eq!(id("https://edge.forgecdn.net/files/a/66/jei.jar"), None);
    }
}
