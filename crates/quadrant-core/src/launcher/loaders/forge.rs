//! Which versions of Forge and NeoForge there are, and for which Minecraft
//! version each is.

use std::{cmp::Ordering, collections::HashMap, time::Duration};

use anyhow::anyhow;
use serde::Deserialize;

use super::{ListedLoader, order};
use crate::{
    Result,
    launcher::{files, shared::Shared},
    models::ModLoader,
};

/// The first Forge with an installer, for Minecraft 1.5.2. Before that people
/// put it into the game's jar by hand.
const FIRST_WITH_INSTALLER: &str = "7.8.0.684";
/// The builds after it whose installer is missing.
const WITHOUT_INSTALLER: [&str; 6] = [
    "8.9.0.749",
    "8.9.0.751",
    "9.11.1.960",
    "9.11.1.961",
    "9.11.1.963",
    "9.11.1.964",
];

/// The version that NeoForge began with, still under Forge's name.
const FIRST_NEOFORGE: &str = "1.20.1";

pub(super) async fn forge_versions(
    shared: &Shared,
    minecraft: &str,
    max_age: Duration,
) -> Result<Vec<ListedLoader>> {
    #[derive(Deserialize)]
    struct Marks {
        promos: HashMap<String, String>,
    }
    let address = format!(
        "{}/net/minecraftforge/forge/maven-metadata.xml",
        shared.sources.forge
    );
    let path = super::list_path(shared, ModLoader::Forge, "versions");
    let marks = super::list_path(shared, ModLoader::Forge, "marks");
    let published = async {
        let mut tries = files::Tries::default();
        loop {
            let result = files::cached(&address, &path, max_age, read_metadata).await;
            if !tries.ask_again(&result).await {
                break result;
            }
        }
    };
    let (published, marks) = futures::join!(
        published,
        files::cached_list::<Marks>(&shared.sources.forge_marks, &marks, max_age),
    );
    let mut listed = forge_for(&published?, minecraft);
    match marks {
        Ok(marks) => {
            let recommended = marks.promos.get(&format!("{minecraft}-recommended"));
            for loader in &mut listed {
                loader.recommended = Some(&loader.version) == recommended;
                // Forge calls itself a beta in the game until then.
                loader.stable = recommended.is_some();
            }
        }
        Err(error) => log::warn!("Couldn't find out which Forge is recommended: {error:#}"),
    }
    Ok(listed)
}

/// The versions in a Maven repository's `maven-metadata.xml`.
fn read_metadata(answer: &[u8]) -> Result<Vec<String>> {
    let text = std::str::from_utf8(answer)?;
    let versions: Vec<_> = text
        .split("<version>")
        .skip(1)
        .filter_map(|rest| rest.split_once("</version>"))
        .map(|(version, _)| version.trim().to_string())
        .collect();
    if versions.is_empty() {
        return Err(anyhow!("no versions in the list"));
    }
    Ok(versions)
}

/// Picks out of `1.20.1-47.4.32`, `1.7.10-10.13.4.1614-1.7.10` and so on.
fn forge_for(published: &[String], minecraft: &str) -> Vec<ListedLoader> {
    let mut listed: Vec<ListedLoader> = published
        .iter()
        .filter_map(|published_as| {
            let mut parts = published_as.splitn(3, '-');
            let (game, version) = (parts.next()?, parts.next()?);
            // Otherwise it is somebody's experiment.
            let is_official = parts.next().is_none_or(|branch| {
                branch.contains('.') || matches!(branch, "mc172" | "prerelease")
            });
            let has_installer = order::compare(version, FIRST_WITH_INSTALLER) != Ordering::Less
                && !WITHOUT_INSTALLER.contains(&version);
            (game.replace('_', "-") == minecraft && is_official && has_installer).then(|| {
                ListedLoader {
                    version: version.to_string(),
                    stable: true,
                    recommended: false,
                    published_as: published_as.clone(),
                }
            })
        })
        .collect();
    listed.sort_by(|a, b| order::compare(&b.version, &a.version));
    listed.dedup_by(|a, b| a.version == b.version);
    listed
}

pub(super) async fn neoforge_versions(
    shared: &Shared,
    minecraft: &str,
    max_age: Duration,
) -> Result<Vec<ListedLoader>> {
    #[derive(Deserialize)]
    struct Published {
        versions: Vec<String>,
    }
    let artifact = neoforge_artifact(minecraft);
    let address = format!(
        "{}/api/maven/versions/releases/net/neoforged/{artifact}",
        shared.sources.neoforge
    );
    let path = super::list_path(shared, ModLoader::NeoForge, artifact);
    let published: Published = files::cached_list(&address, &path, max_age).await?;
    Ok(neoforge_for(&published.versions, minecraft))
}

fn neoforge_artifact(minecraft: &str) -> &'static str {
    if minecraft == FIRST_NEOFORGE {
        "forge"
    } else {
        "neoforge"
    }
}

fn neoforge_for(published: &[String], minecraft: &str) -> Vec<ListedLoader> {
    let mut listed: Vec<ListedLoader> = published
        .iter()
        .filter_map(|published_as| {
            let version = if minecraft == FIRST_NEOFORGE {
                published_as.strip_prefix("1.20.1-")?
            } else {
                (neoforge_minecraft(published_as)? == minecraft).then_some(published_as)?
            };
            Some(ListedLoader {
                version: version.to_string(),
                stable: !order::is_prerelease(version),
                recommended: false,
                published_as: published_as.clone(),
            })
        })
        .collect();
    listed.sort_by(|a, b| order::compare(&b.version, &a.version));
    listed
}

/// The Minecraft version in a version of NeoForge: 21.1.269 is for 1.21.1,
/// 21.0.167 for 1.21, 26.4.1.7-beta for 26.4.1, 26.4.0.34-beta for 26.4 and
/// 26.1.0.0-alpha.15+pre-3 for 26.1-pre-3.
fn neoforge_minecraft(version: &str) -> Option<String> {
    let (version, snapshot) = version
        .split_once('+')
        .map_or((version, None), |(version, snapshot)| {
            (version, Some(snapshot))
        });
    let (numbers, _) = version.split_once('-').unwrap_or((version, ""));
    let parts: Vec<_> = numbers.split('.').collect();
    let release = match parts[..] {
        // An April Fools' version, by its name.
        ["0", name, _] => name.to_string(),
        [major, "0", _] => format!("1.{major}"),
        [major, minor, _] => format!("1.{major}.{minor}"),
        [year, drop, "0", _] => format!("{year}.{drop}"),
        [year, drop, fix, _] => format!("{year}.{drop}.{fix}"),
        _ => return None,
    };
    Some(match snapshot {
        Some(snapshot) => format!("{release}-{snapshot}"),
        None => release,
    })
}

/// Where the installer of a version of either is.
pub(super) fn installer(
    shared: &Shared,
    kind: ModLoader,
    minecraft: &str,
    loader: &ListedLoader,
) -> String {
    let (repository, artifact) = if kind == ModLoader::NeoForge {
        let artifact = neoforge_artifact(minecraft);
        (
            format!("{}/releases/net/neoforged", shared.sources.neoforge),
            artifact,
        )
    } else {
        let repository = format!("{}/net/minecraftforge", shared.sources.forge);
        (repository, "forge")
    };
    let version = &loader.published_as;
    format!("{repository}/{artifact}/{version}/{artifact}-{version}-installer.jar")
}

/// Forge for these calls something inside Java 8 that 8u321 changed, except for
/// its last versions.
pub(super) fn wants_old_java(kind: ModLoader, minecraft: &str) -> bool {
    let line = minecraft.strip_prefix("1.").and_then(|rest| {
        let line = rest.split('.').next()?;
        line.parse::<u32>().ok()
    });
    kind == ModLoader::Forge && line.is_some_and(|line| (13..=16).contains(&line))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn versions(listed: &[ListedLoader]) -> Vec<&str> {
        listed
            .iter()
            .map(|loader| loader.version.as_str())
            .collect()
    }

    /// From the list of 2026-12-29.
    const FORGE: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<metadata>
  <groupId>net.minecraftforge</groupId>
  <artifactId>forge</artifactId>
  <versioning>
    <latest>26.4.1-68.0.2</latest>
    <release>26.4.1-68.0.2</release>
    <versions>
      <version>1.20.1-47.4.5</version>
      <version>1.20.1-47.4.32</version>
      <version>1.20.1-47.4.4</version>
      <version>1.12.2-14.23.5.2860</version>
      <version>1.12.2-14.23.5.2864</version>
      <version>1.12.2-14.23.5.2847-4627</version>
      <version>1.10.2-12.18.0.2001-1.10.0</version>
      <version>1.10.2-12.18.1.2025-failtests</version>
      <version>1.7.10-10.13.4.1614-1.7.10</version>
      <version>1.7.10_pre4-10.12.2.1149-prerelease</version>
      <version>1.6.4-9.11.1.960</version>
      <version>1.6.4-9.11.1.1345</version>
      <version>1.5.2-7.8.1.738</version>
      <version>1.5.1-7.7.2.682</version>
      <version>26.4.1-68.0.2</version>
    </versions>
  </versioning>
</metadata>"#;

    #[test]
    fn forge_is_listed_for_its_minecraft_version_with_the_newest_first() {
        let published = read_metadata(FORGE).unwrap();
        for (minecraft, listed) in [
            ("1.20.1", &["47.4.32", "47.4.5", "47.4.4"][..]),
            ("1.12.2", &["14.23.5.2864", "14.23.5.2860"]),
            ("1.10.2", &["12.18.0.2001"]),
            ("1.7.10-pre4", &["10.12.2.1149"]),
            ("1.6.4", &["9.11.1.1345"]),
            ("1.5.2", &["7.8.1.738"]),
            ("1.5.1", &[]),
            ("26.4.1", &["68.0.2"]),
            ("26.4", &[]),
        ] {
            assert_eq!(versions(&forge_for(&published, minecraft)), listed);
        }
        let old = forge_for(&published, "1.7.10");
        assert_eq!(
            installer(
                &Shared::new("data".as_ref()),
                ModLoader::Forge,
                "1.7.10",
                &old[0]
            ),
            "https://maven.minecraftforge.net/net/minecraftforge/forge/1.7.10-10.13.4.1614-1.7.10/forge-1.7.10-10.13.4.1614-1.7.10-installer.jar"
        );
        assert!(read_metadata(b"<html>").is_err());
    }

    #[test]
    fn neoforges_version_says_which_minecraft_it_is_for() {
        for (version, minecraft) in [
            ("20.2.3-beta", "1.20.2"),
            ("21.0.167", "1.21"),
            ("21.1.269", "1.21.1"),
            ("21.10.64", "1.21.10"),
            ("26.1.0.0-alpha.1+snapshot-1", "26.1-snapshot-1"),
            ("26.1.0.0-alpha.15+pre-3", "26.1-pre-3"),
            ("26.4.0.34-beta", "26.4"),
            ("26.4.1.7-beta", "26.4.1"),
            ("0.25w14craftmine.3-beta", "25w14craftmine"),
        ] {
            assert_eq!(neoforge_minecraft(version).as_deref(), Some(minecraft));
        }
        assert_eq!(neoforge_minecraft("47.1"), None);

        let published = ["21.1.9", "21.1.269", "26.1.2.13-beta", "26.1.2.130", "junk"];
        let published = published.map(String::from);
        assert_eq!(
            versions(&neoforge_for(&published, "1.21.1")),
            ["21.1.269", "21.1.9"]
        );
        let newest = neoforge_for(&published, "26.1.2");
        assert!(newest[0].stable && !newest[1].stable);

        let first = ["1.20.1-47.1.5", "1.20.1-47.1.106", "47.1.82"].map(String::from);
        let first = neoforge_for(&first, "1.20.1");
        assert_eq!(versions(&first), ["47.1.106", "47.1.5"]);
        assert_eq!(
            installer(
                &Shared::new("data".as_ref()),
                ModLoader::NeoForge,
                "1.20.1",
                &first[0]
            ),
            "https://maven.neoforged.net/releases/net/neoforged/forge/1.20.1-47.1.106/forge-1.20.1-47.1.106-installer.jar"
        );
    }
}
