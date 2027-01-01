//! What the Friends page has of playing together (feature `launcher`): the
//! user's own open worlds, the friend's world they are in, the way into it, and
//! a field for the code or link of one.

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Styled as _, Window, prelude::FluentBuilder as _,
};
use gpui_component::{
    h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use quadrant_core::{
    account::{
        play::{GuestState, JoinBy},
        social::Playing,
    },
    error::ErrorCode,
    links::PlayCode,
};
use quadrant_host::play_together::{hosting::HostStep, joining::JoinStep};

use super::{FriendsPage, button, text_input};
use crate::{
    i18n::{describe, t, t_count},
    ops::{self, InFlight, op_button},
    play_together::{Op, Together, guest, host},
    snackbar::{self, SnackbarKind},
    social::{self, person},
    theme::Tone,
    widgets,
};

pub fn follow(cx: &mut Context<FriendsPage>) {
    let together = Together::global(cx);
    cx.observe(&together, |_, _, cx| cx.notify()).detach();
    InFlight::<Op>::follow(cx);
    social::observe(cx, |_, cx| cx.notify());
}

/// The button that goes into the world of the friend `id`.
pub fn join_button(
    id: &str,
    playing: &Playing,
    cx: &mut Context<FriendsPage>,
) -> Option<AnyElement> {
    let together = Together::global(cx).read(cx);
    let session = &playing.session_id;
    let is_there = together.joining().is_some_and(|joining| {
        let world = joining.world.as_ref();
        world.is_some_and(|world| world.session_id == *session)
            && !matches!(joining.step, JoinStep::Ended(_))
    });
    if !social::can_play_together(cx) || is_there {
        return None;
    }
    let session = session.clone();
    let join = button("join", id, Tone::Positive, "join", cx)
        .on_click(move |_, window, cx| guest::join(JoinBy::Session(session.clone()), window, cx));
    Some(join.into_any_element())
}

pub fn code_input(
    masked: bool,
    window: &mut Window,
    cx: &mut Context<FriendsPage>,
) -> Entity<InputState> {
    let code = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t("playCodeField"))
            .masked(masked)
    });
    cx.subscribe_in(&code, window, |this, _, event, window, cx| match event {
        InputEvent::PressEnter { .. } => this.join_by_code(window, cx),
        InputEvent::Change => cx.notify(),
        _ => {}
    })
    .detach();
    code
}

impl FriendsPage {
    /// Goes into the world of the code or link that was typed. One that is none
    /// stays to be corrected.
    fn join_by_code(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.code.read(cx).value();
        if typed.trim().is_empty() || !social::can_play_together(cx) {
            return;
        }
        let Some(code) = PlayCode::from_input(&typed) else {
            let unknown = describe(ErrorCode::PlayCodeUnknown.into());
            return snackbar::show(cx, SnackbarKind::Error, unknown);
        };
        let field = self.code.clone();
        let empties = move |window: &mut Window, cx: &mut App| {
            field.update(cx, |input, cx| input.set_value("", window, cx));
        };
        guest::join_then(JoinBy::Code(code), empties, window, cx);
    }

    fn render_code(&self, cx: &mut Context<Self>) -> Div {
        let is_empty = self.code.read(cx).value().trim().is_empty();
        let join = widgets::pill_button("join-by-code", Tone::Positive, t("join"), None, cx)
            .debug_selector(|| "join-by-code".into())
            .map(widgets::disabled_when(is_empty))
            .on_click(cx.listener(|this, _, window, cx| this.join_by_code(window, cx)));
        let field = text_input("play-code-field", t("playCodeField"), &self.code);
        h_flex()
            .w_full()
            .gap_2()
            .child(field.flex_1().min_w_0())
            .child(join)
    }

    /// The worlds there is something to do with now, and the way into another.
    pub(super) fn render_together(&self, cx: &mut Context<Self>) -> Option<Div> {
        if !social::can_play_together(cx) {
            return None;
        }
        let worlds = worlds(cx);
        let worlds = (!worlds.is_empty()).then(|| {
            v_flex()
                .debug_selector(|| "worlds".into())
                .w_full()
                .gap_2()
                .children(worlds)
        });
        let panel = widgets::panel().w_full().p_4().flex().flex_col().gap_4();
        Some(panel.children(worlds).child(self.render_code(cx)))
    }
}

fn worlds(cx: &mut Context<FriendsPage>) -> Vec<Div> {
    let together = Together::global(cx);
    let worlds = together.read(cx).worlds().to_vec();
    let own = worlds.into_iter().map(|world| {
        let shared = together.read(cx).hosting();
        let shared = shared.filter(|_| together.read(cx).hosts(&world.instance));
        let (line, label) = match shared.map(|hosting| &hosting.step) {
            Some(HostStep::Open(session)) => {
                let guests = session.guests.iter();
                let inside = guests.filter(|guest| guest.state == GuestState::Accepted);
                let most = session.max_guests.to_string();
                let text = t_count("hostGuests", inside.count(), &[("most", &most)]);
                let line = match session.is_connected {
                    true => person::live_line(text),
                    false => person::line(text),
                };
                (line, "manageWorld")
            }
            Some(_) => (person::line(t("hostOpening")), "manageWorld"),
            None => (person::line(t("openToLan")), "inviteFriends"),
        };
        let id = world.instance.clone();
        let open = button("own-world", &id, Tone::Positive, label, cx)
            .on_click(move |_, window, cx| host::open(&id, window, cx));
        person::world_row(&world.name, line, open.into_any_element())
    });
    let mut rows: Vec<_> = own.collect();
    rows.extend(friends_world(cx));
    rows
}

/// The world of a friend that the user is in or on the way to.
fn friends_world(cx: &mut Context<FriendsPage>) -> Option<Div> {
    let joining = Together::global(cx).read(cx).joining()?.clone();
    let world = joining.world?;
    let line = match &joining.step {
        JoinStep::Ended(_) => return None,
        JoinStep::Playing { .. } => v_flex()
            .child(person::live_line(world.world_name.clone()))
            .children(joining.way.map(guest::way_line))
            .into_any_element(),
        _ => person::line(world.world_name.clone()),
    };
    let leave = button("leave", &world.id, Tone::Neutral, "leaveWorld", cx);
    let leave = op_button(leave, Op::Leave, ops::start, cx).into_any_element();
    let is_there = matches!(joining.step, JoinStep::Playing { .. });
    let show = (!is_there).then(|| {
        button("show-world", &world.id, Tone::Positive, "goOn", cx)
            .on_click(|_, window, cx| guest::show(window, cx))
            .into_any_element()
    });
    let row = person::row(&world.host, Some(line), show.into_iter().chain([leave]), cx);
    Some(row.debug_selector(|| "friends-world".into()))
}
