//! The dialog of whoever lets friends into their world: whom to invite, the
//! link, who sees the world, who is in and who asks.

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    Styled as _, Window, div, rems,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    account::{
        play::{Guest, GuestState, Visibility},
        social::Friend,
    },
    error::ErrorCode,
};
use quadrant_host::play_together::{
    hosting::{HostStep, OpenSession},
    worlds::OpenWorld,
};

use super::{
    Op, Together,
    way::{self, Plays},
};
use crate::{
    assets::MdIcon,
    dialog::{self, About, Ask, Ready},
    i18n::{describe, t, t_count, t_with},
    loadable::Loadable,
    ops::{self, InFlight, op_button},
    pages::muted,
    prefs::Prefs,
    snackbar::{self, SnackbarKind},
    social::{friends::FriendList, person},
    theme::{self, Tone},
    widgets::{self, Button, Round},
};

/// Lets friends into the world that is open in the game of `instance`, and opens
/// the dialog about it. Whoever hasn't said how to connect to them is asked
/// first.
pub fn open(instance: &str, window: &mut Window, cx: &mut App) {
    let together = Together::global(cx);
    let Some(world) = together.read(cx).world_of(instance).cloned() else {
        return snackbar::show(
            cx,
            SnackbarKind::Error,
            describe(ErrorCode::WorldNotOpen.into()),
        );
    };
    if together.read(cx).hosts(instance) {
        return show(world, window, cx);
    }
    let begin = move |agrees, window: &mut Window, cx: &mut App| {
        start(world.clone(), agrees, cx);
        show(world, window, cx);
    };
    way::settle(Plays::WithGuests, begin, window, cx);
}

fn start(world: OpenWorld, agrees: bool, cx: &mut App) {
    let instance = world.instance.clone();
    Together::global(cx).update(cx, |together, _| {
        together.agreed_to_host = agrees.then_some(world);
        together.question.may_follow_host = !agrees;
    });
    InFlight::start(Op::Host { instance, agrees }, cx);
}

/// Asks whether to let friends into the world directly, since nobody gets in
/// otherwise.
fn ask_directly(world: OpenWorld, window: &mut Window, cx: &mut App) {
    let begin = move |agrees, _: &mut Window, cx: &mut App| start(world, agrees, cx);
    way::ask_directly(Plays::WithGuests, begin, window, cx);
}

/// The dialog about `world`, which friends are let into or soon will be.
pub fn show(world: OpenWorld, window: &mut Window, cx: &mut App) {
    let title = t_with("hostTitle", &[("name", &world.name)]);
    let view = cx.new(|cx| HostDialog::new(world.instance, window, cx));
    let shown = view.downgrade();
    Together::global(cx).update(cx, |together, _| together.host_dialog = Some(shown));
    Ask::reading(title).about(About::PlayingTogether).open_form(
        move |_, _| view.clone(),
        |_| Ready::Yes,
        |id, window, cx| window.close_dialog_by_id(id, cx),
        window,
        cx,
    );
}

pub(super) struct HostDialog {
    instance: String,
    together: Entity<Together>,
    friends: Entity<FriendList>,
    scroll: ScrollHandle,
}

impl HostDialog {
    fn new(instance: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let together = Together::global(cx);
        cx.observe_in(&together, window, |this, _, window, cx| {
            this.ask_if_refused(window, cx);
            cx.notify();
        })
        .detach();
        let friends = FriendList::global(cx);
        cx.observe(&friends, |_, _, cx| cx.notify()).detach();
        friends.update(cx, |friends, cx| friends.revalidate(cx));
        InFlight::<Op>::follow(cx);
        Self {
            instance,
            together,
            friends,
            scroll: ScrollHandle::default(),
        }
    }

    fn step(&self, cx: &App) -> Option<HostStep> {
        let hosting = self.together.read(cx).hosting()?;
        (hosting.world.instance == self.instance).then(|| hosting.step.clone())
    }

    fn world(&self, cx: &App) -> Option<OpenWorld> {
        self.together.read(cx).world_of(&self.instance).cloned()
    }

    /// The user wanted it through the server, which says that it can't be.
    fn ask_if_refused(&self, window: &mut Window, cx: &mut Context<Self>) {
        let starts = InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Host { .. }));
        let is_refused = self.step(cx) == Some(HostStep::Ended(ErrorCode::PlayDirectOnly));
        if starts || !is_refused {
            return;
        }
        let may_ask = self.together.update(cx, |together, _| {
            std::mem::take(&mut together.question.may_follow_host)
        });
        if let Some(world) = self.world(cx).filter(|_| may_ask) {
            window.defer(cx, |window, cx| ask_directly(world, window, cx));
        }
    }

    /// Lets friends in again as the user agreed to for this world.
    fn again(&self, why: Option<ErrorCode>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(world) = self.world(cx) else { return };
        if why == Some(ErrorCode::PlayDirectOnly) {
            return ask_directly(world, window, cx);
        }
        let agrees = self.together.read(cx).agreed_to_host.as_ref() == Some(&world);
        start(world, agrees, cx);
    }

    /// What there is once the world isn't shared, or not any more.
    fn render_closed(&self, why: Option<ErrorCode>, cx: &mut Context<Self>) -> Div {
        let is_open = self.world(cx).is_some();
        let text = why_closed(why, is_open);
        let again = is_open.then(|| {
            let again = button("host-again", Tone::Control, "shareAgain", cx);
            ops::opener(
                again,
                |op| matches!(op, Op::Host { .. }),
                move |this: &mut Self, window, cx| this.again(why, window, cx),
                cx,
            )
        });
        v_flex()
            .gap_4()
            .child(div().min_w_0().child(text))
            .children(again.map(|again| h_flex().child(again)))
    }

    fn render_open(&self, session: &OpenSession, cx: &mut Context<Self>) -> Vec<Div> {
        let is_in = |guest: &&Guest| guest.state == GuestState::Accepted;
        let inside = session.guests.iter().filter(is_in).count();
        let most = session.max_guests.to_string();
        let count = t_count("hostGuests", inside, &[("most", &most)]);
        let stop = op_button(
            button("stop-hosting", Tone::DestructiveControl, "stopSharing", cx),
            Op::StopHosting,
            ops::start,
            cx,
        );
        let state = h_flex()
            .w_full()
            .gap_3()
            .justify_between()
            .child(match session.is_connected {
                true => person::live_line(count),
                false => person::line(count),
            })
            .child(stop);
        let lost = (!session.is_connected)
            .then(|| widgets::note(t("hostLost")).debug_selector(|| "host-lost".into()));
        let only_direct = (!session.relayed)
            .then(|| muted(t("hostOnlyDirect")).debug_selector(|| "host-only-direct".into()));
        let (asking, others): (Vec<_>, Vec<_>) = session
            .guests
            .iter()
            .partition(|guest| guest.state == GuestState::Asking);
        let asking = (!asking.is_empty()).then(|| {
            let rows: Vec<_> = asking.iter().map(|it| self.render_guest(it, cx)).collect();
            v_flex().w_full().gap_2().children(rows)
        });
        let parts = [
            Some(state),
            only_direct,
            lost,
            asking,
            Some(self.render_link(session, cx)),
            Some(self.render_visibility(session.visibility)),
        ];
        let people = self.render_people(session, others, cx);
        parts.into_iter().flatten().chain([people]).collect()
    }

    fn render_link(&self, session: &OpenSession, cx: &mut Context<Self>) -> Div {
        let code = Prefs::hide(&session.code.to_string(), cx);
        let link = session.code.link();
        let copy = button("copy-play-link", Tone::Primary, "uploadedModCopyLink", cx).on_click(
            move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                snackbar::show(cx, SnackbarKind::Success, t("uploadedModLinkCopied"));
            },
        );
        theme::card(h_flex())
            .rounded(theme::radius_card())
            .w_full()
            .flex_wrap()
            .gap_3()
            .p_3()
            .child(
                v_flex()
                    .flex_1()
                    .min_w(rems(11.))
                    .child(
                        div()
                            .debug_selector(|| "play-code".into())
                            .text_lg()
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(code),
                    )
                    .child(muted(t("hostLinkHint"))),
            )
            .child(copy)
    }

    fn render_visibility(&self, chosen: Visibility) -> Div {
        let choices = [
            (
                "seen-by-invited",
                Visibility::Invited,
                "hostForInvited",
                "hostForInvitedHint",
            ),
            (
                "seen-by-friends",
                Visibility::Friends,
                "hostForFriends",
                "hostForFriendsHint",
            ),
        ];
        let rows = choices.map(|(id, visibility, label, hint)| {
            widgets::radio_row(
                id,
                visibility == chosen,
                t(label),
                Some(t(hint)),
                move |_, _, cx| {
                    if visibility != chosen {
                        InFlight::start(Op::Show(visibility), cx);
                    }
                },
            )
        });
        v_flex().w_full().children(rows)
    }

    /// The `guests` who don't wait for the user, and the friends who are none.
    fn render_people(
        &self,
        session: &OpenSession,
        mut guests: Vec<&Guest>,
        cx: &mut Context<Self>,
    ) -> Div {
        guests.sort_by_key(|guest| match guest.state {
            GuestState::Accepted => 0,
            GuestState::Asking | GuestState::Invited => 1,
            GuestState::Refused => 2,
        });
        let is_guest = |friend: &&Friend| {
            let mut guests = session.guests.iter();
            guests.any(|guest| guest.person.username == friend.person.username)
        };
        let friends = self.friends.read(cx).friends();
        let (others, friends) = match friends {
            Loadable::Ready(friends) => {
                let free: Vec<_> = friends
                    .friends
                    .iter()
                    .filter(|friend| !is_guest(friend))
                    .cloned()
                    .collect();
                let none = free.is_empty() && session.guests.is_empty();
                (none.then(|| muted(t("hostNoFriends"))), free)
            }
            Loadable::Failed(error) => (Some(muted(error.clone())), Vec::new()),
            Loadable::Idle | Loadable::Loading => {
                (Some(h_flex().p_2().child(widgets::spinner())), Vec::new())
            }
        };
        let guests: Vec<_> = guests
            .into_iter()
            .map(|guest| self.render_guest(guest, cx))
            .collect();
        let friends: Vec<_> = friends
            .iter()
            .map(|friend| {
                let name = person::name(&friend.person, cx);
                let id = friend.id.clone();
                let invite = person_button("invite-friend", &id, Tone::Positive, "invite", cx)
                    .accessibility_label(t_with("inviteLabel", &[("name", &name)]));
                let invite = op_button(invite, Op::Invite(id), ops::start, cx);
                let line = person::username(&friend.person, cx).map(person::line);
                person::row(&friend.person, line, [invite.into_any_element()], cx)
            })
            .collect();
        v_flex()
            .w_full()
            .gap_2()
            .children(guests)
            .children(friends)
            .children(others)
    }

    fn render_guest(&self, guest: &Guest, cx: &mut Context<Self>) -> Div {
        let id = &guest.id;
        let name = person::name(&guest.person, cx);
        let mut answer = |accept: bool, label: &'static str, tone: Tone| {
            let part = if accept {
                "accept-guest"
            } else {
                "refuse-guest"
            };
            let answer = Op::Answer {
                guest: id.clone(),
                accept,
            };
            let button = person_button(part, id, tone, label, cx)
                .accessibility_label(format!("{}: {name}", t(label)));
            op_button(button, answer, ops::start, cx).into_any_element()
        };
        let (line, buttons) = match guest.state {
            GuestState::Asking => (
                person::line(t("guestAsks")),
                vec![
                    answer(true, "accept", Tone::Positive),
                    answer(false, "refuse", Tone::Destructive),
                ],
            ),
            GuestState::Refused => (
                person::line(t("guestRefused")),
                vec![answer(true, "letIn", Tone::Neutral)],
            ),
            GuestState::Accepted => (
                person::live_line(t("guestIn")),
                vec![take_out(guest, &name, cx)],
            ),
            GuestState::Invited => (
                person::line(t("guestInvited")),
                vec![take_out(guest, &name, cx)],
            ),
        };
        let selector = format!("guest-{id}");
        person::row(&guest.person, Some(line), buttons, cx).debug_selector(move || selector)
    }
}

/// Why the world isn't shared, which may be open itself.
fn why_closed(why: Option<ErrorCode>, is_open: bool) -> SharedString {
    match why {
        _ if !is_open => describe(ErrorCode::WorldNotOpen.into()),
        // It was closed and opened again.
        Some(ErrorCode::WorldNotOpen) | None => t("hostStopped"),
        Some(why) => describe(why.into()),
    }
}

fn take_out(guest: &Guest, name: &SharedString, cx: &mut Context<HostDialog>) -> AnyElement {
    let selector = format!("take-out-{}", guest.id);
    let button = widgets::round_button(
        SharedString::from(selector.clone()),
        Tone::Destructive,
        MdIcon::Close,
        Round::Toolbar,
        cx,
    )
    .debug_selector(move || selector)
    .tooltip(t("takeOut"))
    .accessibility_label(t_with("takeOutLabel", &[("name", name)]));
    op_button(button, Op::TakeOut(guest.id.clone()), ops::start, cx).into_any_element()
}

fn button(id: &'static str, tone: Tone, label: &str, cx: &App) -> Button {
    widgets::small_pill_button(id, tone, t(label), None, cx).debug_selector(move || id.into())
}

fn person_button(part: &str, id: &str, tone: Tone, label: &str, cx: &App) -> Button {
    let id = format!("{part}-{id}");
    widgets::small_pill_button(SharedString::from(id.clone()), tone, t(label), None, cx)
        .debug_selector(move || id)
}

impl Render for HostDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let starts = InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Host { .. }));
        let step = match self.step(cx) {
            None | Some(HostStep::Ended(_)) if starts => Some(HostStep::Opening),
            step => step,
        };
        let parts = match step {
            Some(HostStep::Opening) => vec![waiting(t("hostOpening"))],
            Some(HostStep::Open(session)) => self.render_open(&session, cx),
            Some(HostStep::Ended(why)) => vec![self.render_closed(Some(why), cx)],
            None => vec![self.render_closed(None, cx)],
        };
        // The dialog opens on its first stop, and Enter has to close it rather
        // than stop something.
        let parts = v_flex().gap_4().tab_group().tab_index(1).children(parts);
        dialog::scrolling("host-dialog", &self.scroll, dialog::room(window), [parts])
    }
}

/// A line about what has to happen first.
pub(super) fn waiting(text: SharedString) -> Div {
    h_flex()
        .w_full()
        .gap_3()
        .child(widgets::spinner())
        .child(div().flex_1().min_w_0().child(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_that_is_open_again_isnt_said_to_be_closed() {
        let not_open = describe(ErrorCode::WorldNotOpen.into());
        let closed = Some(ErrorCode::WorldNotOpen);
        assert_eq!(why_closed(closed, false), not_open);
        assert_eq!(why_closed(closed, true), t("hostStopped"));
        let lost = ErrorCode::RelayUnreachable;
        assert_eq!(why_closed(Some(lost), true), describe(lost.into()));
    }
}
