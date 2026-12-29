//! The account page, and what an account adds to the list of modpacks. Nothing
//! is asked of Quadrant ID or Quadrant Sync.

use anyhow::Result;

use super::{Camera, Stage, samples};
use crate::route::Route;

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::Account)?;
    camera.take(stage, "account-signed-out.png").await?;
    // Default builds have no Quadrant ID client, so this fails at once.
    stage.account(|page, _, cx| page.sign_in(cx))?;
    camera.take(stage, "account-sign-in-failed.png").await?;
    stage.sign_in()?;
    #[cfg(feature = "launcher")]
    super::minecraft::offer(stage)?;
    camera.take(stage, "account-signed-in.png").await?;
    #[cfg(feature = "launcher")]
    super::minecraft::card(stage, camera).await?;
    stage.sign_out()
}

pub async fn cloud(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.sign_in()?;
    let synced = samples::synced();
    stage.modpacks(|page, _, cx| page.preview_synced(synced, cx))?;
    camera.take(stage, "modpacks-synced.png").await?;

    stage.open_details(samples::ALPHA_PACK)?;
    camera.take(stage, "details-synced.png").await?;
    stage.modpacks(|page, _, cx| page.toggle_sync_panel(cx))?;
    camera.take(stage, "details-sync-panel.png").await?;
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
