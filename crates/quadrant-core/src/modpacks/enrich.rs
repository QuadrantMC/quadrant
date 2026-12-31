//! Names and other details of manifest entries that were recorded without
//! them, from their providers.

use crate::{
    Result,
    models::{InstalledMod, InstalledModpack},
    pack_dir::PackDir,
    providers::Project,
};
use futures::StreamExt;

/// Fills in an entry that has only its basic fields from its provider's record,
/// whose id also replaces a slug the entry was asked for by.
pub async fn enrich_installed_mod(mod_: InstalledMod) -> Result<InstalledMod> {
    if !mod_.name.is_empty() {
        return Ok(mod_);
    }
    let Ok(provider) = mod_.source.provider() else {
        return Ok(mod_);
    };
    let details = provider.project(&mod_.id).await?;
    Ok(described(mod_, details))
}

/// The entry with what its project says. What it says it is itself stays, since
/// its file is where those are.
pub(crate) fn described(mod_: InstalledMod, details: Project) -> InstalledMod {
    let mod_type = mod_.mod_type.known().unwrap_or(details.mod_type);
    InstalledMod {
        id: details.id,
        name: details.name,
        download_count: details.download_count,
        version: details.version,
        mod_type: mod_type.into(),
        slug: details.slug,
        thumbnail_urls: details.thumbnail_urls,
        description: details.description,
        license: details.license,
        mod_icon_url: details.mod_icon_url,
        ..mod_
    }
}

/// How long an entry whose details could not be fetched is left alone, so an
/// offline listing does not wait on the same failing requests every time.
const ENRICH_RETRY_AFTER: std::time::Duration = std::time::Duration::from_secs(10 * 60);
const ENRICH_CONCURRENCY: usize = 8;

type EnrichKey = (String, String);

static ENRICH_FAILURES: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashMap<EnrichKey, std::time::Instant>>,
> = std::sync::LazyLock::new(Default::default);

fn enrich_key(mod_: &InstalledMod) -> EnrichKey {
    (format!("{:?}", mod_.source), mod_.id.clone())
}

/// Fetches the details of the provider entries that have no name, a few at a
/// time. Returns whether any entry learned its name.
pub(crate) async fn enrich_unnamed_mods(modpack: &mut InstalledModpack) -> bool {
    let now = std::time::Instant::now();
    let pending: Vec<usize> = {
        let failures = ENRICH_FAILURES
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        modpack
            .mods
            .iter()
            .enumerate()
            .filter(|(_, mod_)| mod_.name.is_empty() && mod_.source.provider().is_ok())
            .filter(|(_, mod_)| {
                failures
                    .get(&enrich_key(mod_))
                    .is_none_or(|failed_at| now.duration_since(*failed_at) >= ENRICH_RETRY_AFTER)
            })
            .map(|(index, _)| index)
            .collect()
    };
    if pending.is_empty() {
        return false;
    }

    let results: Vec<(usize, Result<InstalledMod>)> =
        futures::stream::iter(pending.into_iter().map(|index| {
            let mod_ = modpack.mods[index].clone();
            async move { (index, enrich_installed_mod(mod_).await) }
        }))
        .buffer_unordered(ENRICH_CONCURRENCY)
        .collect()
        .await;

    let mut changed = false;
    let mut failures = ENRICH_FAILURES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (index, result) in results {
        let key = enrich_key(&modpack.mods[index]);
        match result {
            Ok(enriched) if !enriched.name.is_empty() => {
                failures.remove(&key);
                // A listing leaves the id as the manifest has it, which is
                // what a change to the entry names.
                modpack.mods[index] = InstalledMod {
                    id: key.1,
                    ..enriched
                };
                changed = true;
            }
            // The provider has no name for it either.
            Ok(_) => {
                failures.insert(key, now);
            }
            Err(e) => {
                log::warn!(
                    "Failed to enrich mod {} in modpack \"{}\": {}",
                    modpack.mods[index].id,
                    modpack.name,
                    e
                );
                failures.insert(key, now);
            }
        }
    }
    changed
}

/// Writes the names a listing fetched onto the manifest as it is now: the
/// fetches took a while, and another write may have landed meanwhile. Writing
/// also moves a `modConfig.json` to `modConfigV2.json`.
pub(crate) fn record_names(pack: &PackDir, listed: &[InstalledMod]) -> Result<()> {
    pack.edit(|manifest| {
        for mod_ in manifest.mods.iter_mut().filter(|mod_| mod_.name.is_empty()) {
            let enriched = listed.iter().find(|enriched| {
                !enriched.name.is_empty()
                    && enriched.id == mod_.id
                    && enriched.source == mod_.source
                    && enriched.download_url == mod_.download_url
            });
            if let Some(enriched) = enriched {
                *mod_ = InstalledMod {
                    sha512: mod_.sha512.take(),
                    ..enriched.clone()
                };
            }
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::{ModLoader, ModSource, modpack_path},
        modpacks::{edit::create_modpack, get_modpack},
        test_support::setup_mc_folder,
    };

    #[tokio::test]
    async fn listing_leaves_a_manifest_alone_when_no_entry_learned_a_name() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "bare", "1.20.1", ModLoader::Fabric).unwrap();
        let bare = InstalledMod::minimal(
            "listing-cache-test-id".to_string(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/data/x/versions/y/bare.jar".to_string(),
        );
        let manifest_path = modpack_path(&mc_folder, "bare").join("modConfigV2.json");
        let mut manifest: InstalledModpack =
            serde_json::from_slice(&std::fs::read(&manifest_path).unwrap()).unwrap();
        manifest.mods.push(bare.clone());
        std::fs::write(&manifest_path, serde_json::to_string(&manifest).unwrap()).unwrap();
        let before = std::fs::read(&manifest_path).unwrap();
        ENRICH_FAILURES
            .lock()
            .unwrap()
            .insert(enrich_key(&bare), std::time::Instant::now());

        let listed = get_modpack(&mc_folder, "bare").await.unwrap().unwrap();
        assert_eq!(listed.mods.len(), 1);
        assert!(listed.mods[0].name.is_empty());
        assert_eq!(std::fs::read(&manifest_path).unwrap(), before);
    }
}
