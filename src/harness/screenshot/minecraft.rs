//! The card of the Minecraft accounts and the page with one's skins, with
//! made-up ones. Someone is signed in and the account page is shown.

use anyhow::{Context as _, Result};
use gpui::{AppContext as _, Context, Entity, Window, px, size};

use super::{Camera, Stage, WINDOW, settings::apply};
use crate::{
    color_theme,
    i18n::Locale,
    pages::{MinecraftPreview, MinecraftSection, SkinsPage},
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
    on_minecraft(stage, |section, window, cx| {
        section.preview_add_name(window, cx)
    })?;
    camera.take(stage, "minecraft-offline-name.png").await?;
    stage.close_dialogs().await?;
    looks(stage, camera).await?;
    skins(stage, camera, "").await
}

/// The skins with a synced one to look at, with one that isn't, and with one
/// that can't be, once nobody can be reached. Over them each of the dialogs.
async fn skins(stage: &Stage, camera: &Camera, look: &str) -> Result<()> {
    let show = |picked, limit| {
        stage.account(|page, _, cx| {
            let skins = cx.new(|cx| SkinsPage::preview(picked, limit, cx));
            page.preview_skins(skins.clone(), cx);
            skins
        })
    };
    let take = async |name: &str| {
        let name = format!("minecraft-skins{name}{look}.png");
        camera.take(stage, &name).await
    };
    type Open = fn(&mut SkinsPage, &mut Window, &mut Context<SkinsPage>);
    let over = async |page: &Entity<SkinsPage>, open: Open, name: &str| -> Result<()> {
        stage.update(|window, cx| page.update(cx, |page, cx| open(page, window, cx)))?;
        take(name).await?;
        stage.close_dialogs().await
    };
    let unsynced = show(3, 5)?;
    take("-unsynced").await?;
    over(&unsynced, SkinsPage::preview_delete, "-delete-unsynced").await?;
    over(&unsynced, SkinsPage::preview_rename, "-rename").await?;
    over(&unsynced, SkinsPage::preview_unlock, "-unlock").await?;
    let full = show(3, 3)?;
    stage.update(|_, cx| full.update(cx, |page, cx| page.preview_offline(cx)))?;
    take("-full").await?;
    let synced = show(1, 5)?;
    take("").await?;
    over(&synced, SkinsPage::preview_delete, "-delete").await?;
    stage.account(|page, _, cx| page.back(cx))?;
    Ok(())
}

/// The fullest card and its dialog in a light theme, in one with edges of its
/// own, and in Ukrainian.
async fn looks(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let ukrainian = Prefs {
        locale: Locale::named("uk"),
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
        // As narrow, with the whole page.
        stage.resize(size(px(800.), px(780.)))?;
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
