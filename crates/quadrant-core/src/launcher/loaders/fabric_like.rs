//! Fabric and the loaders that are made and published like it. Their servers
//! list the Minecraft versions and the loader's versions, and answer with a
//! ready version file for any two of them.

use serde::Deserialize;
use serde_json::Value;

use super::{ListedLoader, order};
use crate::{
    Result,
    http::List,
    launcher::{
        files, library::Library, paths::untrusted, shared::Shared, sources, version::VersionFile,
    },
    models::ModLoader,
};

#[derive(Deserialize)]
struct GameVersion {
    version: String,
}

#[derive(Deserialize)]
struct LoaderVersion {
    version: String,
    /// Set for the one version that is meant for everybody. Quilt has no such
    /// mark.
    stable: Option<bool>,
}

/// The address of a loader's server, and what it calls the loader there.
fn server(shared: &Shared, kind: ModLoader) -> Option<(&str, &'static str)> {
    let sources = &shared.sources;
    Some(match kind {
        ModLoader::Fabric => (&sources.fabric, "loader"),
        ModLoader::Quilt => (&sources.quilt, "loader"),
        ModLoader::LegacyFabric => (&sources.legacy_fabric, "loader"),
        // It runs on Quilt's loader too, which this doesn't offer.
        ModLoader::Ornithe => (&sources.ornithe, "fabric-loader"),
        ModLoader::Babric => (&sources.babric, "loader"),
        _ => return None,
    })
}

/// The versions of the loader for `minecraft`, or `None` when `kind` isn't one
/// of these loaders.
pub(super) async fn versions(
    shared: &Shared,
    kind: ModLoader,
    minecraft: &str,
    max_age: std::time::Duration,
) -> Result<Option<Vec<ListedLoader>>> {
    let Some((address, name)) = server(shared, kind) else {
        return Ok(None);
    };
    // Every version of the loader runs on every Minecraft version listed.
    let ask = |what: &str| {
        (
            format!("{address}/versions/{what}"),
            super::list_path(shared, kind, what),
        )
    };
    let (games, loaders) = (ask("game"), ask(name));
    let (games, loaders) = futures::try_join!(
        files::cached_list::<List<GameVersion>>(&games.0, &games.1, max_age),
        files::cached_list::<List<LoaderVersion>>(&loaders.0, &loaders.1, max_age),
    )?;
    if !games.0.iter().any(|game| game.version == minecraft) {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(marked(loaders.0)))
}

/// The newest first. What is newer than the marked version is still being
/// tried out.
fn marked(mut loaders: Vec<LoaderVersion>) -> Vec<ListedLoader> {
    loaders.sort_by(|a, b| order::compare(&b.version, &a.version));
    let marked = loaders
        .iter()
        .position(|loader| loader.stable == Some(true))
        .unwrap_or(0);
    let listed = loaders
        .into_iter()
        .enumerate()
        .map(|(index, loader)| ListedLoader {
            stable: index >= marked && !order::is_prerelease(&loader.version),
            recommended: false,
            published_as: loader.version.clone(),
            version: loader.version,
        });
    listed.collect()
}

/// What the loader's makers say a server of it needs.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ServerFile {
    pub libraries: Vec<Library>,
    pub main_class: String,
    /// What starts it. Only Quilt says so.
    pub launcher_main_class: Option<String>,
}

pub(super) async fn server_file(
    shared: &Shared,
    kind: ModLoader,
    minecraft: &str,
    version: &str,
) -> Result<ServerFile> {
    let (address, name) = server(shared, kind).expect("only called for these loaders");
    let address = format!(
        "{address}/versions/{name}/{}/{}/server/json",
        urlencoding::encode(minecraft),
        urlencoding::encode(version),
    );
    let answer = sources::get(&address).await?;
    serde_json::from_slice(&answer)
        .map_err(|_| untrusted(format!("{address} answered no server file")))
}

/// The version file for `minecraft` with a version of the loader.
pub(super) async fn version_file(
    shared: &Shared,
    kind: ModLoader,
    minecraft: &str,
    loader: &ListedLoader,
) -> Result<Value> {
    let (address, name) = server(shared, kind).expect("only called for these loaders");
    let address = format!(
        "{address}/versions/{name}/{}/{}/profile/json",
        urlencoding::encode(minecraft),
        urlencoding::encode(&loader.version),
    );
    let answer = sources::get(&address).await?;
    let refused = |what: &str| untrusted(format!("{address} answered {what}"));
    let file: Value = serde_json::from_slice(&answer).map_err(|_| refused("no JSON"))?;
    let readable = VersionFile::deserialize(&file).map_err(|_| refused("no version file"))?;
    // Ornithe has a Minecraft version file of its own, `<version>-vanilla`.
    // Apart from the build of LWJGL it is Mojang's.
    match readable.inherits_from.as_deref() {
        Some(parent) if parent.strip_suffix("-vanilla").unwrap_or(parent) == minecraft => Ok(file),
        _ => Err(refused("a file for another Minecraft version")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(versions: &[(&str, Option<bool>)]) -> Vec<(String, bool)> {
        let versions = versions.iter().map(|(version, stable)| LoaderVersion {
            version: version.to_string(),
            stable: *stable,
        });
        marked(versions.collect())
            .into_iter()
            .map(|loader| (loader.version, loader.stable))
            .collect()
    }

    fn expected(versions: &[(&str, bool)]) -> Vec<(String, bool)> {
        let versions = versions.iter();
        versions
            .map(|(version, stable)| (version.to_string(), *stable))
            .collect()
    }

    #[test]
    fn fabrics_mark_splits_what_is_tried_out_from_what_was_released() {
        // Fabric marks only one version, not those before it.
        let fabric = [
            ("0.20.0", Some(false)),
            ("0.21.0", Some(false)),
            ("0.20.1", Some(true)),
            ("0.4.8+build.155", Some(false)),
            ("0.20.0-beta.1", Some(false)),
        ];
        assert_eq!(
            listed(&fabric),
            expected(&[
                ("0.21.0", false),
                ("0.20.1", true),
                ("0.20.0", true),
                ("0.20.0-beta.1", false),
                ("0.4.8+build.155", true),
            ])
        );
    }

    #[test]
    fn quilts_betas_are_known_by_their_names() {
        let quilt = [
            ("0.20.0-beta.9", None),
            ("0.31.0-beta.9", None),
            ("0.30.2", None),
        ];
        assert_eq!(
            listed(&quilt),
            expected(&[
                ("0.31.0-beta.9", false),
                ("0.30.2", true),
                ("0.20.0-beta.9", false),
            ])
        );
    }
}
