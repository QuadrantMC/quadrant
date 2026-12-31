//! The card of the Minecraft accounts and the page with one's skins, with
//! made-up ones. Someone is signed in and the account page is shown.

use anyhow::{Context as _, Result};
use gpui::{Context, Window, px, size};

use super::{Camera, Stage, WINDOW, settings::apply};
use crate::{
    color_theme,
    i18n::Locale,
    pages::{MinecraftPreview, MinecraftSection},
    prefs::Prefs,
};

/// Shows the card with nothing connected, in place of the answer that isn't
/// asked for.
pub fn offer(stage: &Stage) -> Result<()> {
    on_minecraft(stage, |section, _, cx| {
        section.preview(MinecraftPreview::Unconnected, cx)
    })
}

pub async fn card(stage: &Stage, camera: &Camera) -> Result<()> {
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
    stage.close_dialogs().await?;
    looks(stage, camera).await?;
    skins(stage, camera, "").await
}

async fn skins(stage: &Stage, camera: &Camera, look: &str) -> Result<()> {
    stage.account(|page, _, cx| page.preview_skins(cx))?;
    camera
        .take(stage, &format!("minecraft-skins{look}.png"))
        .await?;
    stage.account(|page, _, cx| page.back(cx))?;
    Ok(())
}

/// The fullest card and its dialog in a light theme, in one with edges of its
/// own, and in Ukrainian.
async fn looks(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let ukrainian = Prefs {
        locale: Locale::Ukrainian,
        ..base.clone()
    };
    let themes = color_theme::built_in()
        .iter()
        .filter(|theme| ["light", "launcher"].contains(&theme.id.as_str()))
        .map(|theme| {
            let prefs = Prefs {
                color_theme: theme.id.clone(),
                ..base.clone()
            };
            (theme.id.as_str(), prefs)
        });
    for (name, prefs) in themes.chain([("uk", ukrainian)]) {
        apply(stage, prefs)?;
        stage.resize_height(1000.)?;
        on_minecraft(stage, |section, _, cx| {
            section.preview(MinecraftPreview::Locked, cx)
        })?;
        camera
            .take(stage, &format!("minecraft-locked-{name}.png"))
            .await?;
        stage.resize(size(px(800.), px(600.)))?;
        on_minecraft(stage, |section, window, cx| {
            section.preview_change_password(window, cx)
        })?;
        camera
            .take(stage, &format!("minecraft-dialog-{name}.png"))
            .await?;
        stage.close_dialogs().await?;
        skins(stage, camera, &format!("-{name}")).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)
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
