//! The bell in the title bar and the panel it opens, with what the snackbar
//! has shown, the account's notifications and the blog's news.
//!
//! The bell turns red while an account notification shown in the panel is
//! unread, else blue while a news post is new. It rings once when an account
//! notification comes while the window shows.

use std::f32::consts::PI;

use gpui::{
    App, Context, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    anchored, deferred, div, prelude::FluentBuilder as _, radians, rems,
};
use gpui_component::{Icon, h_flex, v_flex};
#[cfg(feature = "launcher")]
use quadrant_core::account::play::JoinBy;
use quadrant_core::{
    account::notice::{Body, FriendNotice, Notice, PlayNotice},
    rss::Article,
};

use super::{Arrived, Notifications, Op};
#[cfg(feature = "launcher")]
use crate::play_together::guest;
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    motion::{FADE, PANEL, Placed, Play, RING, Ramp},
    ops::{InFlight, op_button},
    prefs::Prefs,
    snackbar::{self, HistoryEntry, Snackbar, SnackbarKind},
    social::{self, person},
    theme::{self, Tone},
    widgets::{self, Round},
};

/// The bell's colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bell {
    /// red-700: an account notification is unread.
    Unread,
    /// blue-600: a news post is new.
    News,
    /// slate-700
    Quiet,
}

impl Bell {
    fn of(unread: usize, news: &[Article]) -> Self {
        if unread > 0 {
            Self::Unread
        } else if news.iter().any(|article| article.new) {
            Self::News
        } else {
            Self::Quiet
        }
    }

    fn tone(self) -> Tone {
        match self {
            Self::Unread => Tone::Alert,
            Self::News => Tone::Primary,
            Self::Quiet => Tone::Control,
        }
    }
}

/// How far the bell is turned, in radians, `share` of the way through ringing:
/// to one side, to the other and back a little, less each time.
fn swing(share: f32) -> f32 {
    let left = 1. - share;
    0.35 * left * (3. * PI * left).sin()
}

pub struct NotificationsPanel {
    notifications: Entity<Notifications>,
    snackbar: Entity<Snackbar>,
    open: bool,
    /// How far the panel has come in, which it still has when it closes.
    shown: Ramp,
    /// How far through its ringing the bell is.
    rung: Ramp,
    /// Why the last change to a notification failed.
    error: Option<SharedString>,
}

impl NotificationsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let notifications = Notifications::global(cx);
        cx.observe(&notifications, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&notifications, |this, _, _: &Arrived, cx| this.ring(cx))
            .detach();
        let snackbar = snackbar::view(cx);
        cx.observe(&snackbar, |this, _, cx| {
            if this.open {
                cx.notify();
            }
        })
        .detach();
        InFlight::<Op>::follow(cx);
        Self {
            notifications,
            snackbar,
            open: false,
            shown: Ramp::default(),
            rung: Ramp::resting(true),
            error: None,
        }
    }

    /// Runs `op`. The panel shows a failure itself while it is open.
    fn start(&mut self, op: Op, _: &mut Window, cx: &mut Context<Self>) {
        let panel = cx.weak_entity();
        let tell = move |result: &Result<(), SharedString>, cx: &mut App| {
            let Err(error) = result else { return };
            let shown = panel.update(cx, |panel, cx| {
                if panel.is_open() {
                    panel.error = Some(error.clone());
                    cx.notify();
                }
                panel.is_open()
            });
            if !shown.unwrap_or(false) {
                snackbar::show(cx, SnackbarKind::Error, error.clone());
            }
        };
        if InFlight::start_then(op, tell, cx) {
            self.error = None;
        }
    }

    fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        cx.notify();
    }

    /// Rings the bell, unless nobody sees it or it rings already.
    fn ring(&mut self, cx: &mut Context<Self>) {
        let id = cx.entity_id();
        let seen = cx.with_window(id, |window, _| window.visibility().is_visible());
        if seen == Some(true) && !self.rung.moving() {
            self.rung = Ramp::default();
            cx.notify();
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.is_open() {
            self.toggle(cx);
        }
    }

    fn render_history(&self, cx: &Context<Self>) -> impl IntoElement {
        let entries = self.snackbar.read(cx).history();
        div()
            .flex_shrink_0()
            .border_b_2()
            .border_color(theme::palette().control)
            .when_some(entries.first(), |this, first| {
                this.child(
                    h_flex()
                        .my_2()
                        .gap_2()
                        .items_center()
                        .justify_between()
                        .child(history_entry(first).flex_1().min_w_0())
                        .child(
                            widgets::panel_button(
                                "notifications-clear",
                                Tone::Control,
                                t("pureClear"),
                                MdIcon::Clear,
                                cx,
                            )
                            .flex_shrink_0()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.snackbar.update(cx, Snackbar::clear_history)
                            })),
                        ),
                )
            })
            .children(
                entries
                    .iter()
                    .skip(1)
                    .map(|entry| div().my_2().child(history_entry(entry))),
            )
    }

    /// What can be done about an unread notification, two buttons to a row.
    fn render_buttons(&self, notice: &Notice, cx: &mut Context<Self>) -> Div {
        let id = &notice.id;
        let button = |part: &str, tone, label, icon, cx: &App| {
            let selector = format!("{part}-{id}");
            widgets::panel_button(
                SharedString::from(format!("notification-{selector}")),
                tone,
                t(label),
                icon,
                cx,
            )
            .flex_1()
            .debug_selector(move || selector)
        };
        let accept = |cx: &App| button("accept", Tone::Positive, "accept", MdIcon::Check, cx);
        let decline =
            |label, cx: &App| button("decline", Tone::Destructive, label, MdIcon::Clear, cx);
        let notification_id = id.clone();
        let buttons = match &notice.body {
            Body::Invite { modpack_id, .. } => {
                let answer = |accept| Op::Answer {
                    modpack_id: modpack_id.clone(),
                    notification_id: notification_id.clone(),
                    accept,
                };
                vec![
                    op_button(accept(cx), answer(true), Self::start, cx),
                    op_button(decline("decline", cx), answer(false), Self::start, cx),
                ]
            }
            Body::Friend {
                about: FriendNotice::Request { friend_id, .. },
                ..
            } if social::is_shown(cx) => {
                let answer = |accept| Op::Friend {
                    friend_id: friend_id.clone(),
                    notification_id: notification_id.clone(),
                    accept,
                };
                vec![
                    op_button(accept(cx), answer(true), Self::start, cx),
                    op_button(decline("decline", cx), answer(false), Self::start, cx),
                ]
            }
            #[cfg(feature = "launcher")]
            Body::Play {
                about: PlayNotice::Request { guest_id, .. },
                ..
            } if social::can_play_together(cx) => {
                let answer = |accept| Op::Guest {
                    guest_id: guest_id.clone(),
                    notification_id: notification_id.clone(),
                    accept,
                };
                vec![
                    op_button(accept(cx), answer(true), Self::start, cx),
                    op_button(decline("refuse", cx), answer(false), Self::start, cx),
                ]
            }
            #[cfg(feature = "launcher")]
            Body::Play {
                about:
                    PlayNotice::Invite {
                        session_id,
                        guest_id,
                        ..
                    },
                ..
            } if social::can_play_together(cx) => {
                let session = session_id.clone();
                let join = button("accept", Tone::Positive, "join", MdIcon::Check, cx);
                let declines = Op::DeclineWorld {
                    guest_id: guest_id.clone(),
                    notification_id,
                };
                vec![
                    join.on_click(cx.listener(move |this, _, window, cx| {
                        this.close(cx);
                        guest::join(JoinBy::Session(session.clone()), window, cx);
                    })),
                    op_button(decline("decline", cx), declines, Self::start, cx),
                ]
            }
            _ => {
                let read = button("read", Tone::Positive, "read", MdIcon::MarkEmailRead, cx);
                vec![op_button(
                    read,
                    Op::Read { notification_id },
                    Self::start,
                    cx,
                )]
            }
        };
        h_flex().w_full().flex_wrap().gap_2().children(buttons)
    }

    fn render_account(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let notices: Vec<Notice> = self.notifications.read(cx).listed(cx).cloned().collect();
        let cards = notices.into_iter().map(|notice| {
            let buttons = (!notice.read).then(|| self.render_buttons(&notice, cx));
            v_flex()
                .my_2()
                .p_2()
                .items_center()
                .justify_center()
                .text_center()
                .rounded(theme::radius_card())
                .bg(theme::palette().control)
                .child(div().w_full().child(text(&notice.body, cx)))
                .when_some(buttons, |this, buttons| {
                    this.child(h_flex().w_full().my_2().justify_center().child(buttons))
                })
        });
        div()
            .flex_shrink_0()
            .border_b_2()
            .border_color(theme::palette().control)
            .when_some(self.error.clone(), |this, error| {
                this.child(
                    div()
                        .my_2()
                        .p_2()
                        .rounded(theme::radius_card())
                        .bg(theme::palette().destructive_hover)
                        .text_color(theme::palette().on_danger)
                        .child(error),
                )
            })
            .children(cards)
    }

    fn render_news(&self, cx: &Context<Self>) -> impl IntoElement {
        div()
            .flex_shrink_0()
            .children(self.notifications.read(cx).news.iter().map(|article| {
                let link = article.link.clone();
                v_flex()
                    .my_2()
                    .p_4()
                    .items_center()
                    .justify_center()
                    .text_center()
                    .rounded(theme::radius_card())
                    .map(theme::card)
                    .child(
                        div()
                            .w_full()
                            .font_weight(FontWeight::BLACK)
                            .child(article.title.clone()),
                    )
                    .child(
                        div()
                            .w_full()
                            .font_weight(FontWeight::NORMAL)
                            .child(article.plain_summary()),
                    )
                    .child(
                        h_flex()
                            .w_full()
                            .p_2()
                            .rounded(theme::radius_card())
                            .bg(theme::palette().surface)
                            .child(
                                widgets::panel_button(
                                    SharedString::from(format!("news-read-{}", article.guid)),
                                    Tone::Primary,
                                    t("read"),
                                    MdIcon::OpenInBrowser,
                                    cx,
                                )
                                .w_full()
                                .on_click(move |_, _, cx| crate::web::open_external(&link, cx)),
                            ),
                    )
            }))
    }

    fn render_panel(
        &self,
        placed: Placed,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let rem = window.rem_size();
        let viewport = window.viewport_size();
        // `w-[35vw] min-w-72 h-[75vh]`, `mt-4` below the bell.
        let width = (viewport.width * 0.35)
            .max(rems(18.) * rem)
            .min((viewport.width - rems(2.) * rem).max(gpui::px(0.)));
        let height = viewport.height * 0.75;
        let top = rems(2. + 1.) * rem;
        let panel = div()
            .id("notifications-panel")
            .absolute()
            .top(top)
            .right_0()
            .w(width)
            .h(height)
            .p_4()
            .rounded(theme::radius_card())
            .bg(theme::palette().surface)
            .font_weight(FontWeight::BOLD)
            .occlude()
            .child(
                v_flex()
                    .id("notifications-list")
                    .size_full()
                    .overflow_y_scroll()
                    .child(self.render_history(cx))
                    .child(self.render_account(cx))
                    .child(self.render_news(cx)),
            );
        deferred(placed.apply(panel)).with_priority(2)
    }

    /// Dims the window, and a press on it closes the panel.
    fn render_backdrop(
        &self,
        placed: Placed,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let viewport = window.viewport_size();
        let backdrop = div()
            .id("notifications-backdrop")
            .w(viewport.width)
            .h(viewport.height)
            .bg(theme::palette().backdrop)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close(cx)),
            );
        let backdrop = anchored()
            .position(gpui::Point::default())
            .child(placed.apply(backdrop));
        deferred(backdrop).with_priority(1)
    }
}

/// A remembered snackbar: its colour, its check mark if it had one, its
/// message, and how often it came up when that was more than once.
fn history_entry(entry: &HistoryEntry) -> gpui::Div {
    snackbar::surface(entry.kind)
        .flex()
        .items_center()
        .justify_between()
        .child(snackbar::content(entry.kind, &entry.message))
        .when(entry.count > 1, |this| {
            this.child(
                div()
                    .ml_2()
                    .px_2()
                    .py_1()
                    .flex_shrink_0()
                    .rounded(theme::radius_pill())
                    .bg(theme::palette().scrim)
                    .text_color(theme::palette().on_accent)
                    .text_sm()
                    .child(format!("{}x", entry.count)),
            )
        })
}

impl Render for NotificationsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let notifications = self.notifications.read(cx);
        let unread = notifications
            .listed(cx)
            .filter(|notice| !notice.read)
            .count();
        let tone = Bell::of(unread, &notifications.news).tone();
        let turned = swing(self.rung.toward(true, RING, window, cx));
        let bell = widgets::round_button(
            "notifications",
            tone,
            Icon::new(MdIcon::Notifications).rotate(radians(turned)),
            Round::Window,
            cx,
        )
        .when(unread > 0, |this| {
            this.tooltip(t_with(
                "unreadNotifications",
                &[("number", &unread.to_string())],
            ))
        })
        .debug_selector(|| "bell".into())
        .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)));
        let share = self.shown.toward(self.open, PANEL, window, cx);
        let placed = |play: Play| play.at(share).reachable(self.open);
        div()
            .relative()
            .child(bell)
            .when(self.open || self.shown.moving(), |this| {
                this.child(self.render_backdrop(placed(FADE), window, cx))
                    .child(self.render_panel(placed(PANEL), window, cx))
            })
    }
}

/// A notification as the panel words it. The server's own words may name
/// anyone, so streamer mode shows none of them.
fn text(body: &Body, cx: &App) -> SharedString {
    let of = |key, person| t_with(key, &[("name", &person::name(person, cx))]);
    match body {
        Body::Text(_) | Body::ModpackUpdate { .. } if Prefs::global(cx).streamer_mode => {
            t("hiddenNotification")
        }
        Body::Text(text) | Body::ModpackUpdate { text, .. } => text.clone().into(),
        Body::Friend { about, .. } => match about {
            FriendNotice::Request { from, .. } => of("noticeFriendRequest", from),
            FriendNotice::Accepted { by, .. } => of("noticeFriendAccepted", by),
        },
        Body::Play { about, .. } => match about {
            PlayNotice::Invite {
                from, world_name, ..
            } => t_with(
                "noticePlayInvite",
                &[("name", &person::name(from, cx)), ("world", world_name)],
            ),
            PlayNotice::Request { from, .. } => of("noticePlayRequest", from),
            PlayNotice::Joined { who, .. } => of("noticePlayJoined", who),
            PlayNotice::Answer { accepted: true, .. } => t("noticePlayAccepted"),
            PlayNotice::Answer {
                accepted: false, ..
            } => t("errorPlayRefused"),
        },
        Body::Invite { inviter, .. } => t_with(
            "invited",
            &[(
                "name",
                &Prefs::hide(inviter.as_deref().unwrap_or_default(), cx),
            )],
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Duration};

    use gpui::{
        AppContext as _, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, PlatformInput,
        TestAppContext, VisualTestContext, WindowVisibility, point, px,
    };
    use quadrant_core::{account::id::AccountInfo, events::HostEvent, models::Notification};

    use super::*;
    use crate::{
        events::HostEvents,
        session::Session,
        test_app::{at_rest, frame},
    };

    const MS: Duration = Duration::from_millis(1);

    /// The bell and its panel at the top right of a page that counts the
    /// clicks it gets.
    struct Page {
        panel: Entity<NotificationsPanel>,
        clicks: usize,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = div()
                .id("page")
                .size_full()
                .on_click(cx.listener(|this, _, _, _| this.clicks += 1));
            div()
                .size_full()
                .child(page)
                .child(div().absolute().top_0().right_0().child(self.panel.clone()))
        }
    }

    /// The page with someone signed in.
    fn page(dir: &Path, cx: &mut TestAppContext) -> (Entity<Page>, VisualTestContext) {
        let (page, mut cx) = crate::test_app::open(dir, cx, |_, cx| Page {
            panel: cx.new(NotificationsPanel::new),
            clicks: 0,
        });
        let account = AccountInfo {
            id: "u1".into(),
            name: "Alex".into(),
            email: String::new(),
            quadrant_sync_limit: 0,
            quadrant_share_limit: 0,
            login: "alex".into(),
            notifications: Vec::new(),
            can_upload_mods: false,
            features: Vec::new(),
        };
        cx.update(|_, cx| {
            Session::global(cx).update(cx, |session, cx| session.preview_signed_in(account, cx))
        });
        cx.run_until_parked();
        (page, cx)
    }

    /// The host says that these are the account's notifications: the id, the
    /// kind and the message of each, when it came and whether it is read.
    fn receive(notifications: &[(&str, &str, &str, i64, bool)], cx: &mut VisualTestContext) {
        let notification =
            |&(id, kind, message, at, read): &(&str, &str, &str, i64, bool)| Notification {
                notification_id: id.into(),
                user_id: "u1".into(),
                notification_type: Some(kind.into()),
                resource_id: Some("pack-1".into()),
                message: message.into(),
                created_at: String::new(),
                created_at_unix: at,
                read,
            };
        let event =
            HostEvent::NotificationsChanged(notifications.iter().map(notification).collect());
        cx.update(|_, cx| HostEvents::global(cx).update(cx, |_, cx| cx.emit(event)));
        cx.run_until_parked();
    }

    fn click(at: gpui::Point<gpui::Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_failed_answer_is_told_whether_the_panel_is_open_or_not(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) =
            crate::test_app::open(dir.path(), cx, |_, cx| NotificationsPanel::new(cx));
        // Nobody is signed in, so every answer fails.
        let answer = |cx: &mut VisualTestContext| {
            let op = Op::Answer {
                modpack_id: "pack".into(),
                notification_id: "invite".into(),
                accept: true,
            };
            panel.update_in(cx, |panel, window, cx| panel.start(op, window, cx));
            assert!(cx.update(|_, cx| InFlight::<Op>::global(cx).read(cx).any(|_| true)));
            crate::test_app::wait_for(cx, "the answer", |cx| {
                cx.update(|_, cx| !InFlight::<Op>::global(cx).read(cx).any(|_| true))
            });
        };
        panel.update(&mut cx, |panel, cx| panel.toggle(cx));
        answer(&mut cx);
        assert!(panel.read_with(&cx, |panel, _| panel.error.is_some()));
        assert_eq!(cx.update(|_, cx| snackbar::text(cx)), None);

        panel.update(&mut cx, |panel, cx| panel.toggle(cx));
        answer(&mut cx);
        assert!(cx.update(|_, cx| snackbar::text(cx)).is_some());
    }

    #[gpui::test]
    fn the_newest_notification_is_listed_first_with_what_it_offers(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = page(dir.path(), cx);
        let invited = "You have been invited to collaborate on a modpack by sam";
        receive(
            &[
                ("read", "generic", "Older note", 1, true),
                ("plain", "generic", "Newer note", 5, false),
                ("invite", "invite_to_sync", invited, 3, false),
            ],
            &mut cx,
        );
        let bell = cx.debug_bounds("bell").unwrap().center();
        click(bell, &mut cx);
        at_rest(&mut cx);
        let top = |selector, cx: &mut VisualTestContext| {
            cx.debug_bounds(selector).map(|bounds| bounds.top())
        };
        let read = top("read-plain", &mut cx).expect("a read button");
        let accept = top("accept-invite", &mut cx).expect("an accept button");
        assert!(top("decline-invite", &mut cx).is_some());
        assert!(read < accept);
        assert_eq!(top("read-read", &mut cx), None);
        assert_eq!(top("read-invite", &mut cx), None);
    }

    /// The panel, open, with one notification of every kind about friends.
    fn of_friends(
        features: &[&str],
        dir: &Path,
        cx: &mut TestAppContext,
    ) -> (Entity<NotificationsPanel>, VisualTestContext) {
        let (panel, mut cx) =
            crate::test_app::open_showing(features, dir, cx, |_, cx| NotificationsPanel::new(cx));
        cx.simulate_resize(gpui::size(px(600.), px(1600.)));
        crate::test_app::wait_for(&mut cx, "the host", crate::test_app::has_answers);
        cx.update(|_, cx| {
            let notices = social::samples::notifications();
            let all = Notifications::global(cx);
            all.update(cx, |all, cx| all.preview(notices, Vec::new(), cx));
        });
        panel.update(&mut cx, |panel, cx| panel.toggle(cx));
        at_rest(&mut cx);
        (panel, cx)
    }

    #[gpui::test]
    fn friends_and_their_worlds_can_be_answered(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let all = ["launcher", "social", "p2p"];
        let (panel, mut cx) = of_friends(&all, dir.path(), cx);
        let mut ops = vec![
            ("accept-friend_request", "Friend", true),
            ("decline-friend_request", "Friend", false),
        ];
        if cfg!(feature = "launcher") {
            ops.extend([
                ("accept-play_join_request", "Guest", true),
                ("decline-play_join_request", "Guest", false),
                ("decline-play_invite", "DeclineWorld", false),
            ]);
        }
        for (button, kind, accept) in ops {
            // Nobody is signed in, so the answer fails and can be given again.
            let at = cx.debug_bounds(button).expect(button).center();
            cx.update(|window, cx| {
                let following = InFlight::<Op>::global(cx);
                assert!(!following.read(cx).any(|_| true), "{button}");
                crate::test_app::press_now(at, window, cx);
                let ran = following.read(cx).any(|op| {
                    let op = format!("{op:?}");
                    op.starts_with(kind)
                        && (kind == "DeclineWorld" || op.contains(&accept.to_string()))
                });
                assert!(ran, "{button}");
            });
            crate::test_app::wait_for(&mut cx, button, |cx| {
                cx.update(|_, cx| !InFlight::<Op>::global(cx).read(cx).any(|_| true))
            });
            at_rest(&mut cx);
        }
        for read in ["friend_accepted", "play_guest_joined", "play_join_answer"] {
            let read: &'static str = format!("read-{read}").leak();
            assert!(cx.debug_bounds(read).is_some(), "{read}");
        }
        #[cfg(feature = "launcher")]
        {
            crate::test_app::click(&mut cx, "accept-play_invite");
            use gpui_component::WindowExt as _;
            crate::test_app::wait_for(&mut cx, "the dialog", |cx| {
                cx.update(|window, cx| window.has_active_dialog(cx))
            });
            assert!(!panel.read_with(&cx, |panel, _| panel.open));
        }
        #[cfg(not(feature = "launcher"))]
        let _ = panel;
    }

    #[gpui::test]
    fn without_the_privilege_friends_can_only_be_read_of(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = of_friends(&[], dir.path(), cx);
        for kind in ["friend_request", "play_join_request", "play_invite"] {
            let [read, accept]: [&'static str; 2] =
                ["read", "accept"].map(|part| &*format!("{part}-{kind}").leak());
            assert!(cx.debug_bounds(read).is_some(), "{kind}");
            assert!(cx.debug_bounds(accept).is_none(), "{kind}");
        }
    }

    #[gpui::test]
    fn friends_are_named_but_not_in_streamer_mode(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        let texts = |cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                let notices = social::samples::notifications();
                let notices = notices.iter().map(Notice::from);
                let texts = notices.map(|notice| text(&notice.body, cx).to_string());
                texts.collect::<Vec<_>>()
            })
        };
        let named = texts(&mut cx);
        assert_eq!(named[0], "Ada wants to be your friend");
        assert_eq!(named[1], "Sam invites you to play in Isles");
        cx.update(|_, cx| {
            let prefs = Prefs::global(cx).clone();
            Prefs {
                streamer_mode: true,
                ..prefs
            }
            .apply(cx)
        });
        for text in texts(&mut cx) {
            assert!(!text.contains("Ada") && !text.contains("Sam"), "{text}");
        }
    }

    #[gpui::test]
    fn the_panel_turns_back_midway_and_lets_clicks_through_as_it_closes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = page(dir.path(), cx);
        receive(&[("plain", "generic", "A note", 1, false)], &mut cx);
        at_rest(&mut cx);
        let bell = cx.debug_bounds("bell").unwrap().center();
        let read = |cx: &mut VisualTestContext| cx.debug_bounds("read-plain").map(|it| it.center());
        let clicks = |cx: &mut VisualTestContext| {
            page.update(cx, |page, _| std::mem::take(&mut page.clicks))
        };
        let open = |cx: &VisualTestContext| page.read_with(cx, |page, cx| page.panel.read(cx).open);

        click(bell, &mut cx);
        let start = read(&mut cx).unwrap();
        assert!(frame(&mut cx, 40 * MS));
        let midway = read(&mut cx).unwrap();
        at_rest(&mut cx);
        let rest = read(&mut cx).unwrap();
        assert_eq!(rest.y - start.y, px(16.));
        assert!(midway.y > start.y && midway.y < rest.y);
        assert!(!frame(&mut cx, 40 * MS), "nothing asks for frames");

        // A press beside it closes it, and the page doesn't hear of that one.
        let beside = point(px(40.), px(400.));
        clicks(&mut cx);
        click(beside, &mut cx);
        assert_eq!((open(&cx), clicks(&mut cx)), (false, 0));
        assert_eq!(read(&mut cx), Some(rest));
        assert!(frame(&mut cx, 40 * MS));
        let closing = read(&mut cx).unwrap();
        assert!(closing.y > start.y && closing.y < rest.y);
        click(beside, &mut cx);
        click(closing, &mut cx);
        assert_eq!(clicks(&mut cx), 2);
        assert!(!cx.update(|_, cx| InFlight::<Op>::global(cx).read(cx).any(|_| true)));

        // Opened again it goes on from where it is.
        let closing = read(&mut cx).unwrap();
        click(bell, &mut cx);
        assert_eq!(read(&mut cx), Some(closing));
        at_rest(&mut cx);
        assert_eq!((open(&cx), read(&mut cx)), (true, Some(rest)));

        click(beside, &mut cx);
        at_rest(&mut cx);
        assert_eq!(read(&mut cx), None);
        assert!(!frame(&mut cx, 40 * MS), "nothing asks for frames");

        cx.update(|_, cx| cx.set_reduce_motion(true));
        click(bell, &mut cx);
        assert_eq!(read(&mut cx), Some(rest));
        click(beside, &mut cx);
        assert_eq!(read(&mut cx), None);
    }

    #[gpui::test]
    fn keys_dont_reach_a_panel_that_closes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = page(dir.path(), cx);
        receive(&[("plain", "generic", "A note", 1, false)], &mut cx);
        let panel = page.read_with(&cx, |page, _| page.panel.clone());
        for closes in [true, false] {
            panel.update(&mut cx, |panel, cx| panel.toggle(cx));
            at_rest(&mut cx);
            // The notification's Read is the last button.
            cx.update(|window, cx| {
                window.activate_window();
                window.blur(cx);
                window.focus_prev(cx);
            });
            if closes {
                panel.update(&mut cx, |panel, cx| panel.toggle(cx));
            }
            cx.run_until_parked();
            let keystroke = Keystroke::parse("enter").unwrap();
            let down = KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            };
            // Asked at once, since it fails.
            let reads = cx.update(|window, cx| {
                window.dispatch_event(PlatformInput::KeyDown(down), cx);
                window.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke }), cx);
                InFlight::<Op>::global(cx).read(cx).any(|_| true)
            });
            assert_eq!(reads, !closes);
            at_rest(&mut cx);
        }
    }

    #[gpui::test]
    fn the_bell_rings_once_for_a_new_notification(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = page(dir.path(), cx);
        at_rest(&mut cx);
        let rings = |cx: &VisualTestContext| {
            page.read_with(cx, |page, cx| page.panel.read(cx).rung.moving())
        };
        let first = ("first", "generic", "A note", 1, false);
        let second = ("second", "generic", "Another", 2, false);
        receive(&[first], &mut cx);
        assert!(rings(&cx));
        assert!(frame(&mut cx, 100 * MS));
        assert!(rings(&cx));
        at_rest(&mut cx);
        assert!(!rings(&cx));
        assert!(!frame(&mut cx, 40 * MS), "nothing asks for frames");

        // Neither the same again, nor one that was read elsewhere, nor what
        // comes while the window is in the tray.
        receive(&[first], &mut cx);
        assert!(!rings(&cx));
        receive(&[first, ("read", "generic", "Read", 2, true)], &mut cx);
        assert!(!rings(&cx));
        cx.simulate_visibility_change(WindowVisibility::Hidden);
        receive(&[first, second], &mut cx);
        cx.simulate_visibility_change(WindowVisibility::Visible);
        at_rest(&mut cx);
        assert!(!rings(&cx));

        cx.update(|_, cx| cx.set_reduce_motion(true));
        receive(
            &[first, second, ("third", "generic", "", 3, false)],
            &mut cx,
        );
        assert!(!rings(&cx));
        assert!(!frame(&mut cx, 40 * MS), "nothing asks for frames");
    }

    #[test]
    fn the_bell_swings_to_both_sides_and_less_each_time() {
        let side = |from: f32, to: f32| {
            let at = |step| swing(from + (to - from) * step as f32 / 100.);
            (0..=100).map(at).fold(
                0.,
                |most: f32, at| if at.abs() > most.abs() { at } else { most },
            )
        };
        let third = 1. / 3.;
        let sides = [
            side(0., third),
            side(third, 2. * third),
            side(2. * third, 1.),
        ];
        assert!(sides[0] > 0. && sides[1] < 0. && sides[2] > 0., "{sides:?}");
        assert!(sides[0] > -sides[1] && -sides[1] > sides[2], "{sides:?}");
        assert!(swing(0.).abs() < 1e-5);
        assert_eq!(swing(1.), 0.);
    }

    #[gpui::test]
    fn an_invite_names_the_inviter_but_not_in_streamer_mode(cx: &mut TestAppContext) {
        let invite = Body::Invite {
            modpack_id: "pack-1".into(),
            inviter: Some("sam".into()),
        };
        let update = Body::ModpackUpdate {
            text: "sam updated Alpha".into(),
            by: Some("sam".into()),
            modpack: None,
        };
        let shown = |streamer_mode, cx: &mut App| {
            cx.set_global(Prefs {
                streamer_mode,
                ..Prefs::default()
            });
            [&invite, &update].map(|body| text(body, cx).to_string())
        };
        cx.update(|cx| {
            let invited = "You have been invited to collaborate on a Quadrant Sync modpack by";
            assert_eq!(
                shown(false, cx),
                [format!("{invited} sam"), "sam updated Alpha".into()]
            );
            assert_eq!(
                shown(true, cx),
                [
                    format!("{invited} ••••••"),
                    "Streamer mode hides this notification".into()
                ]
            );
        });
    }

    #[test]
    fn the_bell_is_red_for_unread_then_blue_for_news() {
        let article = |new| Article {
            title: String::new(),
            link: String::new(),
            summary: String::new(),
            date: chrono::DateTime::UNIX_EPOCH,
            guid: String::new(),
            new,
        };
        assert_eq!(Bell::of(1, &[article(true)]), Bell::Unread);
        assert_eq!(Bell::of(0, &[article(false), article(true)]), Bell::News);
        assert_eq!(Bell::of(0, &[article(false)]), Bell::Quiet);
        assert_eq!(Bell::of(0, &[]), Bell::Quiet);
    }
}
