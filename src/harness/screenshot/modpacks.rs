use std::path::Path;

use anyhow::Result;

use super::{Camera, Stage, WINDOW, samples::ALPHA_PACK};
use crate::{backend::Backend, harness::stage::BETA_PACK, local_packs::LocalPacks, route::Route};
use gpui::{px, size};
use quadrant_core::settings;

/// The list with its menus and dialogs, and a pack's Details. Nothing is
/// applied.
pub async fn list(stage: &Stage, camera: &Camera) -> Result<()> {
    camera.take(stage, "modpacks.png").await?;

    // Alpha Pack's Prism Launcher menu shows Modded linked and what applying
    // would switch Survival to; Beta Pack's shows a version and a loader
    // switch for both.
    for (modpack, name) in [
        (ALPHA_PACK, "prism/menu-linked.png"),
        (BETA_PACK, "prism/menu-switch.png"),
    ] {
        stage.modpacks(|page, _, cx| page.preview_prism_menu(Some(modpack), cx))?;
        // The popover places itself from the trigger's bounds of the frame
        // before.
        stage.draw()?;
        camera.take(stage, name).await?;
    }
    stage.modpacks(|page, _, cx| page.preview_prism_menu(None, cx))?;

    stage.modpacks(|page, window, cx| page.open_create_dialog(window, cx))?;
    camera.take(stage, "create-dialog.png").await?;
    stage.close_dialogs().await?;

    stage.on_modpack(ALPHA_PACK, |page, modpack, window, cx| {
        page.open_update_dialog(modpack, window, cx)
    })?;
    camera.take(stage, "update-dialog.png").await?;
    stage.close_dialogs().await?;

    stage.open_details(ALPHA_PACK)?;
    camera.take(stage, "details.png").await?;

    damaged(stage, camera).await?;

    stage.show(Route::CurrentModpack)?;
    let cleared = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move { host.clear_applied_modpack().await })
    })?;
    cleared.await?;
    stage.update(|_, cx| LocalPacks::changed(cx))?;
    camera.take(stage, "current-modpack-none.png").await?;
    let applied = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            host.frontend_apply_modpack(ALPHA_PACK.into())
        })
    })?;
    applied.await?;
    stage.update(|_, cx| LocalPacks::changed(cx))?;
    stage.show(Route::Modpacks)
}

/// The list and a pack's Details while neither pack's mods can be read.
async fn damaged(stage: &Stage, camera: &Camera) -> Result<()> {
    let folder = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            let mc_folder = settings::MC_FOLDER.read(&host.config_values()?);
            Ok(Path::new(&mc_folder).join("modpacks"))
        })
    })?;
    let folder = folder.await?;
    let manifests = [ALPHA_PACK, BETA_PACK].map(|name| folder.join(name).join("modConfigV2.json"));
    let whole = manifests.iter().map(std::fs::read);
    let whole = whole.collect::<Result<Vec<_>, _>>()?;
    for manifest in &manifests {
        std::fs::write(manifest, "{ \"name\": ")?;
    }
    stage.update(|_, cx| LocalPacks::changed(cx))?;
    camera.take(stage, "details-damaged.png").await?;
    stage.modpacks(|page, _, cx| page.back(cx))?;
    camera.take(stage, "modpacks-damaged.png").await?;
    for (manifest, whole) in manifests.iter().zip(whole) {
        std::fs::write(manifest, whole)?;
    }
    stage.update(|_, cx| LocalPacks::changed(cx))
}

/// A pack's Details: its header scrolls away with the mods, and back leaves
/// for the list.
pub async fn details(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.open_details(ALPHA_PACK)?;
    camera.take(stage, "details-top.png").await?;
    stage.wheel(-400.)?;
    camera.take(stage, "details-scrolled.png").await?;
    stage.modpacks(|page, _, cx| page.back(cx))?;
    camera.take(stage, "details-back.png").await
}

/// The applied pack's mods on Current modpack and in its Details, scrolled to
/// the end by one wheel event at a narrow, a middling and a wide window: the
/// last row is reachable however few rows were drawn before. On the large
/// sandbox the pack has 500 mods.
pub async fn reach(stage: &Stage, camera: &Camera) -> Result<()> {
    /// Far past either end of the list.
    const FAR: f32 = 1_000_000.;
    for width in [900., 1400., 2200.] {
        let take = |name: &str| camera.take_now(stage, &format!("reach/{name}.png"));
        stage.resize(size(px(width), px(1000.)))?;
        stage.show(Route::CurrentModpack)?;
        stage.settle_frames().await?;
        take(&format!("current-modpack-{width}-top"))?;
        stage.wheel(-FAR)?;
        stage.settle_frames().await?;
        take(&format!("current-modpack-{width}-end"))?;

        stage.open_details(ALPHA_PACK)?;
        stage.settle_frames().await?;
        stage.wheel(-FAR)?;
        stage.settle_frames().await?;
        take(&format!("details-{width}-end"))?;
        // Back up past every row to the header and its Cancel button.
        stage.wheel(FAR)?;
        stage.settle_frames().await?;
        take(&format!("details-{width}-top"))?;
        stage.modpacks(|page, _, cx| page.back(cx))?;
    }
    stage.resize(WINDOW)
}

/// Prism Launcher support turned off and on again while the Apply page is
/// away, as Settings does: showing the page again lists the Prism Launcher
/// instances again, so the "Applied to" line leaves and comes back without a
/// refresh.
pub async fn revalidate(stage: &Stage, camera: &Camera) -> Result<()> {
    for (on, name) in [
        (false, "revalidate/apply-prism-off.png"),
        (true, "revalidate/apply-prism-on.png"),
    ] {
        stage.show(Route::Settings)?;
        let saved = stage.update(|_, cx| {
            Backend::global(cx).run(cx, move |host| async move {
                host.change_settings(|values| settings::PRISM_LAUNCHER.write(values, on))
            })
        })?;
        saved.await?;
        stage.show(Route::Modpacks)?;
        camera.take(stage, name).await?;
    }
    Ok(())
}
