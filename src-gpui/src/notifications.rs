//! What the desktop app's notifications (`Notifications.tsx`) list of the
//! signed-in account and the Quadrant blog. [`panel`] shows it.

use std::collections::HashMap;

use gpui::{App, AppContext as _, Context, Entity, Global, SharedString, Task};
use quadrant_core::{
    account::{
        id::{AccountInfo, Notification},
        notice::{Notice, Reader},
    },
    models::Article,
};
use quadrant_host::QuadrantHost;

use crate::{backend::Backend, events, i18n::describe, loadable::Loadable, session::Session};

pub mod panel;

/// The host's notifications, newest first.
fn newest_first(mut notifications: Vec<Notification>) -> Vec<Notice> {
    notifications.sort_by_key(|notification| std::cmp::Reverse(notification.created_at_unix));
    notifications.iter().map(Notice::from).collect()
}

/// Who the panel lists notifications for.
fn reader(account: &Loadable<Option<AccountInfo>>) -> Reader {
    match account {
        Loadable::Idle | Loadable::Loading => Reader::Checking,
        Loadable::Ready(Some(info)) => Reader::from(info),
        Loadable::Ready(None) | Loadable::Failed(_) => Reader::Known(Vec::new()),
    }
}

/// A change to an account notification.
#[derive(Clone, Debug, PartialEq)]
enum Op {
    Read {
        notification_id: String,
    },
    Answer {
        modpack_id: String,
        notification_id: String,
        accept: bool,
    },
}

impl Op {
    fn target(&self) -> &str {
        match self {
            Op::Read { notification_id }
            | Op::Answer {
                notification_id, ..
            } => notification_id,
        }
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<()> {
        match self {
            Op::Read { notification_id } => host.read_notification(notification_id).await,
            Op::Answer {
                modpack_id,
                notification_id,
                accept,
            } => {
                host.answer_invite(modpack_id, notification_id, accept)
                    .await
            }
        }
    }
}

/// The config key the panel follows for modpack updates.
const SHOW_UPDATES: &str = "showModpackUpdateNotifications";

/// One for the app, so what it holds outlives the window.
pub struct Notifications {
    /// The signed-in account's, newest first.
    notices: Vec<Notice>,
    news: Vec<Article>,
    show_updates: bool,
    /// The newest read of the config; replacing it drops an older answer.
    reading: Task<()>,
    /// Why the last op failed.
    error: Option<SharedString>,
    /// Ops in flight, by the notification they change.
    running: HashMap<String, Op>,
    session: Entity<Session>,
}

struct GlobalNotifications(Entity<Notifications>);

impl Global for GlobalNotifications {}

/// Creates the app's notifications, listening from now on. Call once at
/// startup, before the window opens.
pub fn install(cx: &mut App) {
    let notifications = cx.new(Notifications::new);
    cx.set_global(GlobalNotifications(notifications));
}

/// Asks the Quadrant blog for its posts.
pub fn fetch_news(cx: &mut App) {
    Notifications::global(cx).update(cx, |this, cx| this.fetch_news(cx));
}

/// Re-reads the config, after the Settings page changed it.
pub fn reload(cx: &mut App) {
    Notifications::global(cx).update(cx, |this, cx| this.read_config(cx));
}

impl Notifications {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalNotifications>().0.clone()
    }

    fn new(cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe(&session, |this, session, cx| {
            // Account notifications are the signed-in account's alone.
            if matches!(session.read(cx).account(), Loadable::Ready(None)) {
                this.notices.clear();
            }
            cx.notify();
        })
        .detach();
        events::listen(&["refreshNotifications"], cx, |this, event, cx| {
            match serde_json::from_value::<Vec<Notification>>(event.payload.clone()) {
                Ok(notifications) => this.notices = newest_first(notifications),
                Err(error) => log::warn!("Unreadable notifications: {error}"),
            }
            cx.notify();
        });
        events::listen_bursts(&["configChanged"], cx, |this, cx| this.read_config(cx));
        let mut this = Self {
            notices: Vec::new(),
            news: Vec::new(),
            show_updates: true,
            reading: Task::ready(()),
            error: None,
            running: HashMap::new(),
            session,
        };
        this.read_config(cx);
        this
    }

    fn read_config(&mut self, cx: &mut Context<Self>) {
        let task =
            Backend::global(cx).run(
                cx,
                |host| async move { host.get_config_value(SHOW_UPDATES) },
            );
        self.reading = cx.spawn(async move |this, cx| {
            let show = match task.await {
                Ok(value) => value.and_then(|value| value.as_bool()).unwrap_or(true),
                Err(error) => {
                    log::warn!("Reading {SHOW_UPDATES}: {}", describe(error));
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                if this.show_updates != show {
                    this.show_updates = show;
                    cx.notify();
                }
            });
        });
    }

    fn fetch_news(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move { host.get_news().await });
        cx.spawn(async move |this, cx| match task.await {
            Ok(news) => {
                let _ = this.update(cx, |this, cx| {
                    this.news = news;
                    cx.notify();
                });
            }
            Err(error) => log::warn!("Failed to get news: {}", describe(error)),
        })
        .detach();
    }

    /// The account notifications the panel lists.
    fn listed<'a>(&'a self, cx: &App) -> impl Iterator<Item = &'a Notice> + use<'a> {
        let reader = reader(self.session.read(cx).account());
        self.notices
            .iter()
            .filter(move |notice| notice.is_for(&reader, self.show_updates))
    }

    #[cfg(test)]
    pub fn shows_updates(&self) -> bool {
        self.show_updates
    }

    fn run(&mut self, op: Op, cx: &mut Context<Self>) {
        let target = op.target().to_string();
        if self.running.contains_key(&target) {
            return;
        }
        self.error = None;
        self.running.insert(target.clone(), op.clone());
        let task = Backend::global(cx).run(cx, move |host| op.perform(host));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.running.remove(&target);
                if let Err(error) = result {
                    log::error!("Notification action failed: {error:#}");
                    this.error = Some(describe(error));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Shows fixed contents, for screenshots: no host is asked.
    #[cfg(feature = "screenshot")]
    pub fn preview(
        &mut self,
        account: Vec<Notification>,
        news: Vec<Article>,
        cx: &mut Context<Self>,
    ) {
        self.notices = newest_first(account);
        self.news = news;
        self.show_updates = true;
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_account_being_read_is_not_yet_known() {
        assert_eq!(reader(&Loadable::Loading), Reader::Checking);
        for nobody in [Loadable::Ready(None), Loadable::Failed("offline".into())] {
            assert_eq!(reader(&nobody), Reader::Known(Vec::new()));
        }
    }

    #[gpui::test(iterations = 20)]
    fn the_newest_of_overlapping_config_reads_counts(cx: &mut gpui::TestAppContext) {
        let temp = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(temp.path(), cx, |_, _| gpui::Empty);
        cx.run_until_parked();
        let (host, notifications) =
            cx.update(|_, cx| (Backend::global(cx).host(), Notifications::global(cx)));
        for show in [true, false] {
            host.set_config_value(SHOW_UPDATES, show.into()).unwrap();
            notifications.update(&mut cx, |this, cx| this.read_config(cx));
            // Both answers wait by the time the app gets to them.
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        crate::test_app::wait_for(&mut cx, "the config to be read", |cx| {
            notifications.read_with(cx, |this, _| !this.show_updates)
        });
    }
}
