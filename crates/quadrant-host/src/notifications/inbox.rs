//! The notifications seen since the session started.

use std::{cmp::Ordering, collections::HashMap, fmt};

use quadrant_core::{account::id::NotificationCursor, models::Notification};

use super::socket::REPLAY_LIMIT;
use crate::pack_updates::is_update;

/// One account's notifications. Of those about the versions of one modpack only
/// the last is kept, as the server does.
#[derive(Default)]
pub(super) struct Inbox {
    by_key: HashMap<String, Notification>,
    /// How far its history was fetched, once that was asked for.
    pub(super) cursor: Option<NotificationCursor>,
}

/// A notification is for another account than those before it. The requests of
/// a session use whichever tokens are stored, and another Quadrant process can
/// replace them at any time.
#[derive(Debug)]
pub(super) struct AnotherAccount;

impl fmt::Display for AnotherAccount {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the notifications are another account's")
    }
}

impl std::error::Error for AnotherAccount {}

impl Inbox {
    /// Adds notifications and returns those that weren't there as they are.
    pub(super) fn add(
        &mut self,
        notifications: Vec<Notification>,
    ) -> Result<Vec<Notification>, AnotherAccount> {
        let mut news = Vec::new();
        for notification in notifications {
            let known = self.by_key.values().next();
            if known.is_some_and(|known| known.user_id != notification.user_id) {
                return Err(AnotherAccount);
            }
            let key = key(&notification);
            if self.by_key.get(&key) != Some(&notification) {
                self.by_key.insert(key, notification.clone());
                self.forget_oldest_beyond_limit();
                news.push(notification);
            }
        }
        Ok(news)
    }

    /// Keeps a long session from growing the list without bound: the server
    /// replays no more than this many on a reconnect either.
    fn forget_oldest_beyond_limit(&mut self) {
        if self.by_key.len() > REPLAY_LIMIT
            && let Some(oldest) = self.by_key.values().min_by(|a, b| by_age(a, b)).map(key)
        {
            self.by_key.remove(&oldest);
        }
    }

    /// Returns whether it was unread.
    pub(super) fn mark_read(&mut self, notification_id: &str) -> bool {
        let unread = self
            .by_key
            .values_mut()
            .find(|seen| seen.notification_id == notification_id && !seen.read);
        match unread {
            Some(notification) => {
                notification.read = true;
                true
            }
            None => false,
        }
    }

    /// Returns whether there was one that `is_over` says is.
    pub(super) fn remove(&mut self, is_over: impl Fn(&Notification) -> bool) -> bool {
        let before = self.by_key.len();
        self.by_key.retain(|_, notification| !is_over(notification));
        self.by_key.len() != before
    }

    /// All of them, from new to old.
    pub(super) fn list(&self) -> Vec<Notification> {
        let mut notifications: Vec<_> = self.by_key.values().cloned().collect();
        notifications.sort_by(|a, b| by_age(b, a));
        notifications
    }
}

/// Orders notifications from old to new.
pub(super) fn by_age(a: &Notification, b: &Notification) -> Ordering {
    a.created_at_unix
        .cmp(&b.created_at_unix)
        .then_with(|| a.notification_id.cmp(&b.notification_id))
}

fn key(notification: &Notification) -> String {
    match &notification.resource_id {
        Some(modpack_id) if is_update(notification) => format!("modpack_sync:{modpack_id}"),
        _ => notification.notification_id.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::notification;

    fn at(id: &str, unix: i64) -> Notification {
        Notification {
            created_at_unix: unix,
            ..notification(id)
        }
    }

    fn ids(notifications: &[Notification]) -> Vec<&str> {
        let ids = notifications.iter().map(|it| it.notification_id.as_str());
        ids.collect()
    }

    #[test]
    fn the_list_runs_from_new_to_old_and_has_each_once() {
        let mut inbox = Inbox::default();
        let news = inbox.add(vec![at("n1", 1), at("n2", 2)]).unwrap();
        assert_eq!(ids(&news), ["n1", "n2"]);

        assert!(inbox.add(vec![at("n1", 1)]).unwrap().is_empty());
        assert_eq!(ids(&inbox.list()), ["n2", "n1"]);
    }

    #[test]
    fn only_the_last_version_of_a_modpack_is_kept() {
        let version = |id: &str, unix: i64| Notification {
            notification_type: Some("modpack_sync".to_string()),
            resource_id: Some("modpack-7".to_string()),
            ..at(id, unix)
        };
        let mut inbox = Inbox::default();
        inbox
            .add(vec![version("first", 1), version("second", 2)])
            .unwrap();
        assert_eq!(ids(&inbox.list()), ["second"]);
        assert!(!inbox.mark_read("first"));
    }

    #[test]
    fn only_the_newest_history_is_kept() {
        let mut inbox = Inbox::default();
        let total = REPLAY_LIMIT + 5;
        let history = (0..total).rev();
        inbox
            .add(
                history
                    .map(|index| at(&format!("n{index:04}"), index as i64))
                    .collect(),
            )
            .unwrap();

        let list = inbox.list();
        assert_eq!(list.len(), REPLAY_LIMIT);
        assert_eq!(list[0].notification_id, format!("n{:04}", total - 1));
        assert_eq!(list.last().unwrap().notification_id, "n0005");
        assert!(!inbox.mark_read("n0004"));
        assert!(inbox.mark_read("n0005"));
        assert!(!inbox.mark_read("n0005"));
    }

    #[test]
    fn notifications_of_another_account_are_refused() {
        let someone_elses = Notification {
            user_id: "someone else".to_string(),
            ..at("theirs", 2)
        };
        let mut inbox = Inbox::default();
        inbox.add(vec![at("mine", 1)]).unwrap();
        assert!(inbox.add(vec![someone_elses]).is_err());
        assert_eq!(ids(&inbox.list()), ["mine"]);
    }
}
