//! The question how to connect to those the user plays with. Whoever hasn't
//! answered it is asked before they let anybody into a world or go into one.

use std::cell::Cell;

use gpui::{
    App, AppContext as _, ClickEvent, Context, FocusHandle, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, relative, rems,
};
use gpui_component::{WindowExt as _, dialog::DialogId, v_flex};
use quadrant_core::settings::PLAY_DIRECTLY;

use super::Together;
use crate::{
    backend::Backend,
    dialog::{self, About, Ask, Ready},
    i18n::t,
    pages::muted,
    widgets,
};

/// Whom the user is about to play with.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Plays {
    WithGuests,
    InTheirWorld,
}

/// The question that is being asked, of which there is one at a time.
#[derive(Default)]
pub(super) struct Question {
    /// Finds out whether it has to be asked.
    reading: Option<Task<()>>,
    dialog: Option<DialogId>,
}

/// Goes on with `then` once it is known how the user wants to connect, and never
/// if they cancel the question.
pub(super) fn settle(
    plays: Plays,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let is_answered = Backend::global(cx).run(cx, |host| async move {
        Ok(host.config_values()?.contains_key(PLAY_DIRECTLY.key))
    });
    let reading = window.spawn(cx, async move |cx| {
        let is_answered = is_answered.await.unwrap_or_default();
        let _ = cx.update(|window, cx| match is_answered {
            true => then(window, cx),
            false => ask(plays, then, window, cx),
        });
    });
    let together = Together::global(cx);
    let open = together.update(cx, |together, _| {
        together.question.reading = Some(reading);
        together.question.dialog.take()
    });
    if let Some(open) = open {
        window.close_dialog_by_id(open, cx);
    }
}

fn ask(
    plays: Plays,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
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
                answer(directly, then, window, cx);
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
