use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use gpui::{Pixels, Point, point, px};
use gpui_component::ActiveTheme as _;
use quadrant_core::events::HostEvent;

use super::{
    Camera, NETWORK_SETTLE, Stage,
    actions::CORNER,
    mods::{open_first_result, search_for, search_resource_packs},
    samples::{self, ALPHA_PACK},
    title_bar::parts,
};
use crate::{
    backend::Backend,
    color_theme::ThemeId,
    events::HostEvents,
    harness::stage::BETA_PACK,
    local_packs::LocalPacks,
    notifications::Notifications,
    pages::search::logic::ContentType,
    prefs::Prefs,
    route::Route,
    snackbar::{self, Snack, Snackbar, SnackbarKind},
    theme::{self, Background, Look, Motion},
};

/// Inside the second Search result card in a 1150px wide window with the
/// filters open, on its description. That result is Modrinth's; the first is
/// CurseForge's, where a mod that forbids downloads by other apps won't open.
const SECOND_RESULT: Point<Pixels> = point(px(560.), px(555.));

/// The same in the first card, where the site it comes from doesn't matter.
const FIRST_RESULT: Point<Pixels> = point(px(560.), px(410.));

/// The Apply button of the second modpack, in a window of the usual size.
const APPLY: Point<Pixels> = point(px(947.), px(525.));

/// The heading of the first game of Resource packs and shaders, which folds it.
const FIRST_GAME: Point<Pixels> = point(px(256.), px(244.));

/// The Apply button in the default theme and in one with a bevel: its row and
/// it as the pointer comes, held down, and as the pointer leaves, which starts
/// nothing. Slowed down, or a picture would take longer than all of it.
pub async fn buttons(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    for theme in ["quadrant", "launcher"] {
        slowed_down(stage, theme, &base)?;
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

/// Shows `theme` with every kind of motion taking four seconds, so that a
/// picture takes a small share of it.
pub(super) fn slowed_down(stage: &Stage, theme: &str, base: &Prefs) -> Result<()> {
    let prefs = Prefs {
        color_theme: ThemeId::new(theme),
        ..base.clone()
    };
    let slow = Duration::from_secs(4);
    stage.update(|_, cx| {
        prefs.apply(cx);
        let motion = Motion {
            hover: slow,
            glide: slow,
            enter: slow,
            leave: slow,
            ..theme::look().motion
        };
        let look = Look {
            motion,
            ..*theme::look()
        };
        theme::set_look(look, cx.theme().mode, cx);
    })
}

/// In the default theme and in one that doesn't bounce, slowed down: a
/// snackbar coming, another taking its place, and that one leaving; the
/// notifications panel dropping, turned back midway and closing; and the bell
/// ringing.
pub async fn panels(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    stage.sign_in()?;
    let bell = parts("controls").first().context("no bell")?.center();
    for theme in ["quadrant", "launcher"] {
        slowed_down(stage, theme, &base)?;
        let name = |what: &str| format!("panels/{theme}-{what}");
        let show = |kind, text: &'static str| {
            let snack = Snack {
                kind,
                message: text.into(),
                timeout: Duration::from_secs(60),
                remember: true,
            };
            move |stage: &Stage| stage.update(|_, cx| snackbar::present(cx, snack))
        };
        let first = show(SnackbarKind::Success, "Modpack applied");
        camera
            .timeline(stage, &name("snackbar-come"), first, &[400, 1200, 5000])
            .await?;
        let second = show(SnackbarKind::Error, "Couldn't delete the modpack");
        camera
            .timeline(stage, &name("snackbar-next"), second, &[400, 1000, 5000])
            .await?;
        let hide = |stage: &Stage| {
            stage.update(|_, cx| snackbar::view(cx).update(cx, Snackbar::preview_gone))
        };
        camera
            .timeline(stage, &name("snackbar-leave"), hide, &[600, 1500, 5000])
            .await?;

        let ring = |stage: &Stage| {
            let event = HostEvent::NotificationsChanged(samples::notifications());
            stage.update(|_, cx| HostEvents::global(cx).update(cx, |_, cx| cx.emit(event)))
        };
        camera
            .timeline(stage, &name("bell"), ring, &[500, 1700, 9000])
            .await?;
        let press = |stage: &Stage| stage.press(bell, 1);
        let beside = |stage: &Stage| stage.press(point(px(400.), px(400.)), 1);
        camera
            .timeline(stage, &name("panel-open"), press, &[400, 900])
            .await?;
        camera
            .timeline(stage, &name("panel-turned"), beside, &[300])
            .await?;
        camera
            .timeline(stage, &name("panel-again"), press, &[400, 6000])
            .await?;
        camera
            .timeline(stage, &name("panel-close"), beside, &[400, 1000, 5000])
            .await?;
        stage.update(|_, cx| {
            Notifications::global(cx).update(cx, |this, cx| this.preview(vec![], vec![], cx))
        })?;
    }
    stage.sign_out()?;
    stage.update(|_, cx| base.apply(cx))
}

/// In the default theme and in one that doesn't bounce, slowed down: a page
/// coming from below and another from above as the rail's fill glides to it; a
/// modpack's Details growing out of its card, turned back midway and closing; the
/// sync panel and the packs of a game unfolding; and the modpack that was just
/// applied.
pub async fn pages(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let open = |route| move |stage: &Stage| stage.show(route);
    let details = |stage: &Stage| stage.open_details(BETA_PACK);
    let back = |stage: &Stage| stage.modpacks(|page, _, cx| page.back(cx)).map(drop);
    for theme in ["quadrant", "launcher"] {
        slowed_down(stage, theme, &base)?;
        let name = |what: &str| format!("pages/{theme}-{what}");
        let whole = [500, 1200, 5000];
        // Not Settings, which applies the theme again as it opens.
        camera
            .timeline(stage, &name("down"), open(Route::QuadrantId), &whole)
            .await?;
        let up = open(Route::InstalledContent);
        camera.timeline(stage, &name("up"), up, &whole).await?;
        let unfold = |stage: &Stage| stage.press(FIRST_GAME, 1);
        // They are unfolded at first.
        unfold(stage)?;
        camera
            .timeline(stage, &name("unfold"), unfold, &whole)
            .await?;

        stage.show(Route::Modpacks)?;
        camera.take(stage, &name("list-rest.png")).await?;
        camera
            .timeline(stage, &name("details"), details, &[500, 1000, 2000])
            .await?;
        camera
            .timeline(stage, &name("details-turned"), back, &[500])
            .await?;
        camera
            .timeline(stage, &name("details-again"), details, &[500, 5000])
            .await?;
        camera
            .timeline(stage, &name("details-back"), back, &whole)
            .await?;

        stage.sign_in()?;
        let synced = samples::synced();
        stage.modpacks(|page, _, cx| page.preview_synced(synced, cx))?;
        stage.open_details(ALPHA_PACK)?;
        camera.take(stage, &name("sync-rest.png")).await?;
        let sync = |stage: &Stage| stage.modpacks(|page, _, cx| page.toggle_sync_panel(cx));
        camera
            .timeline(stage, &name("sync-panel"), sync, &whole)
            .await?;
        back(stage)?;
        stage.sign_out()?;

        camera.take(stage, &name("applied-rest.png")).await?;
        for (modpack, what) in [(BETA_PACK, "applied"), (ALPHA_PACK, "applied-back")] {
            let applied = stage.update(|_, cx| {
                Backend::global(cx).run(cx, move |host| async move {
                    host.frontend_apply_modpack(modpack.into())
                })
            })?;
            applied.await?;
            let read = |stage: &Stage| stage.update(|_, cx| LocalPacks::changed(cx));
            camera.timeline(stage, &name(what), read, &whole).await?;
        }
    }
    stage.update(|_, cx| base.apply(cx))
}

/// In the default theme and in one that doesn't bounce, slowed down: an install
/// page growing out of its card, turned back midway, opened again before it is
/// gone and closing; the filters folding away and turned back; the results
/// coming in as Search is shown again, scrolled down; and those of another
/// search, whose icons are still to load.
pub async fn cards(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let press = |stage: &Stage| stage.press(SECOND_RESULT, 2);
    let back = |stage: &Stage| stage.search(|page, _, cx| page.back(cx)).map(drop);
    let filters =
        |open| move |stage: &Stage| stage.search(|page, _, cx| page.set_filters_open(open, cx));
    for (theme, query) in [("quadrant", "sodium"), ("launcher", "lithium")] {
        search_resource_packs(stage).await?;
        slowed_down(stage, theme, &base)?;
        let name = |what: &str| format!("cards/{theme}-{what}");
        camera.take(stage, &name("search-rest.png")).await?;
        camera
            .timeline(stage, &name("grow"), press, &[600, 1500])
            .await?;
        camera
            .timeline(stage, &name("turned"), back, &[400])
            .await?;
        camera
            .timeline(stage, &name("again"), press, &[600, 1500, 2500, 9000])
            .await?;
        camera
            .timeline(stage, &name("shrink"), back, &[300, 900, 1800, 6000])
            .await?;

        camera
            .timeline(stage, &name("fold"), filters(false), &[600, 1200])
            .await?;
        camera
            .timeline(stage, &name("unfold"), filters(true), &[600, 6000])
            .await?;

        stage.wheel(-450.)?;
        camera.take(stage, &name("scrolled-rest.png")).await?;
        stage.show(Route::Modpacks)?;
        let shown = |stage: &Stage| stage.show(Route::Search);
        camera
            .timeline(stage, &name("shown"), shown, &[900, 1700, 2600, 12000])
            .await?;
        let search =
            |stage: &Stage| stage.search(|page, window, cx| page.set_query(query, window, cx));
        camera
            .timeline(
                stage,
                &name("found"),
                search,
                &[1000, 1800, 2600, 3400, 15000],
            )
            .await?;
    }
    stage.update(|_, cx| base.apply(cx))
}

/// Slowed down, where nothing opaque is between two pages, because the desktop
/// shows through the window: a mod's page growing out of its result, that of its
/// dependency out of its card there, and both on their way back.
pub async fn see_through(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    search_for(stage, ContentType::Mods, "mod menu").await?;
    slowed_down(stage, "quadrant", &base)?;
    stage.update(|_, cx| {
        let look = theme::look();
        let background = Background {
            opacity: 0.75,
            ..look.background
        };
        let look = Look {
            background,
            ..*look
        };
        theme::set_look(look, cx.theme().mode, cx);
    })?;
    // The results come in anew, slowly too.
    stage.timer(NETWORK_SETTLE).await;
    let press = |stage: &Stage| stage.press(FIRST_RESULT, 2);
    let dependency = |stage: &Stage| {
        let opened = stage.search(|page, _, cx| page.open_first_dependency(cx))?;
        ensure!(opened, "the mod needs no other");
        Ok(())
    };
    let back = |stage: &Stage| stage.search(|page, _, cx| page.back(cx)).map(drop);
    let whole = [300, 700, 1100, 1500, 2500];
    camera.timeline(stage, "glass/grow", press, &whole).await?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "glass/rest.png").await?;
    camera
        .timeline(stage, "glass/over", dependency, &whole)
        .await?;
    stage.timer(NETWORK_SETTLE).await;
    camera
        .timeline(stage, "glass/over-back", back, &whole)
        .await?;
    stage.timer(NETWORK_SETTLE).await;
    camera.timeline(stage, "glass/back", back, &whole).await?;
    stage.update(|_, cx| base.apply(cx))
}

/// Frames from the page transitions: a page entering as it opens, part way
/// in, and at rest; a pack's Details coming in over the list and back;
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
        .transition(stage, "motion/details-enter", |stage| {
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
