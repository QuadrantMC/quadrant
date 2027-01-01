//! What the app's notifications list of the signed-in account and the
//! Quadrant blog. [`panel`] shows it.

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Task};
use quadrant_core::{
    account::{
        id::AccountInfo,
        notice::{Notice, Reader},
    },
    events::HostEvent,
    models::Notification,
    rss::Article,
    settings,
};
use quadrant_host::QuadrantHost;

use crate::{
    backend::Backend,
    events::{HostEvents, SettingsChanged},
    i18n::describe,
    loadable::Loadable,
    ops,
    session::Session,
};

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
    /// Answers somebody who would like to be a friend.
    Friend {
        friend_id: String,
        notification_id: String,
        accept: bool,
    },
    /// Answers somebody who asks to come into the user's world.
    #[cfg(feature = "launcher")]
    Guest {
        guest_id: String,
        notification_id: String,
        accept: bool,
    },
    /// Says no to a friend's world.
    #[cfg(feature = "launcher")]
    DeclineWorld {
        guest_id: String,
        notification_id: String,
    },
}

impl Op {
    fn notification(&self) -> &str {
        match self {
            Op::Read { notification_id }
            | Op::Answer {
                notification_id, ..
            }
            | Op::Friend {
                notification_id, ..
            } => notification_id,
            #[cfg(feature = "launcher")]
            Op::Guest {
                notification_id, ..
            }
            | Op::DeclineWorld {
                notification_id, ..
            } => notification_id,
        }
    }
}

impl ops::Op for Op {
    type Done = ();

    fn waits_for(&self, running: &Self) -> bool {
        self.notification() == running.notification()
    }

    /// An invite's two answers have a button each.
    fn same(&self, running: &Self) -> bool {
        self == running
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
            // The host takes the notification of these out itself.
            Op::Friend {
                friend_id, accept, ..
            } => match accept {
                true => host.accept_friend(&friend_id).await,
                false => host.remove_friend(&friend_id).await,
            },
            #[cfg(feature = "launcher")]
            Op::Guest {
                guest_id, accept, ..
            } => host.answer_guest(&guest_id, accept).await,
            #[cfg(feature = "launcher")]
            Op::DeclineWorld { guest_id, .. } => host.decline_world(&guest_id).await,
        }
    }

    /// The panel it was started from tells the user.
    fn ended(&self, result: &Result<(), SharedString>, _: &mut App) {
        if let Err(error) = result {
            log::error!("Notification action failed: {error}");
        }
    }
}

/// One for the app, so what it holds outlives the window.
pub struct Notifications {
    /// The signed-in account's, newest first.
    notices: Vec<Notice>,
    news: Vec<Article>,
    show_updates: bool,
    /// The newest read of the config; replacing it drops an older answer.
    reading: Task<()>,
    session: Entity<Session>,
}

/// The account got a notification that it hasn't read.
struct Arrived;

impl EventEmitter<Arrived> for Notifications {}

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
        let events = HostEvents::global(cx);
        cx.subscribe(&events, |this, _, event, cx| {
            if let HostEvent::NotificationsChanged(notifications) = event {
                let notices = newest_first(notifications.clone());
                let before = std::mem::replace(&mut this.notices, notices);
                let known = |notice: &Notice| before.iter().any(|known| known.id == notice.id);
                if this.listed(cx).any(|notice| !notice.read && !known(notice)) {
                    cx.emit(Arrived);
                }
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&events, |this, _, _: &SettingsChanged, cx| {
            this.read_config(cx)
        })
        .detach();
        let mut this = Self {
            notices: Vec::new(),
            news: Vec::new(),
            show_updates: true,
            reading: Task::ready(()),
            session,
        };
        this.read_config(cx);
        this
    }

    fn read_config(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move {
            host.setting(&settings::SHOW_MODPACK_UPDATE_NOTIFICATIONS)
        });
        self.reading = cx.spawn(async move |this, cx| {
            let show = match task.await {
                Ok(show) => show,
                Err(error) => {
                    log::warn!("Reading the notification setting: {}", describe(error));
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
        let task = Backend::global(cx).run(cx, |_| quadrant_core::rss::get_news());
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

    /// Shows fixed contents, for screenshots: no host is asked.
    #[cfg(any(test, feature = "screenshot"))]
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
            host.set_config_value("showModpackUpdateNotifications", show.into())
                .unwrap();
            notifications.update(&mut cx, |this, cx| this.read_config(cx));
            // Both answers wait by the time the app gets to them.
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        crate::test_app::wait_for(&mut cx, "the config to be read", |cx| {
            notifications.read_with(cx, |this, _| !this.show_updates)
        });
    }
}
