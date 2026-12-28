use std::time::Duration;

use anyhow::{Result, ensure};
use gpui::{Pixels, Point, point, px};
use gpui_component::ActiveTheme as _;

use super::{
    Camera, Stage,
    actions::CORNER,
    mods::{open_first_result, search_resource_packs},
    samples::ALPHA_PACK,
};
use crate::{
    color_theme::ThemeId,
    prefs::Prefs,
    route::Route,
    theme::{self, Look, Motion},
};

/// Inside the second Search result card in a 1150px wide window with the
/// filters open, on its description. That result is Modrinth's; the first is
/// CurseForge's, where a mod that forbids downloads by other apps won't open.
const SECOND_RESULT: Point<Pixels> = point(px(560.), px(555.));

/// The Apply button of the second modpack, in a window of the usual size.
const APPLY: Point<Pixels> = point(px(947.), px(525.));

/// The Apply button in the default theme and in one with a bevel: its row and
/// it as the pointer comes, held down, and as the pointer leaves, which starts
/// nothing. Slowed down, or a picture would take longer than all of it.
pub async fn buttons(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    for theme in ["quadrant", "launcher"] {
        let prefs = Prefs {
            color_theme: ThemeId::new(theme),
            ..base.clone()
        };
        stage.update(|_, cx| {
            prefs.apply(cx);
            let motion = Motion {
                hover: Duration::from_secs(4),
                ..theme::look().motion
            };
            let look = Look {
                motion,
                ..*theme::look()
            };
            theme::set_look(look, cx.theme().mode, cx);
        })?;
        camera
            .take(stage, &format!("buttons/{theme}-rest.png"))
            .await?;
        let name = |what: &str| format!("buttons/{theme}-{what}");
        let come = |stage: &Stage| stage.point(APPLY);
        camera
            .timeline(stage, &name("come"), come, &[1000, 5000])
            .await?;
        let press = |stage: &Stage| stage.button_down(APPLY, 1);
        camera
            .timeline(stage, &name("press"), press, &[600, 3000])
            .await?;
        let leave = |stage: &Stage| {
            stage.park_pointer()?;
            stage.button_up(CORNER, 1)
        };
        camera
            .timeline(stage, &name("leave"), leave, &[1200, 7000])
            .await?;
    }
    stage.update(|_, cx| base.apply(cx))
}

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
