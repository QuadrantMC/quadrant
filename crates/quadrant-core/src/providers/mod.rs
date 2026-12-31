//! What the mod providers know: projects, their files, and whose a jar is.

use std::path::Path;

use anyhow::anyhow;
use serde::{Deserialize, Serialize};

use crate::{
    Result,
    error::ErrorCode,
    fs::Hashes,
    http,
    jar::is_jar,
    models::{InstalledMod, ModLoader, ModSource, ModType, UniversalModFile},
};

mod curseforge;
pub(crate) mod curseforge_fingerprint;
mod files;
mod modrinth;
mod pack_files;
mod provider;

pub use files::{FilePage, FileQuery, ProjectFile, ReleaseType, newest_release};
pub use pack_files::FileRef;
pub(crate) use pack_files::{
    NamedFile, Published, curseforge_files, modrinth_projects, on_curseforge, on_modrinth,
};
pub use provider::Provider;

/// What is known of a mod, a resource pack or a shader pack: its provider's
/// record, or what the manifest says of an installed one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    /// Display name.
    pub name: String,
    /// Provider-specific identifier.
    pub id: String,
    /// Aggregate download count from the upstream provider.
    pub download_count: i64,
    /// Selected or primary version label.
    pub version: String,
    /// Provider "last updated" timestamp (RFC 3339), empty when unknown.
    pub date_modified: String,
    /// Broad content type.
    pub mod_type: ModType,
    /// Upstream source provider.
    pub source: ModSource,
    /// Provider slug used to build URLs.
    pub slug: String,
    /// Preview images exposed by the provider.
    pub thumbnail_urls: Vec<String>,
    /// The project's page, empty when it has none.
    pub url: String,
    /// Human-readable description.
    pub description: String,
    /// User names of its authors, empty where the provider left them out.
    pub authors: Vec<String>,
    /// License label, if known.
    pub license: String,
    /// Primary icon URL.
    pub mod_icon_url: String,
    /// False when the author bars other apps from downloading its files.
    #[serde(rename = "downloadable")]
    pub distributable: bool,
}

impl Project {
    /// The entry of a modpack's `mods` that installs this mod, from whichever
    /// provider. Resource and shader packs aren't in modpacks.
    pub fn installed_in<'a>(&self, mods: &'a [InstalledMod]) -> Option<&'a InstalledMod> {
        mods.iter()
            .filter(|_| self.mod_type == ModType::Mod)
            .find(|entry| entry.is_mod(&self.id, &self.source, &self.slug))
    }

    /// Whether `other` is this project on the other provider. They share no id,
    /// so it goes by the slug, as [`InstalledMod::is_same_mod`] does, or else by
    /// the name. Unrelated projects share names, so then an author or the
    /// description has to be the same too.
    pub fn is_twin_of(&self, other: &Self) -> bool {
        let same = |key: fn(&str) -> Option<String>, one: &str, two: &str| {
            key(one).is_some_and(|one| key(two) == Some(one))
        };
        let same_maker = || {
            same(slug_key, &self.description, &other.description)
                || self
                    .authors
                    .iter()
                    .any(|one| other.authors.iter().any(|two| same(name_key, one, two)))
        };
        self.source != other.source
            && self.mod_type == other.mod_type
            && self.source.site().is_some()
            && other.source.site().is_some()
            && (same(slug_key, &self.slug, &other.slug)
                || same(name_key, &self.name, &other.name) && same_maker())
    }
}

/// What a name is compared by: its letters and digits. `None` without any.
pub(crate) fn name_key(name: &str) -> Option<String> {
    let letters = name.chars().filter(|it| it.is_alphanumeric());
    Some(letters.collect::<String>().to_lowercase()).filter(|name| !name.is_empty())
}

/// What a slug is compared by, or `None` for a blank one.
pub(crate) fn slug_key(slug: &str) -> Option<String> {
    Some(slug.trim().to_lowercase()).filter(|slug| !slug.is_empty())
}

impl From<&InstalledMod> for Project {
    fn from(entry: &InstalledMod) -> Self {
        let mod_type = entry.content_type();
        let site = entry.source.site().filter(|_| !entry.slug.is_empty());
        Self {
            name: entry.display_name().to_string(),
            id: entry.id.clone(),
            download_count: entry.download_count,
            version: entry.version.clone(),
            date_modified: String::new(),
            mod_type,
            source: entry.source.clone(),
            slug: entry.slug.clone(),
            thumbnail_urls: entry.thumbnail_urls.clone(),
            url: site.map_or_else(String::new, |site| site.mod_url(&entry.slug, mod_type)),
            description: entry.description.clone(),
            license: entry.license.clone(),
            mod_icon_url: entry.mod_icon_url.clone(),
            authors: Vec::new(),
            distributable: true,
        }
    }
}

/// Minecraft version entry returned by the provider.
#[derive(Clone, Serialize, Deserialize)]
pub struct MinecraftVersion {
    /// Version label, such as `1.20.1`.
    pub version: String,
    /// Version type, such as `release`.
    pub version_type: String,
}

/// What to look for.
#[derive(Clone, Debug)]
pub struct SearchQuery {
    pub text: String,
    pub mod_type: ModType,
    pub minecraft_version: Option<String>,
    pub mod_loader: Option<ModLoader>,
    /// Ids of the provider's own categories. A result is in at least one.
    pub categories: Vec<String>,
    /// Only open-source projects. CurseForge can't tell and ignores it.
    pub open_source: bool,
    pub sort: SortBy,
    /// How many results to skip.
    pub offset: u32,
}

/// The order results are asked for and shown in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Relevance,
    Downloads,
    Name,
    Updated,
}

impl SortBy {
    pub const ALL: [Self; 4] = [Self::Relevance, Self::Downloads, Self::Name, Self::Updated];

    /// What the saved filters and the command line call it.
    pub fn value(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Downloads => "downloads",
            Self::Name => "name",
            Self::Updated => "updated",
        }
    }
}

/// A selectable search facet exposed by a provider (category, resolution,
/// feature, or performance tag).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchCategory {
    /// Provider-specific identifier passed back in [`SearchQuery::categories`]
    /// (CurseForge numeric id as a string, or Modrinth tag slug).
    pub id: String,
    /// Human-readable display label.
    pub name: String,
    /// Grouping header: `categories` | `resolutions` | `features` |
    /// `performance impact`.
    pub header: String,
    /// Provider this facet belongs to.
    pub source: ModSource,
}

/// Result of identifying a local file as a known upstream mod.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct IdentifiedMod {
    /// Installed mod metadata to persist if selected.
    pub installed_mod: InstalledMod,
    /// File name of the local mod file.
    pub file_name: String,
}

/// Checks a provider project or file id before it goes into a request path.
/// Ids arrive from deep links and shared manifests, and `..` or a `/` in one
/// would send the provider's API key to some other endpoint of its host.
/// CurseForge ids are numbers; Modrinth ids and slugs use the characters of
/// Modrinth's slug pattern, none of which ends a path segment. No provider has
/// anything under another id, so one is [`ErrorCode::NotFound`].
pub(crate) fn check_provider_id(id: &str, numeric: bool) -> Result<&str> {
    let valid = !id.is_empty()
        && id.len() <= 64
        && (numeric || !matches!(id, "." | ".."))
        && id.bytes().all(|byte| {
            byte.is_ascii_digit()
                || (!numeric && (byte.is_ascii_alphabetic() || b"_-!@$()`.+,\"'".contains(&byte)))
        });
    if valid {
        Ok(id)
    } else {
        Err(anyhow!("{id:?} is not a valid mod or file id").context(ErrorCode::NotFound))
    }
}

/// Fetches release Minecraft versions from Modrinth.
pub async fn get_versions() -> Result<Vec<MinecraftVersion>> {
    let versions: http::List<MinecraftVersion> =
        modrinth::API.get("/v2/tag/game_version", &[]).await?;
    Ok(versions
        .into_iter()
        .filter(|version| version.version_type == "release" && !version.version.is_empty())
        .collect())
}

/// What an update check found.
#[derive(Debug, Clone)]
pub enum UpdateCheck {
    UpToDate,
    Available(UniversalModFile),
    /// The newest file is one the author bars other apps from downloading.
    Barred,
}

/// Whether the provider of `installed`, a modpack's entry, has another file
/// for this version and loader than the one installed.
pub async fn check_update(
    installed: &InstalledMod,
    minecraft_version: String,
    mod_loader: ModLoader,
) -> Result<UpdateCheck> {
    let newest = installed
        .source
        .provider()?
        .latest_file(
            &installed.id,
            minecraft_version,
            mod_loader,
            installed.content_type(),
        )
        .await?
        .ok_or(ErrorCode::NoVersion)?;
    Ok(if newest.is_barred() {
        UpdateCheck::Barred
    } else if newest.download_url == installed.download_url {
        UpdateCheck::UpToDate
    } else {
        UpdateCheck::Available(newest)
    })
}

/// What the providers know about a set of jars.
#[derive(Default)]
pub(crate) struct IdentifiedJars {
    pub mods: Vec<IdentifiedMod>,
    /// File names of jars CurseForge publishes but whose author doesn't let
    /// other apps download them, so no entry could install them.
    pub barred_on_curseforge: Vec<String>,
    pub curseforge_failed: bool,
    pub modrinth_error: Option<anyhow::Error>,
}

/// Looks `jars` up on each enabled provider. A provider that fails leaves the
/// other's answers standing.
pub(crate) async fn identify_jars(
    jars: &[UnknownJar],
    curseforge_enabled: bool,
    modrinth_enabled: bool,
) -> IdentifiedJars {
    let mut found = IdentifiedJars::default();
    if jars.is_empty() {
        return found;
    }
    if curseforge_enabled && Provider::CurseForge.is_available() {
        match curseforge_fingerprint::identify(jars).await {
            Ok((mods, barred)) => {
                found.mods = mods;
                found.barred_on_curseforge = barred;
            }
            Err(error) => {
                log::warn!("CurseForge could not identify the unknown mods: {error}");
                found.curseforge_failed = true;
            }
        }
    }
    if modrinth_enabled {
        match modrinth::identify(jars).await {
            Ok(mut mods) => found.mods.append(&mut mods),
            Err(error) => found.modrinth_error = Some(error),
        }
    }
    found
}

/// A file nobody has said the origin of, such as a `.jar` in a pack folder that
/// no manifest entry installs, with the hashes the providers identify files by.
#[derive(Clone)]
pub(crate) struct UnknownJar {
    pub file_name: String,
    pub size: u64,
    /// Whether the file is a jar by [`crate::jar::is_jar`].
    pub is_jar: bool,
    pub sha1: String,
    pub sha512: String,
    pub fingerprint: u32,
}

/// The largest file that is read as a whole for its fingerprint.
const MAX_IDENTIFIED: u64 = 2 * 1024 * 1024 * 1024;

impl UnknownJar {
    /// Reads and hashes the file at `path`, which `file_name` stands for in the
    /// answers.
    pub fn read(path: &Path, file_name: String) -> std::io::Result<Self> {
        if std::fs::metadata(path)?.len() > MAX_IDENTIFIED {
            return Err(std::io::ErrorKind::FileTooLarge.into());
        }
        let contents = std::fs::read(path)?;
        let Hashes { sha1, sha512 } = Hashes::of(&contents);
        Ok(Self {
            size: contents.len() as u64,
            is_jar: is_jar(path),
            sha1,
            sha512,
            fingerprint: curseforge_fingerprint::compute_hash(&contents),
            file_name,
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::ProviderServer;

    use super::*;

    #[tokio::test]
    async fn an_update_is_another_file_than_the_one_installed() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v2/project/AANobbMI/version")
                .query_param("game_versions", "[\"1.20.1\"]")
                .query_param("loaders", "[\"fabric\"]");
            then.status(200).json_body(serde_json::json!([{
                "project_id": "AANobbMI",
                "date_published": "2026-01-01T00:00:00Z",
                "files": [{
                    "hashes": { "sha1": "1", "sha512": "2" },
                    "url": "https://cdn.modrinth.com/new.jar",
                    "filename": "new.jar",
                    "primary": true,
                    "size": 1
                }]
            }]));
        });
        let check = |source, url: &str| {
            let installed = InstalledMod::minimal("AANobbMI".into(), source, url.into());
            async move { check_update(&installed, "1.20.1".into(), ModLoader::Fabric).await }
        };

        let old = check(ModSource::Modrinth, "https://cdn.modrinth.com/old.jar").await;
        let Ok(UpdateCheck::Available(file)) = old else {
            panic!("{old:?}");
        };
        assert_eq!(file.file_name, "new.jar");
        let new = check(ModSource::Modrinth, "https://cdn.modrinth.com/new.jar").await;
        assert!(matches!(new, Ok(UpdateCheck::UpToDate)), "{new:?}");
        let link = check(ModSource::Online, "https://cdn.modrinth.com/old.jar").await;
        assert_eq!(link.unwrap_err().to_string(), "unsupportedDownload");
    }

    #[test]
    fn an_installed_mod_is_found_by_its_id_or_by_its_slug_on_the_other_site() {
        let entry = |id: &str, source, slug: &str| InstalledMod {
            slug: slug.into(),
            ..InstalledMod::minimal(id.into(), source, String::new())
        };
        let mods = [entry("238222", ModSource::CurseForge, "jei")];
        let jei = Project::from(&entry("u6dRKJwZ", ModSource::Modrinth, "jei"));
        let sodium = Project::from(&entry("AANobbMI", ModSource::Modrinth, "sodium"));
        assert_eq!(jei.installed_in(&mods), Some(&mods[0]));
        assert_eq!(sodium.installed_in(&mods), None);
        let pack = Project {
            mod_type: ModType::ResourcePack,
            ..jei
        };
        assert_eq!(pack.installed_in(&mods), None);
    }

    #[test]
    fn provider_ids_cannot_steer_a_request_path() {
        for (id, numeric) in [
            ("238222", true),
            ("AANobbMI", false),
            ("fabric-api", false),
            ("my_mod", false),
            ("create.addon", false),
            ("mod+(fork)", false),
            ("...", false),
        ] {
            assert_eq!(check_provider_id(id, numeric).unwrap(), id);
        }
        for (id, numeric) in [
            ("", true),
            ("../../x", true),
            ("12/../34", true),
            ("12?x=1", true),
            ("abc", true),
            ("-1", true),
            ("1.2", true),
            (".", false),
            ("..", false),
            ("a/b", false),
            ("a\\b", false),
            ("a?b", false),
            ("a#b", false),
            ("a%2fb", false),
            ("a b", false),
            (&"a".repeat(65), false),
        ] {
            let error = check_provider_id(id, numeric).unwrap_err();
            assert!(crate::error::is_not_found(&error), "{id}");
        }
    }

    #[tokio::test]
    async fn modrinth_dependencies_refuse_an_id_that_leaves_the_project_path() {
        let server = ProviderServer::start().await;
        let any = server.mock(|_, then| {
            then.status(200).json_body(serde_json::json!({}));
        });
        let result = Provider::Modrinth.dependencies("../../v2/search?x=").await;
        assert!(result.is_err());
        any.assert_calls(0);
    }
}
