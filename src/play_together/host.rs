//! The dialog of whoever lets friends into their world: whom to invite, the
//! link, who sees the world, who is in and who asks.

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollHandle, SharedString,
    Styled as _, Window, div, rems,
};
use gpui_component::{Icon, WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    account::{
        play::{Guest, GuestState, Visibility},
        social::Friend,
    },
    error::ErrorCode,
    settings::HOSTED_A_WORLD,
};
use quadrant_host::play_together::{
    hosting::{HostStep, OpenSession},
    worlds::OpenWorld,
};

use super::{Op, Together};
use crate::{
    assets::MdIcon,
    backend::Backend,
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
/// the dialog about it. The first time, says what that means before anything
/// happens.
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
    let is_known = Backend::global(cx).run(cx, |host| async move { host.setting(&HOSTED_A_WORLD) });
    window
        .spawn(cx, async move |cx| {
            let is_known = is_known.await.unwrap_or_default();
            let _ = cx.update(|window, cx| match is_known {
                true => start(world, window, cx),
                false => explain(world, window, cx),
            });
        })
        .detach();
}

fn start(world: OpenWorld, window: &mut Window, cx: &mut App) {
    InFlight::start(Op::Host(world.instance.clone()), cx);
    show(world, window, cx);
}

fn explain(world: OpenWorld, window: &mut Window, cx: &mut App) {
    let body = |_: &mut Window, _: &mut App| {
        let p = theme::palette();
        let facts = [
            (MdIcon::Group, "hostNoteFriends"),
            (MdIcon::Public, "hostNoteServer"),
            (MdIcon::Lock, "hostNoteAddress"),
        ];
        let facts = facts.map(|(icon, text)| {
            h_flex()
                .gap_3()
                .child(
                    Icon::new(icon)
                        .size_5()
                        .flex_none()
                        .text_color(p.text_muted),
                )
                .child(div().flex_1().min_w_0().child(t(text)))
        });
        v_flex().gap_3().children(facts)
    };
    Ask::new(t("hostNoteTitle"), t("hostNoteContinue"))
        .about(About::PlayingTogether)
        .open(
            body,
            move |window, cx| {
                Backend::global(cx).save(cx, "remember the note on playing together", |values| {
                    HOSTED_A_WORLD.write(values, true)
                });
                start(world, window, cx);
            },
            window,
            cx,
        );
}

/// The dialog about `world`, which friends are let into or soon will be.
pub fn show(world: OpenWorld, window: &mut Window, cx: &mut App) {
    let title = t_with("hostTitle", &[("name", &world.name)]);
    let view = cx.new(|cx| HostDialog::new(world.instance, cx));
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
    fn new(instance: String, cx: &mut Context<Self>) -> Self {
        let together = Together::global(cx);
        cx.observe(&together, |_, _, cx| cx.notify()).detach();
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

    /// What there is once the world isn't shared, or not any more.
    fn render_closed(&self, why: Option<ErrorCode>, cx: &mut Context<Self>) -> Div {
        let is_open = self.together.read(cx).world_of(&self.instance).is_some();
        let text = why_closed(why, is_open);
        let again = is_open.then(|| {
            let again = button("host-again", Tone::Control, "shareAgain", cx);
            op_button(again, Op::Host(self.instance.clone()), ops::start, cx)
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
        let starts = InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Host(_)));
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
