//! The Friends page: adding somebody by their username, who asks to be a friend,
//! the friends with what they play, and who is blocked. What the user plays with
//! them now is above all of it.

use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    h_flex,
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use quadrant_core::{
    account::social::{Acquaintance, Friend, Friends, Playing},
    models::Person,
};

use super::{
    modpacks::menu::{button as menu_button, danger_entry_with},
    pack_ui::{muted, text_input},
};
use crate::{
    assets::MdIcon,
    dialog::{self, About, Ask},
    i18n::{t, t_with},
    loadable::Loadable,
    motion,
    ops::{self, InFlight, op_button, opener},
    prefs::Prefs,
    social::{
        self,
        friends::{FriendList, Op},
        person,
    },
    theme::Tone,
    widgets::{self, Button},
};

#[cfg(feature = "launcher")]
mod together;

/// How often an open page asks again, since nothing tells what friends play.
const LOOK_AGAIN: Duration = Duration::from_secs(30);

pub struct FriendsPage {
    username: Entity<InputState>,
    /// Of the code or link into somebody's world.
    #[cfg(feature = "launcher")]
    code: Entity<InputState>,
    list: Entity<FriendList>,
    /// Asks again while the page is shown.
    looking: Task<()>,
}

impl FriendsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let streams = Prefs::global(cx).streamer_mode;
        let username = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("username"))
                .masked(streams)
        });
        cx.subscribe(&username, |this, _, event, cx| match event {
            InputEvent::PressEnter { .. } => this.add(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            let streams = Prefs::global(cx).streamer_mode;
            this.username.update(cx, |input, cx| {
                input.set_placeholder(t("username"), window, cx);
                input.set_masked(streams, window, cx);
            });
            #[cfg(feature = "launcher")]
            this.code.update(cx, |input, cx| {
                input.set_placeholder(t("playCodeField"), window, cx);
                input.set_masked(streams, window, cx);
            });
            cx.notify();
        })
        .detach();
        let list = FriendList::global(cx);
        cx.observe(&list, |_, _, cx| cx.notify()).detach();
        InFlight::<Op>::follow(cx);
        #[cfg(feature = "launcher")]
        together::follow(cx);
        let mut this = Self {
            username,
            #[cfg(feature = "launcher")]
            code: together::code_input(streams, window, cx),
            list,
            looking: Task::ready(()),
        };
        this.revalidate(cx);
        this
    }

    /// Asks for the friends now and then, until the page is left.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.list.update(cx, |list, cx| list.revalidate(cx));
        self.looking = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(LOOK_AGAIN).await;
                let looked = this.update(cx, |this, cx| {
                    let id = cx.entity_id();
                    let seen = cx.with_window(id, |window, _| window.visibility().is_visible());
                    if seen == Some(true) {
                        this.list.update(cx, |list, cx| list.revalidate(cx));
                    }
                });
                if looked.is_err() {
                    return;
                }
            }
        });
    }

    pub fn hidden(&mut self) {
        self.looking = Task::ready(());
    }

    fn typed(&self, cx: &App) -> Option<String> {
        let typed = self.username.read(cx).value();
        let typed = typed.trim().trim_start_matches('@');
        (!typed.is_empty()).then(|| typed.to_string())
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let Some(username) = self.typed(cx) else {
            return;
        };
        let page = cx.weak_entity();
        let wanted = username.clone();
        let added = move |result: &Result<_, SharedString>, cx: &mut App| {
            if result.is_err() {
                return;
            }
            let _ = page.update(cx, |this, cx| {
                // The next one may be there already.
                if this.typed(cx).as_ref() != Some(&wanted) {
                    return;
                }
                let input = this.username.clone();
                cx.with_window(cx.entity_id(), |window, cx| {
                    input.update(cx, |input, cx| input.set_value("", window, cx));
                });
            });
        };
        InFlight::start_then(Op::Add(username), added, cx);
    }

    fn render_add(&self, cx: &mut Context<Self>) -> Div {
        let adds = |op: &Op| matches!(op, Op::Add(_));
        let add = widgets::pill_button("add-friend", Tone::Positive, t("addFriend"), None, cx)
            .debug_selector(|| "add-friend".into())
            .map(widgets::disabled_when(self.typed(cx).is_none()));
        let add = opener(add, adds, |this: &mut Self, _, cx| this.add(cx), cx);
        h_flex()
            .w_full()
            .gap_2()
            .child(
                text_input("friend-name", t("username"), &self.username)
                    .flex_1()
                    .min_w_0(),
            )
            .child(add)
    }

    fn render_request(&self, request: &Acquaintance, cx: &mut Context<Self>) -> Div {
        let id = &request.id;
        let accept = button("accept-friend", id, Tone::Positive, "accept", cx);
        let accept = op_button(accept, Op::Accept(id.clone()), ops::start, cx);
        let decline = button("decline-friend", id, Tone::Neutral, "decline", cx);
        let decline = op_button(decline, Op::Remove(id.clone()), ops::start, cx);
        let menu = menu(id, &request.person, false, cx);
        let line = person::username(&request.person, cx).map(person::line);
        let buttons = [accept.into_any_element(), decline.into_any_element(), menu];
        self.row("request", id, &request.person, line, buttons, cx)
    }

    fn render_friend(&self, friend: &Friend, cx: &mut Context<Self>) -> Div {
        let id = &friend.id;
        let playing = world_of(friend, cx);
        let line = match playing {
            Some(playing) => Some(person::live_line(plays(playing))),
            None => person::username(&friend.person, cx).map(person::line),
        };
        let join = playing.and_then(|playing| {
            #[cfg(feature = "launcher")]
            return together::join_button(id, playing, cx);
            #[cfg(not(feature = "launcher"))]
            {
                let _ = playing;
                None::<AnyElement>
            }
        });
        let menu = menu(id, &friend.person, true, cx);
        let buttons = join.into_iter().chain([menu]);
        self.row("friend", id, &friend.person, line, buttons, cx)
    }

    /// A request of the user's own, or somebody they blocked, with the one
    /// thing that can be done about it.
    fn render_other(
        &self,
        part: &str,
        other: &Acquaintance,
        label: &'static str,
        op: Op,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = &other.id;
        let undo = button(&format!("undo-{part}"), id, Tone::Neutral, label, cx);
        let undo = op_button(undo, op, ops::start, cx).into_any_element();
        let line = person::username(&other.person, cx).map(person::line);
        self.row(part, id, &other.person, line, [undo], cx)
    }

    fn row(
        &self,
        part: &str,
        id: &str,
        person: &Person,
        line: Option<AnyElement>,
        buttons: impl IntoIterator<Item = AnyElement>,
        cx: &App,
    ) -> Div {
        let selector = format!("{part}-{id}");
        person::row(person, line, buttons, cx).debug_selector(move || selector)
    }

    fn render_friends(&self, friends: &Friends, cx: &mut Context<Self>) -> Div {
        let requests = friends.incoming.iter();
        let requests: Vec<_> = requests.map(|it| self.render_request(it, cx)).collect();
        let mut all: Vec<_> = friends.friends.iter().collect();
        all.sort_by_key(|friend| {
            let name = person::name(&friend.person, cx).to_lowercase();
            (world_of(friend, cx).is_none(), name)
        });
        let all: Vec<_> = all.iter().map(|it| self.render_friend(it, cx)).collect();
        let sent = friends.outgoing.iter();
        let sent: Vec<_> = sent
            .map(|it| self.render_other("sent", it, "takeBack", Op::Remove(it.id.clone()), cx))
            .collect();
        let blocked = friends.blocked.iter();
        let blocked: Vec<_> = blocked
            .map(|it| self.render_other("blocked", it, "unblock", Op::Unblock(it.id.clone()), cx))
            .collect();
        let is_empty = all.is_empty() && requests.is_empty() && sent.is_empty();
        let empty = is_empty.then(|| {
            widgets::empty_state(MdIcon::Group, t("noFriends"), t("noFriendsHint"))
                .debug_selector(|| "no-friends".into())
        });
        // Alone, they need no name.
        let named = !(requests.is_empty() && sent.is_empty());
        v_flex()
            .w_full()
            .gap_5()
            .children(group(Some("friendRequests"), requests))
            .children(group(named.then_some("friends"), all))
            .children(group(Some("sentRequests"), sent))
            .children(empty)
            .children(group(Some("blockedPeople"), blocked))
    }
}

/// What the friend plays, for who can come along.
fn world_of<'a>(friend: &'a Friend, cx: &App) -> Option<&'a Playing> {
    let playing = friend.playing.as_ref();
    playing.filter(|_| social::can_play_together(cx))
}

/// `rows` under what they are, if there are some.
fn group(title: Option<&str>, rows: Vec<Div>) -> Option<Div> {
    (!rows.is_empty()).then(|| {
        v_flex()
            .w_full()
            .gap_2()
            .children(title.map(|title| muted(t(title)).px_1().font_weight(FontWeight::BOLD)))
            .children(rows)
    })
}

/// "Survival · Fabric · 1.21.1 · 12 mods"
fn plays(playing: &Playing) -> String {
    let facts = person::world_facts(
        &playing.loader,
        &playing.minecraft_version,
        playing.mod_count,
    );
    format!("{} · {facts}", playing.world_name)
}

fn button(part: &str, id: &str, tone: Tone, label: &str, cx: &App) -> Button {
    let id = format!("{part}-{id}");
    widgets::small_pill_button(SharedString::from(id.clone()), tone, t(label), None, cx)
        .debug_selector(move || id)
}

/// The ⋯ menu of a friend, or of somebody who asks to be one.
fn menu(id: &str, person: &Person, is_friend: bool, cx: &App) -> AnyElement {
    let name = person::name(person, cx);
    let is_busy = InFlight::<Op>::is_any(cx, |op| match op {
        Op::Remove(running) => is_friend && running == id,
        Op::Block(running) => running == id,
        _ => false,
    });
    let selector = format!("menu-{id}");
    let id = id.to_string();
    menu_button(
        SharedString::from(selector.clone()),
        Tone::Neutral,
        Some(&name),
        is_busy,
        cx,
    )
    .debug_selector(move || selector)
    .with_menu(move |menu, _, _| {
        let ask = |titled: &'static str, text, label, op: Op| {
            let title = t_with(titled, &[("name", &name)]);
            move |window: &mut Window, cx: &mut App| {
                let op = op.clone();
                Ask::destructive(title.clone(), t(label))
                    .about(About::Friends)
                    .open(
                        dialog::text(t(text)),
                        move |_, cx| {
                            InFlight::start(op, cx);
                        },
                        window,
                        cx,
                    );
            }
        };
        let remove = Op::Remove(id.clone());
        let block = Op::Block(id.clone());
        menu.when(is_friend, |menu| {
            menu.item(danger_entry_with(
                MdIcon::PersonRemove,
                "remove-friend",
                "removeFriend",
                ask(
                    "removeFriendTitle",
                    "removeFriendText",
                    "removeFriend",
                    remove,
                ),
            ))
        })
        .item(danger_entry_with(
            MdIcon::Block,
            "block-person",
            "blockPerson",
            ask("blockPersonTitle", "blockPersonText", "blockPerson", block),
        ))
    })
    .into_any_element()
}

impl Render for FriendsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let friends = self.list.read(cx).friends();
        let known = !matches!(friends, Loadable::Idle | Loadable::Loading);
        let body = match friends {
            Loadable::Idle | Loadable::Loading => h_flex()
                .p_8()
                .justify_center()
                .child(widgets::circular_progress("friends-progress")),
            Loadable::Failed(error) => {
                let error = error.clone();
                let again = widgets::try_again("friends-again", cx)
                    .mt_4()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.list.update(cx, |list, cx| list.revalidate(cx));
                    }));
                widgets::failed_state(&error).child(again)
            }
            Loadable::Ready(friends) => {
                let friends = friends.clone();
                self.render_friends(&friends, cx)
            }
        };
        let panel = widgets::panel()
            .debug_selector(|| "friends".into())
            .w_full()
            .p_4()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.render_add(cx))
            .child(motion::arriving(
                div().w_full().child(body),
                "friends",
                known,
                motion::PART,
            ));
        #[cfg(feature = "launcher")]
        let together = self.render_together(cx);
        #[cfg(not(feature = "launcher"))]
        let together = None::<Div>;
        div().size_full().child(
            div()
                .id("friends-page")
                .size_full()
                .overflow_y_scrollbar()
                .child(
                    v_flex().w_full().items_center().p_4().child(
                        v_flex()
                            .w_full()
                            .max_w(rems(48.))
                            .gap_4()
                            .children(together)
                            .child(panel),
                    ),
                ),
        )
    }
}

#[cfg(test)]
mod tests;
