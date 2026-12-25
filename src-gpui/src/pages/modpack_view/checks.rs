//! What a modpack's view looks up at the mods' providers when the user asks: the
//! updates, and what the unknown files are.

use std::sync::Arc;

use futures::{StreamExt as _, stream};
use gpui::SharedString;
use quadrant_core::{
    models::{InstalledMod, LocalModpack, ModSource},
    providers::{UpdateCheck, check_update},
    settings,
};
use quadrant_host::QuadrantHost;

use crate::{
    i18n::describe,
    mod_catalog::CONCURRENCY,
    pages::mod_ui::{ModCard, Offer},
};

/// An unknown file and the mods it may be.
#[derive(Clone, Debug)]
pub struct Unknown {
    pub file_name: String,
    pub proposals: Vec<ModCard>,
}

/// What a check for updates found.
#[derive(Default)]
pub struct Updates {
    pub listed: Vec<ModCard>,
    /// How many mods couldn't be checked.
    pub unchecked: usize,
    /// Why, of the first of them.
    pub error: Option<SharedString>,
}

/// The updates of `modpack`, and the mods it can't have one for if the user
/// wants those listed. Asks about [`CONCURRENCY`] mods at a time.
pub async fn check_updates(
    host: QuadrantHost,
    modpack: Arc<LocalModpack>,
) -> anyhow::Result<Updates> {
    let show_unupgradeable = host.setting(&settings::SHOW_UNUPGRADEABLE_MODS)?;
    // An uploaded file has no newer versions to look for.
    let mut entries = modpack.mods.clone();
    entries.retain(|entry| entry.source != ModSource::Quadrant);
    let checks: Vec<_> = stream::iter(entries)
        .map(|entry| check_entry(entry, &modpack, show_unupgradeable))
        .buffered(CONCURRENCY)
        .collect()
        .await;
    let mut updates = Updates::default();
    for check in checks {
        match check {
            Ok(card) => updates.listed.extend(card),
            Err(error) => {
                log::warn!("update check failed: {error:#}");
                updates.unchecked += 1;
                updates.error.get_or_insert_with(|| describe(error));
            }
        }
    }
    Ok(updates)
}

/// The card of an entry of `modpack` in its update list, if it gets one.
async fn check_entry(
    entry: InstalledMod,
    modpack: &LocalModpack,
    show_unupgradeable: bool,
) -> anyhow::Result<Option<ModCard>> {
    let offer = if entry.source.site().is_none() {
        // Only the user can look whether a link has a newer file.
        Offer::Nothing
    } else {
        match check_update(&entry, modpack.version.clone(), modpack.mod_loader).await? {
            UpdateCheck::Available(file) => Offer::Update(file),
            UpdateCheck::UpToDate | UpdateCheck::Barred if show_unupgradeable => Offer::Nothing,
            UpdateCheck::UpToDate | UpdateCheck::Barred => return Ok(None),
        }
    };
    Ok(Some(ModCard::installed(&entry, offer)))
}

/// Looks each found file up, [`CONCURRENCY`] at a time, and groups the
/// proposals by file in the order they were found.
pub async fn identify(host: QuadrantHost, modpack: String) -> anyhow::Result<Vec<Unknown>> {
    let found = host.identify_modpack(modpack).await?;
    let lookups: Vec<_> = stream::iter(found)
        .map(|found| async move {
            let installed = found.installed_mod;
            let project = installed
                .source
                .provider()
                .ok()?
                .project(&installed.id)
                .await;
            let select = Offer::Select {
                download_url: installed.download_url,
            };
            Some((found.file_name, ModCard::new(project.ok()?, select)))
        })
        .buffered(CONCURRENCY)
        .collect()
        .await;
    let mut unknowns: Vec<Unknown> = Vec::new();
    for (file_name, proposal) in lookups.into_iter().flatten() {
        match unknowns
            .iter_mut()
            .find(|unknown| unknown.file_name == file_name)
        {
            Some(unknown) => unknown.proposals.push(proposal),
            None => unknowns.push(Unknown {
                file_name,
                proposals: vec![proposal],
            }),
        }
    }
    Ok(unknowns)
}
