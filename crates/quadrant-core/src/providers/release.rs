//! Which of a project's files is the one to install or to update to. Whatever
//! asks for "the newest" gets it from [`pick`].

use std::cmp::Reverse;

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::{FileQuery, ProjectFile, Provider, ReleaseType, modrinth};
use crate::{
    Result,
    error::{ErrorCode, is_not_found},
    models::{InstalledMod, ModLoader, ModType, UniversalModFile},
};

/// A file to install, with what its provider says about it.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    #[serde(flatten)]
    pub listed: ProjectFile,
    #[serde(skip)]
    pub file: UniversalModFile,
    pub dependencies: Vec<FileDependency>,
}

/// What a file says about another project of the same provider.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FileDependency {
    pub project_id: String,
    /// The one file of it that is meant, when only one is.
    pub file_id: Option<String>,
    pub kind: DependencyKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DependencyKind {
    Required,
    Optional,
    /// The two don't work together.
    Incompatible,
}

/// What a file has to be for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileTarget {
    /// `None` for any version.
    pub minecraft: Option<String>,
    pub loader: ModLoader,
    /// A resource pack, a shader or a data pack is for every loader.
    pub mod_type: ModType,
    /// Whether betas and alphas count like releases.
    pub prereleases: bool,
}

impl Release {
    pub fn is_prerelease(&self) -> bool {
        self.listed.release_type != ReleaseType::Release
    }

    /// Whether it is the file that `entry`, one of this provider, has.
    pub(crate) fn is_file_of(&self, provider: Provider, entry: &InstalledMod) -> bool {
        self.file.download_url == entry.download_url
            || provider.file_id_in(&entry.download_url).as_ref() == Some(&self.listed.id)
    }

    /// The providers were asked for the version and the loader already. A mod
    /// for another one crashes the game, so what they answer is checked too.
    pub(crate) fn fits(&self, target: &FileTarget) -> bool {
        let (versions, loaders) = (&self.listed.minecraft_versions, &self.listed.loaders);
        let minecraft = target.minecraft.as_ref();
        target.mod_type != ModType::Mod
            || (versions.is_empty() || minecraft.is_none_or(|it| versions.contains(it)))
                && (loaders.is_empty()
                    || target.loader == ModLoader::Unknown
                    || loaders.contains(&target.loader))
    }
}

/// The newest file for `target`: a release, or a prerelease where those count
/// or where there is no release at all. One whose author bars other apps from
/// downloading it only counts when all do, so that the caller can say why.
pub fn pick(releases: Vec<Release>, target: &FileTarget) -> Option<Release> {
    newest_of(candidates(releases, target))
}

/// Those of `releases` that [`pick`] chooses from.
pub(crate) fn candidates(mut releases: Vec<Release>, target: &FileTarget) -> Vec<Release> {
    releases.retain(|release| release.fits(target));
    let types = releases.iter().map(|release| release.listed.release_type);
    if !target.prereleases && has_release(types) {
        releases.retain(|release| !release.is_prerelease());
    }
    releases
}

fn has_release(mut types: impl Iterator<Item = ReleaseType>) -> bool {
    types.any(|it| it == ReleaseType::Release)
}

/// The file of `files`, which come newest first, that [`pick`] would take for
/// somebody who doesn't want prereleases.
pub fn newest_release<'a>(
    mut files: impl Iterator<Item = &'a ProjectFile> + Clone,
) -> Option<&'a ProjectFile> {
    let has_release = has_release(files.clone().map(|file| file.release_type));
    files.find(|file| !has_release || file.release_type == ReleaseType::Release)
}

fn newest_of(mut candidates: Vec<Release>) -> Option<Release> {
    candidates.sort_by_key(|release| (release.file.is_barred(), Reverse(release.listed.published)));
    candidates.into_iter().next()
}

/// How many pages of files are read for a release among prereleases.
const MAX_PAGES: usize = 4;

impl Provider {
    /// The project's file for `target`, by [`pick`]. Its author may bar other
    /// apps from downloading it. [`ErrorCode::NoVersion`] without one.
    pub async fn newest(self, id: &str, target: &FileTarget) -> Result<Release> {
        let releases = self.releases_for(id, target).await?;
        Ok(pick(releases, target).ok_or(ErrorCode::NoVersion)?)
    }

    /// The newest files that may be for `target`, up to the first release.
    pub(crate) async fn releases_for(self, id: &str, target: &FileTarget) -> Result<Vec<Release>> {
        let is_mod = target.mod_type == ModType::Mod;
        let mut query = FileQuery {
            minecraft: target.minecraft.clone(),
            loader: is_mod.then_some(target.loader),
            offset: 0,
        };
        let mut found = Vec::new();
        for _ in 0..MAX_PAGES {
            // Modrinth has data packs among the versions of a mod, told apart by
            // their loader.
            let page = match self {
                Self::Modrinth if target.mod_type == ModType::DataPack => {
                    modrinth::data_packs(id, query.clone()).await?
                }
                _ => self.releases(id, query.clone()).await?,
            };
            found.extend(page.files);
            let is_enough = |release: &Release| {
                release.fits(target) && (target.prereleases || !release.is_prerelease())
            };
            match page.next {
                Some(next) if !found.iter().any(is_enough) => query.offset = next,
                _ => break,
            }
        }
        Ok(found)
    }
}

/// The files for `target` that are newer than `installed` and not newer than
/// the one with the id `offered`, the newest first and at most `limit`.
pub(super) async fn releases_between(
    installed: &InstalledMod,
    offered: &str,
    target: &FileTarget,
    limit: usize,
) -> Result<Vec<Release>> {
    let provider = installed.source.provider()?;
    let releases = provider.releases_for(&installed.id, target).await?;
    let since = match known_date(provider, installed, &releases) {
        Some(date) => Some(date),
        None => published_of(provider, installed).await?,
    };
    let offered = match releases.iter().find(|release| release.listed.id == offered) {
        Some(release) => release.clone(),
        None => provider.release(&installed.id, offered).await?,
    };
    let until = offered.listed.published;
    // Prereleases are left out unless the offered file is one.
    let mut between = releases;
    between.retain(|release| {
        let published = release.listed.published;
        release.fits(target)
            && published < until
            && since.is_some_and(|since| published > since)
            && (offered.is_prerelease() || !release.is_prerelease())
    });
    between.push(offered);
    between.sort_by_key(|release| Reverse(release.listed.published));
    between.truncate(limit);
    Ok(between)
}

/// The file `installed`, an entry of a modpack, can be updated to: one for
/// `target` that is newer than the installed one. When its provider doesn't
/// know the installed file, nothing says what is newer, so there is none. Its
/// author may bar other apps from downloading it.
pub async fn newer_release(
    installed: &InstalledMod,
    target: &FileTarget,
) -> Result<Option<Release>> {
    let provider = installed.source.provider()?;
    let releases = provider.releases_for(&installed.id, target).await?;
    if releases.is_empty() {
        return Err(ErrorCode::NoVersion.into());
    }
    let published = match known_date(provider, installed, &releases) {
        Some(date) => Some(date),
        None => published_of(provider, installed).await?,
    };
    let Some(published) = published else {
        log::info!(
            "{provider:?} doesn't know the installed file of {}",
            installed.id
        );
        return Ok(None);
    };
    Ok(pick_newer(releases, target, published))
}

/// What [`pick`] takes of the files that were published after `installed`, unless
/// those are only prereleases and an older file is a release.
pub(crate) fn pick_newer(
    releases: Vec<Release>,
    target: &FileTarget,
    installed: DateTime<Utc>,
) -> Option<Release> {
    let mut candidates = candidates(releases, target);
    candidates.retain(|release| release.listed.published > installed);
    newest_of(candidates)
}

/// When the file of `installed` was published, if it is one of `releases`.
fn known_date(
    provider: Provider,
    installed: &InstalledMod,
    releases: &[Release],
) -> Option<DateTime<Utc>> {
    let own_id = provider.file_id_in(&installed.download_url);
    let known = releases.iter().find(|release| {
        release.file.download_url == installed.download_url
            || own_id.as_ref() == Some(&release.listed.id)
    });
    known.map(|release| release.listed.published)
}

/// When the file of `installed` was published, by its id or else its hash.
async fn published_of(
    provider: Provider,
    installed: &InstalledMod,
) -> Result<Option<DateTime<Utc>>> {
    if let Some(file_id) = provider.file_id_in(&installed.download_url) {
        match provider.release(&installed.id, &file_id).await {
            Ok(release) => return Ok(Some(release.listed.published)),
            Err(error) if is_not_found(&error) => {}
            Err(error) => return Err(error),
        }
    }
    match &installed.sha512 {
        Some(sha512) => provider.published_with_hash(&installed.id, sha512).await,
        None => Ok(None),
    }
}

/// What an update check found.
#[derive(Debug, Clone)]
pub enum UpdateCheck {
    UpToDate,
    Available(UniversalModFile),
    /// The newest file is one the author bars other apps from downloading.
    Barred,
}

/// [`newer_release`] for a mod that follows no rule of its own.
pub async fn check_update(
    installed: &InstalledMod,
    minecraft_version: String,
    mod_loader: ModLoader,
) -> Result<UpdateCheck> {
    let target = FileTarget {
        minecraft: Some(minecraft_version),
        loader: mod_loader,
        mod_type: installed.content_type(),
        prereleases: false,
    };
    Ok(match newer_release(installed, &target).await? {
        None => UpdateCheck::UpToDate,
        Some(release) if release.file.is_barred() => UpdateCheck::Barred,
        Some(release) => UpdateCheck::Available(release.file),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::{models::ModSource, test_support::ProviderServer};

    fn release(id: &str, day: u32, release_type: ReleaseType) -> Release {
        Release {
            listed: ProjectFile {
                id: id.into(),
                name: id.into(),
                version: id.into(),
                file_name: format!("{id}.jar"),
                minecraft_versions: vec!["1.20.1".into()],
                loaders: vec![ModLoader::Fabric],
                release_type,
                published: format!("2026-01-{day:02}T00:00:00Z").parse().unwrap(),
                download_count: 0,
                size: 1,
                distributable: true,
            },
            file: UniversalModFile {
                id: None,
                file_name: format!("{id}.jar"),
                download_url: format!("https://example.invalid/{id}.jar"),
                sha1: String::new(),
                sha512: None,
                size: 1,
            },
            dependencies: Vec::new(),
        }
    }

    fn target(prereleases: bool) -> FileTarget {
        FileTarget {
            minecraft: Some("1.20.1".into()),
            loader: ModLoader::Fabric,
            mod_type: ModType::Mod,
            prereleases,
        }
    }

    fn picked(releases: &[Release], target: &FileTarget) -> Option<String> {
        pick(releases.to_vec(), target).map(|release| release.listed.id)
    }

    #[test]
    fn a_prerelease_counts_when_it_is_wanted_or_all_there_is() {
        use ReleaseType::{Alpha, Beta, Release};
        let files = [
            release("old", 1, Release),
            release("new", 2, Release),
            release("beta", 3, Beta),
            release("alpha", 4, Alpha),
        ];
        assert_eq!(picked(&files, &target(false)).as_deref(), Some("new"));
        assert_eq!(picked(&files, &target(true)).as_deref(), Some("alpha"));
        let only = &files[2..];
        assert_eq!(picked(only, &target(false)).as_deref(), Some("alpha"));
        assert!(pick(only.to_vec(), &target(false)).unwrap().is_prerelease());
        assert_eq!(picked(&[], &target(false)), None);

        let listed = |releases: &[super::Release]| {
            let listed: Vec<_> = releases.iter().rev().map(|it| it.listed.clone()).collect();
            newest_release(listed.iter()).map(|file| file.id.clone())
        };
        assert_eq!(listed(&files).as_deref(), Some("new"));
        assert_eq!(listed(only).as_deref(), Some("alpha"));
    }

    #[test]
    fn a_mod_for_another_version_or_loader_is_never_picked() {
        let mut other = release("other", 5, ReleaseType::Release);
        other.listed.minecraft_versions = vec!["1.21".into()];
        let mut forge = release("forge", 6, ReleaseType::Release);
        forge.listed.loaders = vec![ModLoader::Forge];
        let mut unsaid = release("unsaid", 1, ReleaseType::Release);
        unsaid.listed.minecraft_versions.clear();
        unsaid.listed.loaders.clear();
        let files = [other, forge, unsaid];
        assert_eq!(picked(&files, &target(false)).as_deref(), Some("unsaid"));
        assert_eq!(picked(&files[..2], &target(false)), None);

        let pack = FileTarget {
            mod_type: ModType::ResourcePack,
            ..target(false)
        };
        assert_eq!(picked(&files, &pack).as_deref(), Some("forge"));
        let any_loader = FileTarget {
            loader: ModLoader::Unknown,
            ..target(false)
        };
        assert_eq!(picked(&files, &any_loader).as_deref(), Some("forge"));
    }

    #[test]
    fn a_barred_file_is_picked_only_when_nothing_else_can_be() {
        let barred = |id, day| {
            let mut release = release(id, day, ReleaseType::Release);
            release.file.download_url.clear();
            release
        };
        let files = [
            barred("barred", 3),
            release("open", 1, ReleaseType::Release),
        ];
        assert_eq!(picked(&files, &target(false)).as_deref(), Some("open"));
        let files = [barred("one", 1), barred("two", 2)];
        assert_eq!(picked(&files, &target(false)).as_deref(), Some("two"));
    }

    fn version(id: &str, day: u32, kind: &str) -> Value {
        json!({
            "id": id, "project_id": "AANobbMI", "version_type": kind,
            "date_published": format!("2026-01-{day:02}T00:00:00Z"),
            "game_versions": ["1.20.1"], "loaders": ["fabric"],
            "files": [{
                "hashes": { "sha1": id, "sha512": id },
                "url": format!("https://cdn.modrinth.com/data/AANobbMI/versions/{id}/{id}.jar"),
                "filename": format!("{id}.jar"), "primary": true, "size": 1
            }]
        })
    }

    fn installed(id: &str) -> InstalledMod {
        InstalledMod::minimal(
            "AANobbMI".into(),
            ModSource::Modrinth,
            format!("https://cdn.modrinth.com/data/AANobbMI/versions/{id}/{id}.jar"),
        )
    }

    async fn update_of(installed: &InstalledMod, prereleases: bool) -> Option<String> {
        let found = newer_release(installed, &target(prereleases)).await;
        found.unwrap().map(|release| release.listed.id)
    }

    #[tokio::test]
    async fn an_update_is_newer_than_what_is_installed_and_never_older() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v2/project/AANobbMI/version")
                .query_param("game_versions", "[\"1.20.1\"]")
                .query_param("loaders", "[\"fabric\"]");
            then.status(200).json_body(json!([
                version("beta2", 4, "beta"),
                version("stable", 3, "release"),
                version("beta1", 2, "beta"),
                version("old", 1, "release"),
            ]));
        });
        assert_eq!(update_of(&installed("old"), false).await.unwrap(), "stable");
        assert_eq!(update_of(&installed("old"), true).await.unwrap(), "beta2");
        assert_eq!(
            update_of(&installed("beta1"), false).await.unwrap(),
            "stable"
        );
        assert_eq!(update_of(&installed("stable"), false).await, None);
        // Someone who took the beta isn't sent back to the release.
        assert_eq!(update_of(&installed("beta2"), false).await, None);

        let link = InstalledMod {
            source: ModSource::Online,
            ..installed("old")
        };
        let error = newer_release(&link, &target(false)).await.unwrap_err();
        assert_eq!(error.to_string(), "unsupportedDownload");
    }

    #[tokio::test]
    async fn an_installed_file_for_another_version_is_looked_up() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v2/project/AANobbMI/version");
            then.status(200)
                .json_body(json!([version("listed", 5, "release")]));
        });
        for (id, day) in [("before", 4), ("after", 6)] {
            server.mock(|when, then| {
                when.path(format!("/v2/version/{id}"));
                then.status(200).json_body(version(id, day, "release"));
            });
        }
        server.mock(|when, then| {
            when.path("/v2/version_file/hash")
                .query_param("algorithm", "sha512");
            then.status(200).json_body(version("renamed", 1, "release"));
        });
        assert_eq!(
            update_of(&installed("before"), false).await.unwrap(),
            "listed"
        );
        assert_eq!(update_of(&installed("after"), false).await, None);
        let elsewhere = |sha512: Option<&str>| InstalledMod {
            sha512: sha512.map(Into::into),
            download_url: "https://cdn.modrinth.com/renamed.jar".into(),
            ..installed("renamed")
        };
        assert_eq!(
            update_of(&elsewhere(Some("hash")), false).await.unwrap(),
            "listed"
        );
        assert_eq!(update_of(&elsewhere(Some("unknown")), false).await, None);
        assert_eq!(update_of(&elsewhere(None), false).await, None);
    }

    #[tokio::test]
    async fn a_release_is_looked_for_behind_a_page_of_prereleases() {
        let server = ProviderServer::start().await;
        let betas: Vec<_> = (0..50)
            .map(|number| version(&format!("beta{number}"), 20, "beta"))
            .collect();
        for (offset, versions) in [("0", betas), ("50", vec![version("stable", 1, "release")])] {
            server.mock(|when, then| {
                when.path("/v2/project/AANobbMI/version")
                    .query_param("offset", offset);
                then.status(200).json_body(json!(versions));
            });
        }
        let newest = Provider::Modrinth.newest("AANobbMI", &target(false)).await;
        assert_eq!(newest.unwrap().listed.id, "stable");
    }
}
