//! What the app does with itself while games run that it started (feature
//! `launcher`): it stays, waits in the tray, or quits, as the user chose, and
//! asks before it quits otherwise. Of a game that another process started it
//! has nothing to lose.

use std::collections::HashSet;

use gpui::{App, Global, InteractiveElement as _, ParentElement as _, Styled as _, Window};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    events::{InstanceChange, InstanceEvent},
    models::WhilePlaying,
};
use quadrant_host::launcher::AppMeanwhile;

use crate::{
    backend::Backend,
    dialog::Ask,
    i18n::t,
    instances::{Instances, Op},
    log_window,
    ops::InFlight,
    play_together, taskbar,
    theme::Tone,
    tray, widgets,
};

#[derive(Default)]
struct Games {
    running: HashSet<String>,
    /// The window waits in the tray for their end.
    waits_in_tray: bool,
    /// The app quits after the last one, unless the window is shown again.
    quits_after: bool,
    /// The question before quitting is open.
    asks: bool,
}

impl Global for Games {}

/// Whether this is the Flatpak. Each of its starts has process numbers of its
/// own, so the next Quadrant can't find a game that this one started.
pub fn is_flatpak() -> bool {
    std::path::Path::new("/.flatpak-info").exists()
}

/// Follows what the host told of an instance.
pub fn heard(event: &InstanceEvent, cx: &mut App) {
    match &event.change {
        InstanceChange::Started(_) => started(event.instance.clone(), cx),
        InstanceChange::Ended(_) => ended(&event.instance, cx),
        _ => {}
    }
}

fn started(id: String, cx: &mut App) {
    cx.default_global::<Games>().running.insert(id.clone());
    let task = Backend::global(cx).run(cx, {
        let id = id.clone();
        |host| async move { host.launcher().while_playing(&id) }
    });
    cx.spawn(async move |cx| {
        let wanted = match task.await {
            Ok(wanted) => wanted,
            Err(error) => return log::warn!("Doing nothing for the game of {id:?}: {error:#}"),
        };
        cx.update(|cx| {
            if cx.global::<Games>().running.contains(&id) {
                make_room(id, wanted, cx);
            }
        });
    })
    .detach();
}

fn make_room(id: String, wanted: AppMeanwhile, cx: &mut App) {
    if Instances::global(cx).read(cx).search_in(&id).is_some() {
        // The app has something to ask once it ends.
        if matches!(wanted.app, WhilePlaying::Tray | WhilePlaying::Quit) {
            wait_in_tray(cx);
        }
        return;
    }
    if wanted.open_log {
        log_window::open(id.clone(), cx);
    }
    match with_what_would_end(&id, wanted.app, cx) {
        WhilePlaying::Stay => {}
        WhilePlaying::Tray => wait_in_tray(cx),
        WhilePlaying::Quit if is_flatpak() => {}
        WhilePlaying::Quit => {
            if cx.global::<Games>().running.len() == 1 {
                quit_unless_busy(&id, cx);
            } else {
                log::info!("Not quitting for the game, since another runs");
            }
        }
    }
}

/// Quits for the game of the instance `id`, unless something else goes on. Its
/// own start may only just end.
fn quit_unless_busy(id: &str, cx: &mut App) {
    let is_other = |op: &Op| !matches!(op, Op::Play { id: played, .. } if *played == id);
    if taskbar::is_busy(cx) || InFlight::<Op>::is_any(cx, is_other) {
        log::info!("Not quitting for the game, since something else goes on");
    } else {
        cx.quit();
    }
}

/// What the app does for a game whose log may have a window, or whose world may
/// be one with others. Both would close if the app quit.
fn with_what_would_end(id: &str, wanted: WhilePlaying, cx: &App) -> WhilePlaying {
    let would_end = || log_window::is_open(id, cx) || play_together::is_under_way(cx);
    match wanted {
        WhilePlaying::Quit if would_end() => WhilePlaying::Tray,
        wanted => wanted,
    }
}

fn wait_in_tray(cx: &mut App) {
    if tray::hide_window(cx) {
        cx.global_mut::<Games>().waits_in_tray = true;
    }
}

fn ended(id: &str, cx: &mut App) {
    let games = cx.default_global::<Games>();
    if !games.running.remove(id) || !games.running.is_empty() {
        return;
    }
    if std::mem::take(&mut games.quits_after) {
        quit_unless_busy(id, cx);
    } else if std::mem::take(&mut games.waits_in_tray) {
        tray::show_window(cx);
    }
}

/// The window is back without waiting for a game's end.
pub fn window_shown(cx: &mut App) {
    if cx.has_global::<Games>() {
        let games = cx.global_mut::<Games>();
        games.waits_in_tray = false;
        games.quits_after = false;
    }
}

/// Whether quitting now loses something of a game.
pub fn has_games(cx: &App) -> bool {
    cx.try_global::<Games>()
        .is_some_and(|games| !games.running.is_empty())
}

/// Says what is lost by quitting while a game runs, and offers to wait.
pub fn ask_before_quitting(window: &mut Window, cx: &mut App) {
    let games = cx.default_global::<Games>();
    if std::mem::replace(&mut games.asks, true) {
        return;
    }
    let body = |_: &mut Window, cx: &mut App| {
        let after =
            widgets::pill_button("quit-after", Tone::Positive, t("quitAfterGame"), None, cx)
                .debug_selector(|| "quit-after".into())
                .on_click(|_, window, cx| {
                    let games = cx.global_mut::<Games>();
                    games.asks = false;
                    // The game can have ended while this was asked.
                    if games.running.is_empty() {
                        return cx.quit();
                    }
                    games.quits_after = true;
                    window.close_dialog(cx);
                    tray::hide_window(cx);
                });
        v_flex()
            .gap_4()
            .child(t("quitWhilePlayingText"))
            .children(is_flatpak().then(|| t("quitWhilePlayingFlatpak")))
            .child(h_flex().child(after))
    };
    Ask::destructive(t("quitWhilePlayingTitle"), t("quitNow"))
        .on_cancel(|_, cx| cx.global_mut::<Games>().asks = false)
        .open(body, |_, cx| cx.quit(), window, cx);
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use gpui::{Empty, Modifiers, TestAppContext, VisualTestContext};
    use quadrant_core::{
        events::{GameEnd, HostEvent, PlayingAs, RunningGame},
        launcher::{instance::NewInstance, options::InstanceOptions},
    };

    use super::*;
    use crate::{events, test_app};

    fn tell(change: InstanceChange, cx: &mut VisualTestContext) {
        let instance = "isles".to_string();
        events::report(HostEvent::Instance(InstanceEvent { instance, change }), cx);
    }

    fn start(cx: &mut VisualTestContext) {
        let game = RunningGame {
            started: Utc::now(),
            player: PlayingAs::Demo,
            minecraft_version: "1.21.1".to_string(),
            loader: None,
            java: 21,
        };
        tell(InstanceChange::Started(game), cx);
    }

    fn end(cx: &mut VisualTestContext) {
        let end = GameEnd {
            exit_code: Some(0),
            stopped: false,
            crash_report: None,
            seconds_played: 1,
        };
        tell(InstanceChange::Ended(end), cx);
    }

    fn click(button: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(button).expect(button).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    fn open(dir: &std::path::Path, cx: &mut TestAppContext) -> VisualTestContext {
        let (_, mut cx) = test_app::open_showing(&["launcher"], dir, cx, |_, _| Empty);
        cx.update(|window, _| window.activate_window());
        cx
    }

    #[gpui::test]
    fn quitting_asks_only_while_a_game_runs_that_this_app_started(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = open(dir.path(), cx);
        assert!(!cx.update(|_, cx| has_games(cx)));
        // One that another process started ends.
        end(&mut cx);
        start(&mut cx);
        assert!(cx.update(|_, cx| has_games(cx)));

        // Closing the window is quitting where there is no tray.
        cx.update(tray::close);
        cx.run_until_parked();
        assert!(cx.debug_bounds("quit-after").is_some());
        click("cancel", &mut cx);
        assert!(cx.debug_bounds("quit-after").is_none());

        cx.update(tray::close);
        cx.run_until_parked();
        click("quit-after", &mut cx);
        assert!(cx.update(|_, cx| cx.global::<Games>().quits_after));
        end(&mut cx);
        assert!(!cx.update(|_, cx| has_games(cx)));
        assert!(!cx.update(|_, cx| cx.global::<Games>().quits_after));
    }

    #[gpui::test]
    fn quitting_after_the_game_is_taken_back_or_at_once(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = open(dir.path(), cx);
        let quits_after = |cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|_, cx| cx.global::<Games>().quits_after)
        };
        // The user came back to the app before the game ended.
        start(&mut cx);
        cx.update(tray::close);
        cx.run_until_parked();
        click("quit-after", &mut cx);
        assert!(quits_after(&mut cx));
        cx.update(|_, cx| window_shown(cx));
        assert!(!quits_after(&mut cx));

        // The game ends before the answer, so no later one is waited for.
        cx.update(tray::close);
        cx.run_until_parked();
        end(&mut cx);
        click("quit-after", &mut cx);
        assert!(!quits_after(&mut cx));
    }

    #[gpui::test]
    fn an_instances_own_choice_comes_before_the_settings(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = open(dir.path(), cx);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let new = NewInstance {
            name: "isles".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: None,
            options: InstanceOptions {
                while_playing: Some(WhilePlaying::Quit),
                ..Default::default()
            },
        };
        let instance = host.launcher().create(new).unwrap();
        host.set_config_value("launcherOpenLog", true.into())
            .unwrap();
        let wanted = host.launcher().while_playing(instance.id()).unwrap();
        let expected = AppMeanwhile {
            app: WhilePlaying::Quit,
            open_log: true,
        };
        assert_eq!(wanted, expected);
    }

    #[gpui::test]
    fn the_app_stays_for_a_log_that_has_a_window(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = open(dir.path(), cx);
        let meanwhile = |wanted, cx: &mut VisualTestContext| {
            cx.run_until_parked();
            cx.update(|_, cx| with_what_would_end("isles", wanted, cx))
        };
        let quit = WhilePlaying::Quit;
        assert_eq!(meanwhile(quit, &mut cx), WhilePlaying::Quit);
        cx.update(|_, cx| log_window::open("another".into(), cx));
        assert_eq!(meanwhile(quit, &mut cx), WhilePlaying::Quit);
        cx.update(|_, cx| log_window::open("isles".into(), cx));
        assert_eq!(meanwhile(quit, &mut cx), WhilePlaying::Tray);
        assert_eq!(meanwhile(WhilePlaying::Stay, &mut cx), WhilePlaying::Stay);
    }

    /// The tunnel into the world ends with the app.
    #[gpui::test]
    fn the_app_stays_for_a_world_with_others(cx: &mut TestAppContext) {
        use quadrant_core::error::ErrorCode;
        use quadrant_host::play_together::{hosting::HostStep, joining::JoinStep};

        use crate::{play_together::Together, social::samples};

        let dir = tempfile::tempdir().unwrap();
        let mut cx = open(dir.path(), cx);
        let over = ErrorCode::PlayOver;
        let playing = JoinStep::Playing {
            instance: "isles".into(),
        };
        let open = HostStep::Open(samples::open_session());
        for (hosting, joining, expected) in [
            (None, Some(playing), WhilePlaying::Tray),
            (Some(open), None, WhilePlaying::Tray),
            (
                Some(HostStep::Ended(over)),
                Some(JoinStep::Ended(over)),
                WhilePlaying::Quit,
            ),
        ] {
            let meanwhile = cx.update(|_, cx| {
                let hosting = hosting.map(|step| samples::hosting("isles", step));
                let joining = joining.map(samples::joining);
                Together::global(cx).update(cx, |this, cx| {
                    this.preview(Vec::new(), hosting, joining, cx);
                });
                with_what_would_end("isles", WhilePlaying::Quit, cx)
            });
            assert_eq!(meanwhile, expected);
        }
    }
}
