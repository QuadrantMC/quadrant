//! What the Friends page has of playing together (feature `launcher`): the
//! user's own open worlds, the friend's world they are in, and the way into it.

use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Styled as _,
};
use quadrant_core::account::{
    play::{GuestState, JoinBy},
    social::Playing,
};
use quadrant_host::play_together::{hosting::HostStep, joining::JoinStep};

use super::{FriendsPage, button};
use crate::{
    i18n::{t, t_count},
    ops::{self, InFlight, op_button},
    play_together::{Op, Together, guest, host},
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

/// The worlds there is something to do with now.
pub fn panel(cx: &mut Context<FriendsPage>) -> Option<Div> {
    if !social::can_play_together(cx) {
        return None;
    }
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
    (!rows.is_empty()).then(|| {
        widgets::panel()
            .debug_selector(|| "worlds".into())
            .w_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .children(rows)
    })
}

/// The world of a friend that the user is in or on the way to.
fn friends_world(cx: &mut Context<FriendsPage>) -> Option<Div> {
    let joining = Together::global(cx).read(cx).joining()?.clone();
    let world = joining.world?;
    let line = match &joining.step {
        JoinStep::Ended(_) => return None,
        JoinStep::Playing { .. } => person::live_line(world.world_name.clone()),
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
