//! The bell in the title bar and the panel it opens, with what the snackbar
//! has shown, the account's notifications and the blog's news.
//!
//! The bell turns red while an account notification shown in the panel is
//! unread, else blue while a news post is new.

use gpui::{
    Animation, AnimationExt as _, App, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, anchored, deferred, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    account::notice::{Body, Notice},
    rss::Article,
};

use super::{Notifications, Op};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    motion,
    ops::{InFlight, op_button},
    snackbar::{self, HistoryEntry, Snackbar, SnackbarKind},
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

/// Whether the panel shows. Each opening counts up, so its entrance and
/// exit play afresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    Closed,
    Open(usize),
    /// Playing its exit; gone after [`motion::ENTER`].
    Closing(usize),
}

impl Panel {
    fn toggled(self) -> Self {
        match self {
            Self::Open(id) => Self::Closing(id),
            Self::Closed => Self::Open(1),
            Self::Closing(id) => Self::Open(id + 1),
        }
    }

    /// The panel once the exit of opening `id` has played.
    fn settled(self, id: usize) -> Self {
        if self == Self::Closing(id) {
            Self::Closed
        } else {
            self
        }
    }
}

pub struct NotificationsPanel {
    notifications: Entity<Notifications>,
    snackbar: Entity<Snackbar>,
    panel: Panel,
    /// Why the last change to a notification failed.
    error: Option<SharedString>,
}

impl NotificationsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let notifications = Notifications::global(cx);
        cx.observe(&notifications, |_, _, cx| cx.notify()).detach();
        let snackbar = snackbar::view(cx);
        cx.observe(&snackbar, |this, _, cx| {
            if this.panel != Panel::Closed {
                cx.notify();
            }
        })
        .detach();
        InFlight::<Op>::follow(cx);
        Self {
            notifications,
            snackbar,
            panel: Panel::Closed,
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
        self.panel = self.panel.toggled();
        if let Panel::Closing(id) = self.panel {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(motion::ENTER).await;
                let _ = this.update(cx, |this, cx| {
                    this.panel = this.panel.settled(id);
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn is_open(&self) -> bool {
        matches!(self.panel, Panel::Open(_))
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

    fn render_account(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let notices: Vec<Notice> = self.notifications.read(cx).listed(cx).cloned().collect();
        let cards = notices.into_iter().map(|notice| {
            let id = notice.id;
            let buttons = match &notice.body {
                _ if notice.read => None,
                Body::Text(_) | Body::ModpackUpdate { .. } => {
                    let button = widgets::panel_button(
                        SharedString::from(format!("notification-read-{id}")),
                        Tone::Positive,
                        t("read"),
                        MdIcon::MarkEmailRead,
                        cx,
                    )
                    .w_full()
                    .debug_selector({
                        let id = id.clone();
                        move || format!("read-{id}")
                    });
                    let read = Op::Read {
                        notification_id: id,
                    };
                    Some(op_button(button, read, Self::start, cx).into_any_element())
                }
                Body::Invite { modpack_id, .. } => {
                    let mut button = |accept: bool| {
                        let (key, tone, label, icon) = if accept {
                            (
                                "notification-accept",
                                Tone::Positive,
                                "accept",
                                MdIcon::Check,
                            )
                        } else {
                            (
                                "notification-decline",
                                Tone::Destructive,
                                "decline",
                                MdIcon::Clear,
                            )
                        };
                        // Two buttons share the row, and each takes half.
                        let button = widgets::panel_button(
                            SharedString::from(format!("{key}-{id}")),
                            tone,
                            t(label),
                            icon,
                            cx,
                        )
                        .flex_1()
                        .debug_selector({
                            let id = id.clone();
                            move || format!("{label}-{id}")
                        });
                        let answer = Op::Answer {
                            modpack_id: modpack_id.clone(),
                            notification_id: id.clone(),
                            accept,
                        };
                        op_button(button, answer, Self::start, cx)
                    };
                    Some(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .gap_2()
                            .child(button(true))
                            .child(button(false))
                            .into_any_element(),
                    )
                }
            };
            v_flex()
                .my_2()
                .p_2()
                .items_center()
                .justify_center()
                .text_center()
                .rounded(theme::radius_card())
                .bg(theme::palette().control)
                .child(div().w_full().child(text(&notice.body)))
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
        id: usize,
        entering: bool,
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
            )
            .with_animation(
                (
                    if entering {
                        "notifications-enter"
                    } else {
                        "notifications-exit"
                    },
                    id,
                ),
                Animation::new(motion::ENTER),
                move |this, progress| {
                    let (offset, opacity) =
                        motion::popover(motion::ENTER.mul_f32(progress), entering);
                    this.top(top + offset).opacity(opacity)
                },
            );
        deferred(panel).with_priority(2)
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
        let bell = widgets::round_button(
            "notifications",
            Bell::of(unread, &notifications.news).tone(),
            MdIcon::Notifications,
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
        let viewport = window.viewport_size();
        div()
            .relative()
            .child(bell)
            // The backdrop: dims the window, and a press on it closes the
            // panel.
            .when(self.is_open(), |this| {
                this.child(
                    deferred(
                        anchored().position(gpui::Point::default()).child(
                            div()
                                .id("notifications-backdrop")
                                .w(viewport.width)
                                .h(viewport.height)
                                .bg(theme::palette().backdrop)
                                .occlude()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| this.close(cx)),
                                ),
                        ),
                    )
                    .with_priority(1),
                )
            })
            .map(|this| match self.panel {
                Panel::Closed => this,
                Panel::Open(id) => this.child(self.render_panel(id, true, window, cx)),
                Panel::Closing(id) => this.child(self.render_panel(id, false, window, cx)),
            })
    }
}

/// A notification as the panel words it.
fn text(body: &Body) -> SharedString {
    match body {
        Body::Text(text) | Body::ModpackUpdate { text, .. } => text.clone().into(),
        Body::Invite { inviter, .. } => t_with(
            "invited",
            &[("name", inviter.as_deref().unwrap_or_default())],
        ),
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::{account::id::AccountInfo, models::Notification};

    use super::*;
    use crate::{notifications::newest_first, session::Session};

    #[gpui::test]
    fn a_failed_answer_is_told_whether_the_panel_is_open_or_not(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) =
            crate::test_app::open(dir.path(), cx, |_, cx| NotificationsPanel::new(cx));
        // Nobody is signed in, so every answer fails.
        let answer = |cx: &mut gpui::VisualTestContext| {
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
    fn the_newest_notification_is_listed_first_with_what_it_offers(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) =
            crate::test_app::open(dir.path(), cx, |_, cx| NotificationsPanel::new(cx));
        let notifications = panel.read_with(&cx, |panel, _| panel.notifications.clone());
        let account = AccountInfo {
            id: "u1".into(),
            name: "Alex".into(),
            email: String::new(),
            quadrant_sync_limit: 0,
            quadrant_share_limit: 0,
            login: "alex".into(),
            notifications: Vec::new(),
            can_upload_mods: false,
        };
        cx.update(|_, cx| {
            Session::global(cx).update(cx, |session, cx| session.preview_signed_in(account, cx))
        });
        let notification = |id: &str, kind: &str, message: &str, at, read| Notification {
            notification_id: id.into(),
            user_id: "u1".into(),
            notification_type: Some(kind.into()),
            resource_id: Some("pack-1".into()),
            message: message.into(),
            created_at: String::new(),
            created_at_unix: at,
            read,
        };
        let invited = "You have been invited to collaborate on a modpack by sam";
        notifications.update(&mut cx, |this, cx| {
            this.notices = newest_first(vec![
                notification("read", "generic", "Older note", 1, true),
                notification("plain", "generic", "Newer note", 5, false),
                notification("invite", "invite_to_sync", invited, 3, false),
            ]);
            cx.notify();
        });
        panel.update(&mut cx, |panel, cx| panel.toggle(cx));
        cx.run_until_parked();
        cx.executor().advance_clock(motion::ENTER);
        cx.run_until_parked();
        let top = |selector, cx: &mut gpui::VisualTestContext| {
            cx.debug_bounds(selector).map(|bounds| bounds.top())
        };
        let read = top("read-plain", &mut cx).expect("a read button");
        let accept = top("accept-invite", &mut cx).expect("an accept button");
        assert!(top("decline-invite", &mut cx).is_some());
        assert!(read < accept);
        assert_eq!(top("read-read", &mut cx), None);
        assert_eq!(top("read-invite", &mut cx), None);
    }

    #[test]
    fn an_invite_names_the_inviter() {
        let invite = Body::Invite {
            modpack_id: "pack-1".into(),
            inviter: Some("sam".into()),
        };
        assert_eq!(
            text(&invite),
            "You have been invited to collaborate on a Quadrant Sync modpack by sam"
        );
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

    #[test]
    fn the_panel_opens_closes_and_settles() {
        let open = Panel::Closed.toggled();
        assert_eq!(open, Panel::Open(1));
        let closing = open.toggled();
        assert_eq!(closing, Panel::Closing(1));
        assert_eq!(closing.settled(1), Panel::Closed);
        // Opened again while closing: the old exit's timer leaves it open.
        let reopened = closing.toggled();
        assert_eq!(reopened, Panel::Open(2));
        assert_eq!(reopened.settled(1), reopened);
    }
}
