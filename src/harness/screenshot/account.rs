//! The account page, and what an account adds to the list of modpacks. Nothing
//! is asked of Quadrant ID or Quadrant Sync.

use anyhow::{Context as _, Result};
use gpui::{Context, Window, px, size};

use super::{Camera, Stage, WINDOW, samples};
use crate::{
    pages::{MinecraftPreview, MinecraftSection},
    route::Route,
};

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::Account)?;
    camera.take(stage, "account-signed-out.png").await?;
    // Default builds have no Quadrant ID client, so this fails at once.
    stage.account(|page, _, cx| page.sign_in(cx))?;
    camera.take(stage, "account-sign-in-failed.png").await?;
    stage.sign_in()?;
    camera.take(stage, "account-signed-in.png").await?;
    minecraft(stage, camera).await?;
    stage.sign_out()
}

/// The Minecraft account of the signed-in account.
async fn minecraft(stage: &Stage, camera: &Camera) -> Result<()> {
    let show = |preview| on_minecraft(stage, |section, _, cx| section.preview(preview, cx));
    // The whole card, below the account's lines.
    stage.resize_height(1000.)?;
    for (preview, name) in [
        (MinecraftPreview::Unconnected, "unconnected"),
        (MinecraftPreview::Waiting, "waiting"),
        (MinecraftPreview::Connected, "connected"),
        (MinecraftPreview::NeedsReconnect, "needs-reconnect"),
        (MinecraftPreview::NoXboxAccount, "no-xbox-account"),
        (MinecraftPreview::TurnedOff, "turned-off"),
        (MinecraftPreview::SignInAgain, "sign-in-again"),
        (MinecraftPreview::Protected, "protected"),
        (MinecraftPreview::Locked, "locked"),
    ] {
        show(preview)?;
        camera.take(stage, &format!("minecraft-{name}.png")).await?;
    }
    stage.resize(size(px(800.), px(600.)))?;
    on_minecraft(stage, |section, window, cx| {
        section.preview_connect(window, cx)
    })?;
    camera
        .take(stage, "minecraft-connect-small-window.png")
        .await?;
    stage.close_dialogs().await?;
    stage.resize(WINDOW)?;
    on_minecraft(stage, |section, window, cx| {
        section.preview_connect(window, cx)
    })?;
    camera.take(stage, "minecraft-connect.png").await?;
    stage.close_dialogs().await?;
    on_minecraft(stage, |section, window, cx| {
        section.preview_change_password(window, cx)
    })?;
    camera.take(stage, "minecraft-change-password.png").await?;
    stage.close_dialogs().await
}

fn on_minecraft(
    stage: &Stage,
    f: impl FnOnce(&mut MinecraftSection, &mut Window, &mut Context<MinecraftSection>),
) -> Result<()> {
    stage.account(|page, window, cx| {
        let section = page.minecraft().context("nobody is signed in")?;
        section.update(cx, |section, cx| f(section, window, cx));
        Ok(())
    })?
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
