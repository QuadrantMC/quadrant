//! The account page, and what an account adds to the list of modpacks. Nothing
//! is asked of Quadrant ID or Quadrant Sync.

use std::path::Path;

use anyhow::Result;
use quadrant_core::{
    events::{HostEvent, Progress},
    settings,
};

use super::{Camera, Stage, samples};
use crate::{
    backend::Backend, events::HostEvents, harness::stage::BETA_PACK, local_packs::LocalPacks,
    prefs::Prefs, route::Route, sign_in::SignIn,
};

/// A pack in [`samples::synced`] that isn't on this computer.
const GAMMA_PACK: &str = "Gamma Pack";

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::QuadrantId)?;
    camera.take(stage, "account-signed-out.png").await?;
    // Default builds have no Quadrant ID client, so this fails at once.
    stage.update(|_, cx| SignIn::start(cx))?;
    camera.take(stage, "account-sign-in-failed.png").await?;
    stage.sign_in()?;
    #[cfg(feature = "launcher")]
    let launcher = stage.update(|_, cx| crate::launcher::is_shown(cx))?;
    #[cfg(feature = "launcher")]
    if launcher {
        super::minecraft::offer(stage)?;
    }
    camera.take(stage, "account-signed-in.png").await?;
    #[cfg(feature = "launcher")]
    if launcher {
        super::minecraft::card(stage, camera).await?;
    }
    streamer_mode(stage, true)?;
    camera.take(stage, "account-streamer-mode.png").await?;
    streamer_mode(stage, false)?;
    stage.sign_out()
}

pub fn streamer_mode(stage: &Stage, streamer_mode: bool) -> Result<()> {
    stage.update(|_, cx| {
        let prefs = Prefs::global(cx).clone();
        Prefs {
            streamer_mode,
            ..prefs
        }
        .apply(cx)
    })
}

/// A synced pack whose first download is at 42%, with only its folder made,
/// and one that is updated meanwhile.
async fn downloading(stage: &Stage, camera: &Camera) -> Result<()> {
    let folder = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            let mc_folder = settings::MC_FOLDER.read(&host.config_values()?);
            let folder = Path::new(&mc_folder).join("modpacks").join(GAMMA_PACK);
            std::fs::create_dir_all(&folder)?;
            Ok(folder)
        })
    })?;
    let folder = folder.await?;
    stage.update(|_, cx| {
        LocalPacks::changed(cx);
        HostEvents::global(cx).update(cx, |_, cx| {
            for (modpack, share) in [(GAMMA_PACK, 0.42), (BETA_PACK, 0.8)] {
                cx.emit(HostEvent::ModpackDownloadProgress {
                    modpack: modpack.into(),
                    progress: Progress::new(share),
                });
            }
        });
    })?;
    camera.take(stage, "modpacks-downloading.png").await?;
    std::fs::remove_dir(folder)?;
    stage.update(|_, cx| {
        LocalPacks::changed(cx);
        HostEvents::global(cx).update(cx, |_, cx| {
            for modpack in [GAMMA_PACK, BETA_PACK] {
                let modpack = modpack.into();
                cx.emit(HostEvent::ModpackDownloadFailed { modpack });
            }
        });
    })
}

pub async fn cloud(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.sign_in()?;
    let synced = samples::synced();
    stage.modpacks(|page, _, cx| page.preview_synced(synced, cx))?;
    camera.take(stage, "modpacks-synced.png").await?;
    downloading(stage, camera).await?;

    stage.open_details(samples::ALPHA_PACK)?;
    camera.take(stage, "details-synced.png").await?;
    stage.modpacks(|page, _, cx| page.toggle_sync_panel(cx))?;
    camera.take(stage, "details-sync-panel.png").await?;
    streamer_mode(stage, true)?;
    camera
        .take(stage, "details-sync-panel-streamer-mode.png")
        .await?;
    streamer_mode(stage, false)?;
    stage.modpacks(|page, _, cx| page.back(cx))?;
    stage.on_modpack(samples::ALPHA_PACK, |page, modpack, window, cx| {
        page.confirm_sync_anyway(modpack, window, cx)
    })?;
    camera.take(stage, "sync-conflict.png").await?;
    stage.close_dialogs().await?;

    stage.modpacks(|page, window, cx| page.preview_search("1234567", window, cx))?;
    camera.take(stage, "share-code.png").await?;

    let shared = samples::risky_synced();
    stage.modpacks(|page, window, cx| page.preview_shared(&shared, window, cx))?;
    camera.take(stage, "shared-loading.png").await?;
    stage.modpacks(|page, window, cx| page.preview_install_review(&shared, window, cx))?;
    camera.take(stage, "install-review.png").await?;
    stage.close_dialogs().await?;

    stage.modpacks(|page, window, cx| page.preview_search("", window, cx))?;
    stage.sign_out()
}
