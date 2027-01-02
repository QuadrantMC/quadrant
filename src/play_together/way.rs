//! The question how to connect to those the user plays with. Whoever hasn't
//! answered it is asked before they let anybody into a world or go into one. The
//! game in some worlds can't go through Quadrant's server. For those there is
//! another question, which also comes to who said no to direct connections.

use std::{cell::Cell, rc::Rc, time::Duration};

use futures::future::{self, Either};

use gpui::{
    App, AppContext as _, ClickEvent, Context, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, prelude::FluentBuilder as _, relative, rems,
};
use gpui_component::{WindowExt as _, dialog::DialogId, h_flex, v_flex};
use quadrant_core::{account::play::JoinBy, error::ErrorCode, settings::PLAY_DIRECTLY};

use super::{Together, guest, host};
use crate::{
    backend::Backend,
    dialog::{self, About, Ask, Ready},
    i18n::{describe, t},
    pages::muted,
    theme, widgets,
};

/// Whom the user is about to play with.
#[derive(Clone, PartialEq, Eq)]
pub(super) enum Plays {
    WithGuests,
    InTheirWorld(JoinBy),
}

/// What comes after the question, with whether the user agreed to connect
/// directly for this world alone.
type Then = Box<dyn FnOnce(bool, &mut Window, &mut App)>;

/// The question that is being asked, of which there is one at a time.
#[derive(Default)]
pub(super) struct Question {
    /// Finds out whether it has to be asked, and which one.
    reading: Option<Task<()>>,
    dialog: Option<DialogId>,
    /// Whether the request that was sent may still lead to [`ask_directly`],
    /// each time once.
    pub(super) may_follow_host: bool,
    pub(super) may_follow_join: bool,
}

/// How long the server can take before it is shown that it is asked.
const SOON: Duration = Duration::from_millis(400);

/// Goes on with `then` once it is known how the user wants to connect, and never
/// if they cancel the question. Which one it is depends on whether the server
/// lets the game through its relay, so that is asked first.
pub(super) fn settle(
    plays: Plays,
    then: impl FnOnce(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    settle_with(plays, Box::new(then), window, cx);
}

fn settle_with(plays: Plays, then: Then, window: &mut Window, cx: &mut App) {
    let by = match &plays {
        Plays::WithGuests => None,
        Plays::InTheirWorld(by) => Some(by.clone()),
    };
    let mut looks = Backend::global(cx).run(cx, |host| async move {
        let values = host.config_values().unwrap_or_default();
        if values.contains_key(PLAY_DIRECTLY.key) {
            return Ok(None);
        }
        host.look_at_play(by.as_ref()).await.map(Some)
    });
    let reading = window.spawn(cx, async move |cx| {
        let soon = cx.background_executor().timer(SOON);
        let looked = match future::select(&mut looks, soon).await {
            Either::Left((looked, _)) => looked,
            Either::Right(_) => {
                let shows = plays.clone();
                let _ = cx.update(|window, cx| show_look(shows, None, window, cx));
                looks.await
            }
        };
        let _ = cx.update(|window, cx| {
            close(window, cx);
            match looked {
                Ok(None) => then(false, window, cx),
                Ok(Some(true)) => ask(plays, then, window, cx),
                Ok(Some(false)) => ask_directly_with(plays, then, window, cx),
                Err(error) => {
                    let failed = Failed {
                        may_work_again: ErrorCode::classify(&error)
                            .is_none_or(guest::may_work_again),
                        why: describe(error),
                        then: Cell::new(Some(then)),
                    };
                    show_look(plays, Some(failed), window, cx);
                }
            }
        });
    });
    close(window, cx);
    Together::global(cx).update(cx, |together, _| together.question.reading = Some(reading));
}

/// Closes the question or what is shown in its place.
fn close(window: &mut Window, cx: &mut App) {
    let together = Together::global(cx);
    let open = together.update(cx, |together, _| together.question.dialog.take());
    if let Some(open) = open {
        window.close_dialog_by_id(open, cx);
    }
}

/// Why the server didn't say which question to ask.
struct Failed {
    why: SharedString,
    may_work_again: bool,
    then: Cell<Option<Then>>,
}

/// Shows that the server is asked, or that it failed. Nothing was sent that
/// anybody hears of.
fn show_look(plays: Plays, failed: Option<Failed>, window: &mut Window, cx: &mut App) {
    let failed = Rc::new(failed);
    let (shown, over, ready) = (failed.clone(), failed.clone(), failed.clone());
    let is_over =
        move |failed: &Option<Failed>| failed.as_ref().is_some_and(|failed| !failed.may_work_again);
    let waits_for = match &plays {
        Plays::WithGuests => "hostOpening",
        Plays::InTheirWorld(_) => "guestFinding",
    };
    let confirm = if is_over(&failed) {
        "close"
    } else {
        "tryAgain"
    };
    let opened = Ask::new(t("playTogether"), t(confirm))
        .about(About::PlayingTogether)
        .stays()
        .over_when(move |_| is_over(&over))
        .on_cancel(|_, cx| {
            Together::global(cx).update(cx, |together, _| {
                together.question.reading = None;
                together.question.dialog = None;
            });
        })
        .open_form(
            move |_, _| match &*shown {
                Some(failed) => div()
                    .debug_selector(|| "look-failed".into())
                    .child(failed.why.clone()),
                None => host::waiting(t(waits_for)).debug_selector(|| "looks".into()),
            },
            move |_| match &*ready {
                Some(_) => Ready::Yes,
                None => Ready::No,
            },
            move |_, window, cx| {
                close(window, cx);
                if let Some(failed) = &*failed
                    && failed.may_work_again
                    && let Some(then) = failed.then.take()
                {
                    settle_with(plays.clone(), then, window, cx);
                }
            },
            window,
            cx,
        );
    Together::global(cx).update(cx, |together, _| together.question.dialog = opened);
}

fn ask(plays: Plays, then: Then, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| WayForm {
        plays,
        directly: None,
        start: cx.focus_handle().tab_stop(true).tab_index(0),
        scroll: ScrollHandle::default(),
    });
    let (shown, asked) = (form.clone(), form.clone());
    let then = Cell::new(Some(then));
    let opened = Ask::new(t("playWayTitle"), t("goOn"))
        .about(About::PlayingTogether)
        .stays()
        .wide()
        .open_form(
            move |_, _| shown.clone(),
            move |cx| match asked.read(cx).directly {
                Some(_) => Ready::Yes,
                None => Ready::No,
            },
            move |dialog, window, cx| {
                let (Some(directly), Some(then)) = (form.read(cx).directly, then.take()) else {
                    return;
                };
                window.close_dialog_by_id(dialog, cx);
                answer(directly, |window, cx| then(false, window, cx), window, cx);
            },
            window,
            cx,
        );
    Together::global(cx).update(cx, |together, _| together.question.dialog = opened);
}

/// Goes on only once the answer is kept, since that is where the host reads it.
/// What can't be kept counts as no.
fn answer(
    directly: bool,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let kept = Backend::global(cx).change_settings(cx, move |values| {
        PLAY_DIRECTLY.write(values, directly);
    });
    window
        .spawn(cx, async move |cx| {
            if let Err(error) = kept.await {
                log::warn!("Couldn't remember how to connect to friends: {error:#}");
            }
            let _ = cx.update(then);
        })
        .detach();
}

/// Asks whether to connect directly in a world that can't be played otherwise.
/// `then` gets a yes, and nothing happens without one. It is for this world
/// alone unless the user says that it is for always.
pub(super) fn ask_directly(
    plays: Plays,
    then: impl FnOnce(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    close(window, cx);
    ask_directly_with(plays, Box::new(then), window, cx);
}

fn ask_directly_with(plays: Plays, then: Then, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| DirectForm {
        plays,
        always: false,
        start: cx.focus_handle().tab_stop(true).tab_index(0),
        scroll: ScrollHandle::default(),
    });
    let shown = form.clone();
    let then = Cell::new(Some(then));
    let opened = Ask::new(t("playOnlyDirectTitle"), t("playOnlyDirectAgree"))
        .about(About::PlayingTogether)
        .stays()
        .wide()
        .open_form(
            move |_, _| shown.clone(),
            |_| Ready::Yes,
            move |dialog, window, cx| {
                let Some(then) = then.take() else { return };
                window.close_dialog_by_id(dialog, cx);
                match form.read(cx).always {
                    true => answer(true, |window, cx| then(true, window, cx), window, cx),
                    false => then(true, window, cx),
                }
            },
            window,
            cx,
        );
    Together::global(cx).update(cx, |together, _| together.question.dialog = opened);
}

/// What is shown before a world is opened, or joined with `by`, once the server
/// said whether its relay carries the game, or why it didn't say. Nothing comes
/// after it.
#[cfg(feature = "screenshot")]
pub fn preview(
    by: Option<JoinBy>,
    relayed: Result<bool, ErrorCode>,
    window: &mut Window,
    cx: &mut App,
) {
    let plays = by.map_or(Plays::WithGuests, Plays::InTheirWorld);
    let then: Then = Box::new(|_, _, _| {});
    match relayed {
        Ok(true) => ask(plays, then, window, cx),
        Ok(false) => ask_directly_with(plays, then, window, cx),
        Err(error) => {
            let failed = Failed {
                may_work_again: guest::may_work_again(error),
                why: describe(error.into()),
                then: Cell::new(Some(then)),
            };
            show_look(plays, Some(failed), window, cx);
        }
    }
}

struct DirectForm {
    plays: Plays,
    /// Whether the answer is kept for other worlds.
    always: bool,
    /// Where the dialog opens, so that a stray Enter doesn't agree.
    start: FocusHandle,
    scroll: ScrollHandle,
}

impl Render for DirectForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let why = match self.plays {
            Plays::WithGuests => "playOnlyDirectHost",
            Plays::InTheirWorld(_) => "playOnlyDirectGuest",
        };
        let label = t("playOnlyDirectAlways");
        let always = h_flex()
            .id("way-always")
            .debug_selector(|| "way-always".into())
            .role(Role::CheckBox)
            .aria_label(label.clone())
            .aria_toggled(self.always.into())
            .tab_index(0)
            .focus_visible(|row| row.bg(theme::palette().control))
            .gap_3()
            .mx(rems(-0.5))
            .px_2()
            .py_1()
            .rounded(theme::radius(0.5))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.always = !this.always;
                cx.notify();
            }))
            .child(widgets::checkbox("way-always-box", self.always))
            .child(div().flex_1().min_w_0().child(label));
        let parts = v_flex()
            .gap_3()
            .line_height(relative(1.4))
            .child(t(why))
            .child(t("playOnlyDirectText"))
            .child(always);
        let room = dialog::room(window);
        div()
            .debug_selector(|| "play-only-direct".into())
            .track_focus(&self.start)
            // Only the button agrees.
            .on_key_down(|event, window, _| {
                if event.keystroke.key == "enter" {
                    window.prevent_default();
                }
            })
            .child(dialog::scrolling(
                "play-only-direct",
                &self.scroll,
                room,
                [parts],
            ))
    }
}

struct WayForm {
    plays: Plays,
    /// `None` until the user picks one: no way is suggested to them.
    directly: Option<bool>,
    /// Where the dialog opens, so that a stray Enter picks nothing.
    start: FocusHandle,
    scroll: ScrollHandle,
}

impl Render for WayForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = [
            ("way-direct", "playWayDirect", "playWayDirectText", true),
            ("way-server", "playWayServer", "playWayServerText", false),
        ];
        let choices = choices.map(|(id, label, text, directly)| {
            let press = cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                this.directly = Some(directly);
                cx.notify();
            });
            let is_chosen = self.directly == Some(directly);
            let row = widgets::radio_row(id, is_chosen, t(label), Some(t(text)), press);
            // Enter would confirm the other choice from here, and with that
            // perhaps show an IP address.
            div().child(row).on_key_down(move |event, window, _| {
                if !is_chosen && event.keystroke.key == "enter" {
                    window.prevent_default();
                }
            })
        });
        // All of it fits the smallest window in every language.
        let parts = v_flex()
            .gap_1()
            .line_height(relative(1.4))
            .when(self.plays == Plays::WithGuests, |parts| {
                parts.child(t("hostNoteFriends"))
            })
            .child(v_flex().mx(rems(-0.5)).children(choices))
            .child(muted(t("playWayLater")).debug_selector(|| "way-later".into()));
        let room = dialog::room(window);
        div()
            .debug_selector(|| "play-way".into())
            .track_focus(&self.start)
            .child(dialog::scrolling("play-way", &self.scroll, room, [parts]))
    }
}
