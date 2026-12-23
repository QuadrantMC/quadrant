use anyhow::Result;
use gpui::{px, size};

use super::{Camera, NETWORK_SETTLE, SETTLE, Stage, mods::open_first_result, samples};
use crate::{pages::search::logic::ContentType, route::Route};

/// The pictures in `../Screenshots`, which the README, the store listings and
/// the website show. `scripts/store-screenshots.sh` makes their sandbox. The
/// search results are the providers' live ones.
pub async fn published(stage: &Stage, camera: &Camera) -> Result<()> {
    // 1316x722 inside the 20 pixels of shadow on each side.
    stage.resize(size(px(1356.), px(762.)))?;
    stage.settle_layout().await?;

    stage.sign_in()?;
    stage.modpacks(|page, _, cx| page.preview_synced(samples::store_synced(), cx))?;
    camera.take(stage, "1.png").await?;

    stage.settle_search().await?;
    stage.search(|page, window, cx| page.select_content(ContentType::Shaders, window, cx))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "2.png").await?;

    stage.show(Route::InstalledContent)?;
    stage.timer(SETTLE).await;
    stage.installed_content(|page, _, cx| page.preview_selection(cx))?;
    camera.take(stage, "3.png").await?;

    stage.search(|page, window, cx| {
        page.select_content(ContentType::Mods, window, cx);
        page.pick_target(Some(samples::STORE_PACK.into()), window, cx);
        page.set_query("Just Enough Items", window, cx);
    })?;
    stage.settle_search().await?;
    open_first_result(stage)?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "4.png").await
}
