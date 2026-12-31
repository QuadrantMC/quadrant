//! Search, a mod's install page, Current modpack and Installed content. The
//! mods come from the live Modrinth API. Nothing here installs: a download
//! would also land in the host's shared download cache, outside the sandbox.

use anyhow::{Context as _, Result};
use gpui::{px, size};
use quadrant_core::models::{InstalledMod, ModSource};

use super::{
    Camera, NETWORK_SETTLE, Stage,
    samples::{ALPHA_PACK, missing_files},
};
use crate::{
    backend::Backend,
    harness::stage::BETA_PACK,
    local_packs::LocalPacks,
    pages::{OpenedFrom, mod_install::missing, search::logic::ContentType},
    route::Route,
};

/// Shows what Search finds for `query` among the `content` that suits the
/// applied pack, with no install page open.
pub async fn search_for(stage: &Stage, content: ContentType, query: &str) -> Result<()> {
    stage.settle_search().await?;
    stage.search(|page, window, cx| {
        page.back(cx);
        page.select_content(ContentType::Mods, window, cx);
        page.pick_target(Some(ALPHA_PACK.into()), window, cx);
        // Picking the content, even the same again, drops the pack's loader.
        if content != ContentType::Mods {
            page.select_content(content, window, cx);
        }
        page.set_query(query, window, cx);
    })?;
    stage.settle_search().await
}

pub async fn search_resource_packs(stage: &Stage) -> Result<()> {
    search_for(stage, ContentType::ResourcePacks, "fresh animations").await
}

/// Opens the install page of the first result.
pub fn open_first_result(stage: &Stage) -> Result<()> {
    stage.search(|page, window, cx| {
        let first = page.answer(cx).and_then(|results| results.first());
        let first = first.context("the search found nothing")?.clone();
        page.open_details(first, OpenedFrom::Link { file_id: None }, window, cx);
        Ok(())
    })?
}

/// Puts an old Mod Menu in the applied pack's manifest, if it isn't there: the
/// update check has something to offer and a search finds an installed mod.
async fn register_old_mod(stage: &Stage) -> Result<()> {
    const MOD_MENU: &str = "mOgUt4GM";
    let registered = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            let modpacks = host.get_modpacks(false).await?;
            let mut mods = modpacks
                .iter()
                .filter(|modpack| modpack.name == ALPHA_PACK)
                .flat_map(|modpack| &modpack.mods);
            if mods.any(|installed| installed.id == MOD_MENU) {
                return Ok(());
            }
            let old = InstalledMod::minimal(
                MOD_MENU.into(),
                ModSource::Modrinth,
                "https://cdn.modrinth.com/data/mOgUt4GM/versions/xhN1IvHi/modmenu-11.0.1.jar"
                    .into(),
            );
            host.register_mod(old, ALPHA_PACK.into()).await
        })
    })?;
    registered.await?;
    stage.update(|_, cx| LocalPacks::changed(cx))
}

/// The Update button of Current modpack.
fn toggle_updates(stage: &Stage) -> Result<()> {
    stage.current_modpack(|page, _, cx| {
        if let Some(view) = page.view() {
            view.update(cx, |view, cx| view.toggle_updates(cx));
        }
    })
}

pub async fn pages(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.settle_search().await?;
    stage.search(|page, window, cx| page.select_content(ContentType::Shaders, window, cx))?;
    stage.settle_search().await?;
    camera.take(stage, "mods/search-shaders.png").await?;

    search_for(stage, ContentType::Mods, "iris").await?;
    camera.take(stage, "mods/search-into-modpack.png").await?;
    stage.search(|page, _, cx| page.set_filters_open(false, cx))?;
    camera
        .take(stage, "mods/search-filters-collapsed.png")
        .await?;
    stage.search(|page, _, cx| page.set_filters_open(true, cx))?;

    open_first_result(stage)?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "mods/mod-install.png").await?;
    stage.search(|page, _, cx| page.show_files(cx))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "mods/mod-install-files.png").await?;

    register_old_mod(stage).await?;
    stage.show(Route::CurrentModpack)?;
    camera.take(stage, "mods/current-modpack.png").await?;
    toggle_updates(stage)?;
    stage.timer(NETWORK_SETTLE).await;
    camera
        .take(stage, "mods/current-modpack-updates.png")
        .await?;
    stage.current_modpack(|page, window, cx| {
        if let Some(view) = page.view() {
            view.update(cx, |view, cx| view.ask_update_all(window, cx));
        }
    })?;
    camera.take(stage, "mods/update-all.png").await?;
    stage.close_dialogs().await?;
    toggle_updates(stage)
}

/// Search for modpacks, the page of one, and the dialog for what an imported
/// modpack misses.
pub async fn packs(stage: &Stage, camera: &Camera) -> Result<()> {
    search_for(stage, ContentType::Modpacks, "fabulously optimized").await?;
    camera.take(stage, "packs/search.png").await?;
    open_first_result(stage)?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "packs/install.png").await?;
    stage.update(|window, cx| missing::open(ALPHA_PACK.into(), missing_files(), window, cx))?;
    camera.take(stage, "packs/missing.png").await?;
    stage.close_dialogs().await
}

/// Search with an installed result, an install page, a modpack's Details and
/// Current modpack at a narrow, a middling and a wide window.
pub async fn widths(stage: &Stage, camera: &Camera) -> Result<()> {
    register_old_mod(stage).await?;
    search_for(stage, ContentType::Mods, "mod menu").await?;
    for width in [900., 1400., 2200.] {
        let name = |page| format!("widths/{page}-{width}.png");
        stage.resize(size(px(width), px(1000.)))?;
        stage.search(|page, _, cx| page.back(cx))?;
        stage.settle_layout().await?;
        camera.take(stage, &name("search")).await?;
        open_first_result(stage)?;
        stage.timer(NETWORK_SETTLE).await;
        camera.take(stage, &name("mod-install")).await?;
        stage.open_details(ALPHA_PACK)?;
        camera.take(stage, &name("details")).await?;
        stage.modpacks(|page, _, cx| page.back(cx))?;
        stage.show(Route::CurrentModpack)?;
        camera.take(stage, &name("current-modpack")).await?;
    }
    Ok(())
}

/// One card at work leaves every other card, and the card's other buttons, as
/// they were.
pub async fn busy(stage: &Stage, camera: &Camera) -> Result<()> {
    register_old_mod(stage).await?;
    search_for(stage, ContentType::Mods, "mod menu").await?;
    stage.search(|page, _, cx| page.preview_installing(Some(42), cx))?;
    stage.settle_layout().await?;
    camera.take(stage, "search-installing.png").await?;
    stage.search(|page, _, cx| page.preview_installing(None, cx))?;

    stage.modpacks(|page, _, cx| page.preview_exporting(Some(BETA_PACK), cx))?;
    camera.take(stage, "modpacks-exporting.png").await?;
    stage.modpacks(|page, _, cx| page.preview_exporting(None, cx))
}

/// The "Install to" picker, on Search and on a pack's install page.
pub async fn install_to(stage: &Stage, camera: &Camera) -> Result<()> {
    search_resource_packs(stage).await?;
    camera.take(stage, "prism/search-install-to.png").await?;
    open_first_result(stage)?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "prism/mod-install-install-to.png").await
}

pub async fn installed_content(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::InstalledContent)?;
    camera.take(stage, "installed-content.png").await?;
    stage.installed_content(|page, _, cx| page.preview_selection(cx))?;
    stage.resize_height(1300.)?;
    camera.take(stage, "installed-content-open.png").await
}
