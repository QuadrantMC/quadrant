//! Asks somebody with a Minecraft account, once, whether they want to only play
//! in Quadrant, and then which games of the other launchers to bring along
//! (feature `launcher`).

use std::time::Duration;

use gpui::{App, Global, Window};
use gpui_component::WindowExt as _;
use quadrant_core::settings::{LAUNCHER_ONLY, LAUNCHER_ONLY_OFFERED};

use crate::{
    app::{self, QuadrantApp},
    backend::Backend,
    dialog::{Ask, text},
    i18n::{describe, t},
    instances::Players,
    launcher,
    pages::offer_games,
    route::Route,
    snackbar::{self, Action, SnackbarKind},
};

/// How long to wait for another dialog, such as the one that connected the
/// account.
const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// Whether the question waits for its turn, or was asked in this run.
#[derive(Default)]
struct Offer {
    is_taken: bool,
}

impl Global for Offer {}

/// Asks in every window of the app that is opened from here on.
pub fn install(cx: &mut App) {
    cx.observe_new::<QuadrantApp>(|_, window, cx| {
        if let Some(window) = window {
            window.defer(cx, follow);
        }
    })
    .detach();
}

/// Asks in `window` as soon as there is an account.
pub fn follow(window: &mut Window, cx: &mut App) {
    let players = Players::global(cx);
    window
        .observe(&players, cx, |_, window, cx| look(window, cx))
        .detach();
    look(window, cx);
}

fn is_due(cx: &mut App) -> bool {
    let players = Players::global(cx);
    let has_account = players.read(cx).all().iter().any(|each| !each.is_made_up);
    has_account && launcher::can_play(cx) && !launcher::is_only(cx)
}

fn look(window: &mut Window, cx: &mut App) {
    if cx.default_global::<Offer>().is_taken || !is_due(cx) {
        return;
    }
    cx.global_mut::<Offer>().is_taken = true;
    let read = Backend::global(cx).run(
        cx,
        |host| async move { host.setting(&LAUNCHER_ONLY_OFFERED) },
    );
    window
        .spawn(cx, async move |cx| {
            // If that can't be read, it is better not to ask a second time.
            if read.await.unwrap_or(true) {
                return;
            }
            loop {
                match cx.update(take_turn) {
                    Ok(Turn::Asked) => return,
                    Ok(Turn::Wait) => cx.background_executor().timer(LOOK_AGAIN).await,
                    Ok(Turn::Over) | Err(_) => break,
                }
            }
            // The next account or window may ask.
            let _ = cx.update_global(|offer: &mut Offer, _, _| offer.is_taken = false);
        })
        .detach();
}

enum Turn {
    Asked,
    /// Another dialog is open.
    Wait,
    /// The account or the launcher is gone.
    Over,
}

fn take_turn(window: &mut Window, cx: &mut App) -> Turn {
    if !is_due(cx) {
        Turn::Over
    } else if window.has_active_dialog(cx) {
        Turn::Wait
    } else {
        ask(window, cx);
        Turn::Asked
    }
}

pub fn ask(window: &mut Window, cx: &mut App) {
    Backend::global(cx).save(cx, "remember the question", |values| {
        LAUNCHER_ONLY_OFFERED.write(values, true);
    });
    Ask::new(t("launcherOnlyOffer"), t("launcherOnlyAccept"))
        .of_launcher()
        .open(text(t("launcherOnlyOfferText")), turn_on, window, cx);
}

fn turn_on(window: &mut Window, cx: &mut App) {
    let backend = Backend::global(cx);
    let change = backend.change_settings(cx, |values| LAUNCHER_ONLY.write(values, true));
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = change.await {
                let _ = cx.update(|_, cx| {
                    snackbar::show(cx, SnackbarKind::Error, describe(error));
                });
                return;
            }
            let games = cx.update(|_, cx| {
                Backend::global(cx).run(cx, |host| async move { host.launcher().other_games() })
            });
            let Ok(games) = games else { return };
            match games.await {
                Ok(games) => {
                    let _ = cx.update(|window, cx| offer_games(games, started, window, cx));
                }
                // The settings have the import too, and say what is wrong.
                Err(error) => log::warn!("Couldn't list the other launchers' games: {error:#}"),
            }
        })
        .detach();
}

/// Says where the import can be followed and given up.
fn started(_: &mut Window, cx: &mut App) {
    let show = Action::new("settings", |window, cx| {
        app::go_to(Route::Settings, window, cx);
    });
    let text = t("gamesImportStarted");
    snackbar::offer(cx, SnackbarKind::Neutral, text, vec![show]);
}
