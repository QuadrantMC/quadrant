use anyhow::{Result, ensure};
use gpui::{Pixels, Point, point, px};

use super::{
    Camera, Stage,
    mods::{open_first_result, search_resource_packs},
    samples::ALPHA_PACK,
};
use crate::route::Route;

/// Inside the second Search result card in a 1150px wide window with the
/// filters open, on its description. That result is Modrinth's; the first is
/// CurseForge's, where a mod that forbids downloads by other apps won't open.
const SECOND_RESULT: Point<Pixels> = point(px(560.), px(555.));

/// Frames from the page transitions: a page entering as it opens, part way
/// in, and at rest; a pack's Details crossfading in over the list and back;
/// and a mod's install page entering from Search and Search entering again
/// on the way back. The hidden window draws only when asked, so a
/// transition starts at the first frame after the change; the "mid" frame
/// is the one drawn right after it, a draw's time into the transition.
pub async fn transitions(stage: &Stage, camera: &Camera) -> Result<()> {
    let open = |route| move |stage: &Stage| stage.show(route);
    camera
        .transition(stage, "motion/settings-enter", open(Route::Settings))
        .await?;
    stage.show(Route::Modpacks)?;
    camera.take(stage, "motion/apply-rest.png").await?;
    camera
        .transition(stage, "motion/settings-enter-again", open(Route::Settings))
        .await?;

    stage.show(Route::Modpacks)?;
    camera
        .take(stage, "motion/apply-before-details.png")
        .await?;
    camera
        .transition(stage, "motion/details-crossfade", |stage| {
            stage.open_details(ALPHA_PACK)
        })
        .await?;
    camera
        .transition(stage, "motion/details-back", |stage| {
            stage.modpacks(|page, _, cx| page.back(cx)).map(drop)
        })
        .await?;

    let results = |stage: &Stage| {
        ensure!(
            stage.search(|page, _, cx| page.back(cx))?,
            "no install page was open"
        );
        Ok(())
    };
    search_resource_packs(stage).await?;
    camera
        .take(stage, "motion/search-before-install.png")
        .await?;
    camera
        .transition(stage, "motion/install-enter", open_first_result)
        .await?;
    camera
        .transition(stage, "motion/install-back", results)
        .await?;

    // A result's install page growing out of its card on a double click,
    // then shrinking back into it over Search, which stays as it was.
    camera.take(stage, "motion/search-before-hero.png").await?;
    camera
        .timeline(
            stage,
            "motion/hero-open",
            |stage| stage.press(SECOND_RESULT, 2),
            &[30, 80, 160, 250, 400, 900],
        )
        .await?;
    camera
        .timeline(
            stage,
            "motion/hero-close",
            results,
            &[30, 90, 160, 210, 300, 800],
        )
        .await?;

    // The filters sidebar folding away and out again.
    for (open, name) in [
        (false, "motion/filters-close"),
        (true, "motion/filters-open"),
    ] {
        let fold = |stage: &Stage| stage.search(|page, _, cx| page.set_filters_open(open, cx));
        camera
            .timeline(stage, name, fold, &[40, 100, 180, 400])
            .await?;
    }

    // Mod cards flying in as Current modpack is shown again.
    stage.show(Route::Modpacks)?;
    camera.take(stage, "motion/apply-before-cards.png").await?;
    camera
        .timeline(
            stage,
            "motion/cards-enter",
            open(Route::CurrentModpack),
            &[40, 120, 240, 500, 1200],
        )
        .await?;

    // The spinner sliding in, then turning.
    let searching = |stage: &Stage| stage.search(|page, _, cx| page.preview_searching(cx));
    camera
        .timeline(stage, "motion/progress", searching, &[30, 70, 500, 1500])
        .await?;
    // Searches again, or Search would wait for an answer for good.
    stage.search(|page, window, cx| page.set_query("", window, cx))
}
