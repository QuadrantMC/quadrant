//! The jars CurseForge knows, which it finds by a fingerprint of their bytes.

use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};

use moka::future::Cache as MokaCache;
use once_cell::sync::Lazy;
use serde::Deserialize;
use serde_json::json;

use super::{
    FileRef, IdentifiedMod, UnknownJar,
    curseforge::{API, Answer, MINECRAFT_ID, ModFile, projects},
};
use crate::{
    Result,
    http::List,
    models::{InstalledMod, ModSource},
};

/// The files [`public_files`] found for a set of fingerprints.
static CURSEFORGE_FINGERPRINT_CACHE: Lazy<MokaCache<String, Vec<ModFile>>> = Lazy::new(|| {
    MokaCache::builder()
        .max_capacity(128)
        .time_to_live(Duration::from_secs(600))
        .build()
});

/// Looks every jar up in one fingerprint request, and ignores the files of
/// projects that are no longer public. The second list names the
/// jars that are published, but whose author bars other apps from downloading
/// them.
pub(super) async fn identify(jars: &[UnknownJar]) -> Result<(Vec<IdentifiedMod>, Vec<String>)> {
    log::info!("Identifying {} file(s) on CurseForge", jars.len());
    let files = files_like(jars).await?;

    let mut mods = Vec::new();
    let mut barred = Vec::new();
    for file in files {
        let Some(sha1) = file.sha1() else {
            continue;
        };
        // Copies of one file under several names share a single match.
        for jar in jars.iter().filter(|jar| jar.sha1 == sha1) {
            let Some(download_url) = file.url() else {
                barred.push(jar.file_name.clone());
                continue;
            };
            mods.push(IdentifiedMod {
                installed_mod: InstalledMod {
                    sha512: Some(jar.sha512.clone()),
                    ..InstalledMod::minimal(
                        file.mod_id.to_string(),
                        ModSource::CurseForge,
                        download_url.to_string(),
                    )
                },
                file_name: jar.file_name.clone(),
                published: Some(file.file_date),
                version: Some(file.version().to_string()),
            });
        }
    }
    Ok((mods, barred))
}

/// The files with the fingerprints of `jars`, which can be the same for
/// different files.
async fn files_like(jars: &[UnknownJar]) -> Result<Vec<ModFile>> {
    let fingerprints: Vec<u32> = jars.iter().map(|jar| jar.fingerprint).collect();
    let cache_key = fingerprint_cache_key(&fingerprints);

    match CURSEFORGE_FINGERPRINT_CACHE.get(&cache_key).await {
        Some(files) => Ok(files),
        None => {
            let files = public_files(&fingerprints).await?;
            CURSEFORGE_FINGERPRINT_CACHE
                .insert(cache_key, files.clone())
                .await;
            Ok(files)
        }
    }
}

/// The numbers that CurseForge has for those of `jars` that it publishes, by
/// their SHA-1. The author of one may bar other apps from downloading it.
pub(super) async fn numbers_of(jars: &[UnknownJar]) -> Result<HashMap<String, FileRef>> {
    let mut found = HashMap::new();
    for file in files_like(jars).await? {
        let Some(sha1) = file.sha1().map(str::to_string) else {
            continue;
        };
        if jars.iter().any(|jar| jar.sha1 == sha1) {
            let numbers = FileRef {
                project: file.mod_id,
                file: file.id,
            };
            found.insert(sha1, numbers);
        }
    }
    Ok(found)
}

/// The files with these fingerprints that a public project holds. CurseForge
/// still finds the files of a project it removed, such as a mod uploaded
/// without its author's permission, and calls them available, so the projects
/// are looked up too.
async fn public_files(fingerprints: &[u32]) -> Result<Vec<ModFile>> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Matches {
        exact_matches: List<Match>,
    }
    #[derive(Deserialize)]
    struct Match {
        file: ModFile,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct ProjectState {
        id: u64,
        is_available: bool,
    }

    let found: Answer<Matches> = API
        .post(
            &format!("/v1/fingerprints/{MINECRAFT_ID}"),
            &json!({ "fingerprints": fingerprints }),
        )
        .await?;
    let mut files: Vec<ModFile> = found
        .data
        .exact_matches
        .into_iter()
        .map(|found| found.file)
        .filter(|file| file.is_available)
        .collect();
    let mut project_ids: Vec<u64> = files.iter().map(|file| file.mod_id).collect();
    project_ids.sort_unstable();
    project_ids.dedup();
    let public: HashSet<u64> = projects::<ProjectState>(&project_ids)
        .await?
        .into_iter()
        .filter(|project| project.is_available)
        .map(|project| project.id)
        .collect();
    files.retain(|file| public.contains(&file.mod_id));
    Ok(files)
}

fn fingerprint_cache_key(fingerprints: &[u32]) -> String {
    let mut fingerprints = fingerprints.to_vec();
    fingerprints.sort_unstable();
    let fingerprints = fingerprints
        .into_iter()
        .map(|fingerprint| fingerprint.to_string())
        .collect::<Vec<_>>()
        .join(",");
    format!("{MINECRAFT_ID}:{fingerprints}")
}

#[cfg(test)]
pub(crate) async fn clear_curseforge_fingerprint_cache() {
    CURSEFORGE_FINGERPRINT_CACHE.invalidate_all();
    CURSEFORGE_FINGERPRINT_CACHE.run_pending_tasks().await;
}

pub type Buffer = Vec<u8>;

pub fn compute_hash(buffer: &Buffer) -> u32 {
    const MULTIPLEX: u32 = 1540483477;
    let normalized_length = compute_normalized_length(buffer);
    let mut num2 = 1 ^ normalized_length;
    let mut num3 = 0;
    let mut num4 = 0;

    for &b in buffer {
        if !is_whitespace_character(b) {
            num3 |= (b as u32) << num4;
            num4 += 8;
            if num4 == 32 {
                let num6 = num3.wrapping_mul(MULTIPLEX);
                let num7 = (num6 ^ (num6 >> 24)).wrapping_mul(MULTIPLEX);
                num2 = num2.wrapping_mul(MULTIPLEX) ^ num7;
                num3 = 0;
                num4 = 0;
            }
        }
    }

    if num4 > 0 {
        num2 = (num2 ^ num3).wrapping_mul(MULTIPLEX);
    }

    let num6 = (num2 ^ (num2 >> 13)).wrapping_mul(MULTIPLEX);
    num6 ^ (num6 >> 15)
}

pub fn compute_normalized_length(buffer: &Buffer) -> u32 {
    buffer
        .iter()
        .filter(|&&b| !is_whitespace_character(b))
        .count() as u32
}

pub fn is_whitespace_character(b: u8) -> bool {
    matches!(b, 9 | 10 | 13 | 32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_whitespace_character_matches_curseforge_set() {
        for b in [9, 10, 13, 32] {
            assert!(is_whitespace_character(b));
        }
        for b in [0, 8, 11, 12, 14, 31, 33, b'a', 0xff] {
            assert!(!is_whitespace_character(b));
        }
    }

    #[test]
    fn compute_normalized_length_ignores_whitespace() {
        assert_eq!(compute_normalized_length(&Vec::new()), 0);
        assert_eq!(compute_normalized_length(&vec![9, 10, 13, 32]), 0);
        assert_eq!(
            compute_normalized_length(&b"\t\nhello\r world\t\r\n ".to_vec()),
            10
        );
        assert_eq!(
            compute_normalized_length(&vec![
                0x00, 0x01, 0xfe, 0xff, 0x7f, 0x80, 0x09, 0x0a, 0x0d, 0x20, 0x41
            ]),
            7
        );
    }

    #[test]
    fn compute_hash_golden_values() {
        assert_eq!(compute_hash(&Vec::new()), 1540447798);
        assert_eq!(compute_hash(&b"helloworld".to_vec()), 2824650221);
        assert_eq!(
            compute_hash(&vec![
                0x00, 0x01, 0xfe, 0xff, 0x7f, 0x80, 0x09, 0x0a, 0x0d, 0x20, 0x41
            ]),
            2087903364
        );
    }

    #[test]
    fn compute_hash_strips_whitespace_bytes() {
        assert_eq!(
            compute_hash(&b"\t\nhello\r world\t\r\n ".to_vec()),
            compute_hash(&b"helloworld".to_vec())
        );
        assert_eq!(
            compute_hash(&vec![9, 10, 13, 32, 32, 13, 10, 9]),
            compute_hash(&Vec::new())
        );
    }
}

#[cfg(all(test, feature = "curseforge"))]
mod lookup_tests {
    use super::*;
    use crate::{
        test_support::{ProviderServer, seed_pack, setup_mc_folder},
        unknown_mods::{identify_modpack, list_unknown_mods, unknown_jars},
    };
    use httpmock::prelude::*;
    use sha1::Digest;

    #[tokio::test]
    async fn identify_modpack_curseforge_uses_manual_fingerprint_cache() {
        let server = ProviderServer::start().await;

        let (_dir, mc_folder) = setup_mc_folder();
        let modpack_dir = mc_folder.join("modpacks").join("alpha");
        seed_pack(&mc_folder, Vec::new(), &[]);

        let file_bytes = b"curseforge-jar";
        std::fs::write(modpack_dir.join("unknown.jar"), file_bytes).unwrap();
        let sha1 = hex::encode(sha1::Sha1::digest(file_bytes));

        let fingerprint = server.mock(|when, then| {
            when.method(POST)
                .path("/v1/fingerprints/432")
                .header("x-api-key", API.key.unwrap());
            then.status(200).json_body(json!({
                "data": {
                    "exactMatches": [{
                        "file": {
                            "id": 1,
                            "gameId": 432,
                            "modId": 123,
                            "isAvailable": true,
                            "fileName": "unknown.jar",
                            "hashes": [{
                                "value": sha1,
                                "algo": 1
                            }],
                            "fileDate": "2024-01-01T00:00:00+00:00",
                            "fileLength": 15,
                            "downloadUrl": "https://example.invalid/mod.jar"
                        }
                    }]
                }
            }));
        });

        let project = mock_projects(&server, json!([{ "id": 123, "isAvailable": true }]));

        let jars = unknown_jars(&mc_folder, "alpha").await.unwrap();
        let first = identify(&jars).await.unwrap();
        let second = identify(&jars).await.unwrap();

        assert_eq!(first.0.len(), 1);
        assert_eq!(second.0.len(), 1);
        fingerprint.assert_calls(1);
        project.assert_calls(1);
    }

    fn mock_projects(server: &MockServer, projects: serde_json::Value) -> httpmock::Mock<'_> {
        server.mock(|when, then| {
            when.method(POST)
                .path("/v1/mods")
                .header("x-api-key", API.key.unwrap());
            then.status(200).json_body(json!({ "data": projects }));
        })
    }

    #[tokio::test]
    async fn every_file_curseforge_publishes_is_reported_as_published() {
        let server = ProviderServer::start().await;
        let (_dir, mc_folder) = setup_mc_folder();
        let modpack_dir = mc_folder.join("modpacks").join("alpha");
        seed_pack(&mc_folder, Vec::new(), &[]);
        for (name, bytes) in [
            ("twice.jar", "published"),
            ("twice (1).jar", "published"),
            ("barred.jar", "author says no"),
            ("removed.jar", "project removed"),
            ("forgotten.jar", "project forgotten"),
            ("mine.jar", "my own"),
        ] {
            std::fs::write(modpack_dir.join(name), bytes).unwrap();
        }
        let published = |bytes: &str, mod_id: i64, download_url: Option<&str>| {
            json!({ "file": {
                "id": 1,
                "gameId": 432,
                "modId": mod_id,
                "isAvailable": true,
                "fileName": "published.jar",
                "hashes": [{ "value": hex::encode(sha1::Sha1::digest(bytes)), "algo": 1 }],
                "fileDate": "2024-01-01T00:00:00+00:00",
                "fileLength": 9,
                "downloadUrl": download_url,
            }})
        };
        server.mock(|when, then| {
            when.method(POST).path("/v1/fingerprints/432");
            then.status(200)
                .json_body(json!({ "data": { "exactMatches": [
                    published("published", 1, Some("https://example.invalid/published.jar")),
                    published("author says no", 2, None),
                    published("project removed", 3, Some("https://example.invalid/removed.jar")),
                    published("project forgotten", 4, None),
                ]}}));
        });
        mock_projects(
            &server,
            json!([
                { "id": 1, "isAvailable": true },
                { "id": 2, "isAvailable": true },
                { "id": 3, "isAvailable": false },
            ]),
        );
        server.mock(|when, then| {
            when.method(POST).path("/v2/version_files");
            then.status(503);
        });

        let listed = list_unknown_mods(&mc_folder, "alpha", true, true)
            .await
            .unwrap();

        // Modrinth being down doesn't hide what CurseForge answered.
        assert!(listed.provider_check_failed);
        let file = |name: &str| {
            let file = listed.files.iter().find(|file| file.file_name == name);
            let file = file.unwrap();
            let matches: Vec<_> = file.matches.iter().map(|mod_| mod_.id.as_str()).collect();
            (matches, file.barred_on.clone())
        };
        assert_eq!(file("twice.jar"), (vec!["1"], vec![]));
        assert_eq!(file("twice (1).jar"), (vec!["1"], vec![]));
        assert_eq!(file("barred.jar"), (vec![], vec![ModSource::CurseForge]));
        // Removed projects count as if CurseForge never had the file.
        assert_eq!(file("removed.jar"), (vec![], vec![]));
        assert_eq!(file("forgotten.jar"), (vec![], vec![]));
        assert_eq!(file("mine.jar"), (vec![], vec![]));
        // Identifying can't offer less than both providers were asked for.
        let identified = identify_modpack(&mc_folder, "alpha".to_string(), true, true).await;
        assert!(identified.is_err());
    }
}
