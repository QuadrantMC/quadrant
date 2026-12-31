//! What changed in a file, or in all files from the one installed to the one
//! offered, as its author tells it.
//!
//! It is asked for when someone wants to read it, and kept nowhere but in the
//! memory that every answer of a provider is kept in.

use chrono::{DateTime, Utc};
use futures::{StreamExt as _, TryStreamExt as _, stream};
use serde::Serialize;

use super::{FileTarget, Provider, Release, curseforge, modrinth, release};
use crate::{Result, error::ErrorCode, models::InstalledMod};

mod text;

pub use text::Block;

/// What one file changes.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Changelog {
    /// The id of the file.
    pub id: String,
    pub name: String,
    pub published: DateTime<Utc>,
    /// None when its author didn't say.
    pub text: Vec<Block>,
}

/// How a provider writes texts.
pub(super) enum Markup {
    Markdown(String),
    Html(String),
}

const MAX_VERSIONS: usize = 20;
const LOOKUPS_AT_ONCE: usize = 4;

/// The changelog of the project's file with this id.
pub async fn changelog(provider: Provider, id: &str, file_id: &str) -> Result<Changelog> {
    let release = provider.release(id, file_id).await?;
    let mut read = changelogs(provider, id, vec![release]).await?;
    Ok(read.pop().ok_or(ErrorCode::NotFound)?)
}

/// The changelogs of every file for `target` that is newer than the installed
/// one and not newer than the one with the id `offered`, the newest first. Of
/// very many, only the newest.
pub async fn changelogs_since(
    installed: &InstalledMod,
    offered: &str,
    target: &FileTarget,
) -> Result<Vec<Changelog>> {
    let provider = installed.source.provider()?;
    let between = release::releases_between(installed, offered, target, MAX_VERSIONS).await?;
    changelogs(provider, &installed.id, between).await
}

async fn changelogs(
    provider: Provider,
    id: &str,
    releases: Vec<Release>,
) -> Result<Vec<Changelog>> {
    stream::iter(releases)
        .map(|release| async move {
            let listed = release.listed;
            let markup = match provider {
                Provider::CurseForge => curseforge::changelog(id, &listed.id).await?,
                Provider::Modrinth => modrinth::changelog(&listed.id).await?,
            };
            Ok(Changelog {
                id: listed.id,
                name: listed.name,
                published: listed.published,
                text: text::blocks(&markup),
            })
        })
        .buffered(LOOKUPS_AT_ONCE)
        .try_collect()
        .await
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{
        models::{ModLoader, ModSource, ModType},
        test_support::ProviderServer,
    };

    #[tokio::test]
    async fn everything_between_the_installed_file_and_the_offered_one_is_told() {
        let server = ProviderServer::start().await;
        let version = |id: &str, day: u32, kind: &str| {
            json!({
                "id": id, "project_id": "AANobbMI", "name": format!("Sodium {id}"),
                "date_published": format!("2026-01-0{day}T00:00:00Z"), "version_type": kind,
                "changelog": format!("- Changed {id}"),
                "files": [{
                    "hashes": { "sha1": id, "sha512": id }, "filename": "a.jar",
                    "url": format!("https://cdn.modrinth.com/data/AANobbMI/versions/{id}/a.jar"),
                    "primary": true, "size": 1
                }]
            })
        };
        let versions = [
            version("later", 6, "release"),
            version("offered", 5, "release"),
            version("beta", 4, "beta"),
            version("between", 3, "release"),
            version("installed", 2, "release"),
            version("old", 1, "release"),
        ];
        for version in &versions {
            server.mock(|when, then| {
                when.path(format!("/v2/version/{}", version["id"].as_str().unwrap()));
                then.status(200).json_body(version.clone());
            });
        }
        server.mock(|when, then| {
            when.path("/v2/project/AANobbMI/version");
            then.status(200).json_body(json!(versions));
        });
        let installed = InstalledMod::minimal(
            "AANobbMI".into(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/data/AANobbMI/versions/installed/a.jar".into(),
        );
        let target = FileTarget {
            minecraft: Some("1.20.1".into()),
            loader: ModLoader::Fabric,
            mod_type: ModType::Mod,
            prereleases: false,
        };

        let read = changelogs_since(&installed, "offered", &target)
            .await
            .unwrap();
        let ids: Vec<_> = read.iter().map(|it| it.id.as_str()).collect();
        assert_eq!(ids, ["offered", "between"]);
        assert_eq!(read[1].name, "Sodium between");
        assert_eq!(
            read[1].text,
            [Block::Item {
                depth: 0,
                text: "Changed between".into()
            }]
        );

        let one = changelog(Provider::Modrinth, "AANobbMI", "old")
            .await
            .unwrap();
        assert_eq!(one.name, "Sodium old");
    }

    #[cfg(feature = "curseforge")]
    #[tokio::test]
    async fn curseforge_tells_it_in_html() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v1/mods/7/files/9");
            then.status(200).json_body(json!({ "data": {
                "id": 9, "modId": 7, "isAvailable": true, "fileName": "a.jar", "hashes": [],
                "fileDate": "2026-01-01T00:00:00Z", "fileLength": 1, "downloadUrl": null
            }}));
        });
        server.mock(|when, then| {
            when.path("/v1/mods/7/files/9/changelog");
            then.status(200)
                .json_body(json!({ "data": "<p>Fixed &amp; faster</p>" }));
        });
        let read = changelog(Provider::CurseForge, "7", "9").await.unwrap();
        assert_eq!(read.text, [Block::Paragraph("Fixed & faster".into())]);
    }
}
