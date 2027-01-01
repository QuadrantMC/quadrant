//! The account's notifications: what came since the last time from the history,
//! and what comes from then on through a socket.

use std::{
    convert::Infallible,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use anyhow::anyhow;
use quadrant_core::{
    Result,
    account::{
        id::{NotificationCursor, NotificationWsFrame},
        notice::{Body, FriendNotice, Notice},
    },
    events::HostEvent,
    models::Notification,
    ports::{EventSink as _, SettingsStore as _},
    settings::Setting,
};
use tokio::sync::watch;

use crate::{
    config_store::ConfigStore, events::Events, features::Features, keyring::Account,
    pack_updates::PackUpdates,
};

mod inbox;
mod socket;

use inbox::{AnotherAccount, Inbox, by_age};
use socket::{Backoff, Connection, Socket};

/// How often to look for modpack updates to try again.
const RETRY_CHECK: Duration = Duration::from_secs(60);

/// How far the history was fetched, so that the next session gets only what came
/// since.
const CURSOR_CREATED_AT: Setting<Option<String>> =
    Setting::new("notificationCursorCreatedAt", || None);
const CURSOR_NOTIFICATION_ID: Setting<Option<String>> =
    Setting::new("notificationCursorNotificationId", || None);

/// Follows the notifications of whoever is signed in, shows them and does what
/// they ask of this computer.
pub(crate) struct Notifications {
    account: Arc<Account>,
    config: ConfigStore,
    events: Events,
    features: Arc<Features>,
    updates: PackUpdates,
    user_agent: String,
    /// Names this process to the API, which doesn't notify it of its own pushes.
    connection_id: String,
    /// Locked while a list of it is published, so the last one is the latest.
    inbox: Mutex<Inbox>,
    /// Changes when one about playing together comes.
    play_news: watch::Sender<()>,
}

impl Notifications {
    pub(crate) fn new(
        account: Arc<Account>,
        config: ConfigStore,
        events: Events,
        features: Arc<Features>,
        updates: PackUpdates,
        user_agent: String,
        connection_id: String,
    ) -> Self {
        Self {
            account,
            config,
            events,
            features,
            updates,
            user_agent,
            connection_id,
            inbox: Mutex::default(),
            play_news: watch::Sender::default(),
        }
    }

    /// Follows the notifications until they are another account's.
    pub(crate) async fn watch(&self) {
        let Err(AnotherAccount) = self.reconnect_forever().await;
    }

    async fn reconnect_forever(&self) -> std::result::Result<Infallible, AnotherAccount> {
        let mut backoff = Backoff::default();
        loop {
            carry_on("Notification bootstrap failed", self.catch_up().await)?;

            let uptime = match self.connect().await {
                Ok(mut socket) => {
                    let ended = self.listen(&mut socket).await;
                    let uptime = socket.uptime();
                    carry_on("Notification socket cycle ended", ended)?;
                    Some(uptime)
                }
                Err(error) => {
                    log::warn!("Notification socket didn't open: {error:#}");
                    None
                }
            };

            carry_on(
                "Notification catch-up failed after socket cycle",
                self.catch_up().await,
            )?;
            self.updates.retry(Instant::now()).await;
            tokio::time::sleep(backoff.next_delay(uptime)).await;
        }
    }

    /// Marks a notification as read, for the account and in the list here.
    pub(crate) async fn read(&self, notification_id: &str) -> Result<()> {
        self.account.read_notification(notification_id).await?;
        self.mark_read(notification_id);
        Ok(())
    }

    fn mark_read(&self, notification_id: &str) {
        let mut inbox = self.inbox();
        if inbox.mark_read(notification_id) {
            self.show(&inbox);
        }
    }

    /// Forgets what was seen, but not the saved cursor.
    pub(crate) fn clear(&self) {
        *self.inbox() = Inbox::default();
        self.updates.reset();
    }

    /// Takes the last account's notifications off the screen and forgets how far
    /// they were read, so the next one gets all of its own. Signing in does it
    /// again, so a failure is no reason to fail a sign-out.
    pub(crate) fn forget(&self) {
        if let Err(error) = self.save_cursor(NotificationCursor::default()) {
            log::warn!("Failed to forget the notification cursor: {error:#}");
        }
        self.clear();
        self.show(&self.inbox());
    }

    fn inbox(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn show(&self, inbox: &Inbox) {
        let mut shown = inbox.list();
        shown.retain(|it| !self.features.hides(&Notice::from(it)));
        self.events.publish(HostEvent::NotificationsChanged(shown));
    }

    /// Shows them anew after other features came to be shown.
    pub(crate) fn show_again(&self) {
        self.show(&self.inbox());
    }

    /// Takes those off the list that `is_settled` says are answered or no longer
    /// so. The server has deleted them.
    pub(crate) fn settle(&self, is_settled: impl Fn(&Notice) -> bool) {
        let mut inbox = self.inbox();
        if inbox.remove(|it| is_settled(&Notice::from(it))) {
            self.show(&inbox);
        }
    }

    /// The ids of the friend requests in the list.
    pub(crate) fn friend_requests(&self) -> Vec<String> {
        let list = self.inbox().list();
        let bodies = list.iter().map(|it| Notice::from(it).body);
        bodies
            .filter_map(|body| match body {
                Body::Friend {
                    about: FriendNotice::Request { friend_id, .. },
                    ..
                } => Some(friend_id),
                _ => None,
            })
            .collect()
    }

    /// Changes whenever one about playing together comes, which is a reason to
    /// ask the server now.
    #[cfg(feature = "launcher")]
    pub(crate) fn play_news(&self) -> watch::Receiver<()> {
        self.play_news.subscribe()
    }

    /// Takes in what the history has since the last time.
    async fn catch_up(&self) -> Result<()> {
        let since = self.cursor()?;
        let (mut history, next) = self.account.get_notifications_since(since.clone()).await?;
        if history.is_empty() && next == since {
            return Ok(());
        }
        history.sort_by(by_age);
        self.inbox().cursor = Some(next.clone());
        self.take_in(history).await?;
        // Only now, so that the next start brings again what a quit cuts off or
        // what failed.
        if self.updates.has_failed() {
            return Ok(());
        }
        self.save_cursor(next)
    }

    async fn connect(&self) -> Result<Socket> {
        let token = self.account.access_token()?;
        let since = self.cursor()?.created_at;
        let connection = Connection {
            token: &token,
            user_agent: &self.user_agent,
            connection_id: &self.connection_id,
            since: since.as_deref(),
        };
        connection.open().await
    }

    /// Takes in what the socket brings until it fails.
    async fn listen(&self, socket: &mut Socket) -> Result<()> {
        let mut retry = tokio::time::interval(RETRY_CHECK);
        let mut next = Box::pin(socket.next());
        loop {
            tokio::select! {
                frame = &mut next => {
                    let frame = frame?;
                    drop(next);
                    self.take_in_frame(&frame).await?;
                    next = Box::pin(socket.next());
                }
                _ = retry.tick() => self.updates.retry(Instant::now()).await,
            }
        }
    }

    async fn take_in_frame(&self, payload: &str) -> Result<()> {
        match serde_json::from_str(payload)? {
            NotificationWsFrame::Connected { server_time } => {
                log::info!("Notification websocket connected at {server_time}");
            }
            NotificationWsFrame::Notification { notification, .. } => {
                self.take_in(vec![notification]).await?;
            }
            NotificationWsFrame::ReplayComplete { truncated, .. } => {
                if truncated {
                    self.catch_up().await?;
                }
            }
            NotificationWsFrame::Error { error } => {
                if error.to_lowercase().contains("lagged") {
                    self.catch_up().await?;
                }
                return Err(anyhow!("notification websocket error frame: {error}"));
            }
            NotificationWsFrame::Unknown => {
                // Newer backends may add event types; ignoring them keeps the
                // socket alive instead of forcing a reconnect/re-bootstrap loop.
                log::debug!("Ignoring unknown notification websocket frame: {payload}");
            }
        }
        Ok(())
    }

    /// Shows notifications, which run from old to new, and does what they ask
    /// for. The history and the socket can bring one again, which does nothing.
    pub(crate) async fn take_in(&self, notifications: Vec<Notification>) -> Result<()> {
        let updates = self.updates.pending(&notifications);
        let news = {
            let mut inbox = self.inbox();
            let news = inbox.add(notifications)?;
            if !news.is_empty() {
                self.show(&inbox);
            }
            news
        };
        for modpack_id in modpacks_with_new_members(&news) {
            self.events
                .synced_modpacks_changed(Some(modpack_id.to_string()));
        }
        let bodies: Vec<_> = news.iter().map(|it| Notice::from(it).body).collect();
        if bodies
            .iter()
            .any(|body| matches!(body, Body::Friend { .. }))
        {
            self.events.publish(HostEvent::FriendsChanged);
        }
        if bodies.iter().any(|body| matches!(body, Body::Play { .. })) {
            self.play_news.send_replace(());
        }
        for update in updates {
            self.updates.carry_out(&update).await;
        }
        Ok(())
    }

    /// How far the history was fetched here. A session starts at the saved
    /// cursor, but from then on another Quadrant process can move that past
    /// what only it has shown.
    fn cursor(&self) -> Result<NotificationCursor> {
        let mut inbox = self.inbox();
        if let Some(cursor) = &inbox.cursor {
            return Ok(cursor.clone());
        }
        let saved = self.saved_cursor()?;
        inbox.cursor = Some(saved.clone());
        Ok(saved)
    }

    fn saved_cursor(&self) -> Result<NotificationCursor> {
        let values = self.config.entries()?;
        Ok(NotificationCursor {
            created_at: CURSOR_CREATED_AT.read(&values),
            notification_id: CURSOR_NOTIFICATION_ID.read(&values),
        })
    }

    fn save_cursor(&self, cursor: NotificationCursor) -> Result<()> {
        self.config.edit(|values| {
            CURSOR_CREATED_AT.write(values, cursor.created_at);
            CURSOR_NOTIFICATION_ID.write(values, cursor.notification_id);
        })
    }
}

/// The next step makes up for a failed one, except for [`AnotherAccount`].
fn carry_on(failure: &str, result: Result<()>) -> std::result::Result<(), AnotherAccount> {
    match result.map_err(anyhow::Error::downcast) {
        Ok(()) => Ok(()),
        Err(Ok(another_account)) => Err(another_account),
        Err(Err(error)) => {
            log::warn!("{failure}: {error:#}");
            Ok(())
        }
    }
}

/// The cloud modpacks whose members changed, each once.
fn modpacks_with_new_members(news: &[Notification]) -> Vec<&str> {
    let mut modpack_ids = Vec::new();
    for notification in news {
        if notification.notification_type.as_deref() == Some("modpack_membership")
            && let Some(modpack_id) = notification.resource_id.as_deref()
            && !modpack_ids.contains(&modpack_id)
        {
            modpack_ids.push(modpack_id);
        }
    }
    modpack_ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack_pushes::PackPushes;
    use crate::testing::{
        ApiBase, CLOUD_PACK, Fixture, Folders, PACK, SYNCED_AT, lists_the_cloud_pack_again,
        notification, update_notification,
    };
    use futures::SinkExt as _;
    use quadrant_core::{account::quadrant_sync::SyncedModpack, models::ModLoader, settings};
    use serde_json::json;
    use tokio::{net::TcpListener, sync::broadcast};
    use tokio_tungstenite::{accept_async, tungstenite::Message};

    fn notifications(folders: &Folders) -> Notifications {
        let account = Arc::new(folders.account());
        let config = folders.config.clone();
        let events = Events::new();
        let connection = "connection".to_string();
        let pushes = PackPushes::new(account.clone(), config.clone(), events.clone(), connection);
        Notifications::new(
            account.clone(),
            config.clone(),
            events.clone(),
            Arc::new(Features::new(config.clone(), events.clone(), &[])),
            PackUpdates::new(account, config, events, Arc::new(pushes), folders.content()),
            "Quadrant tests".to_string(),
            "connection".to_string(),
        )
    }

    /// The ids in each list shown so far.
    fn shown(events: &mut broadcast::Receiver<HostEvent>) -> Vec<Vec<String>> {
        let ids = |list: Vec<Notification>| list.into_iter().map(|it| it.notification_id);
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                HostEvent::NotificationsChanged(list) => Some(ids(list).collect()),
                _ => None,
            })
            .collect()
    }

    fn frame(notification: &Notification) -> String {
        json!({ "event": "notification", "delivery": "live", "notification": notification })
            .to_string()
    }

    #[tokio::test]
    async fn the_history_is_shown_once_and_followed_from_where_it_ended() {
        let fixture = Fixture::new();
        fixture.serve_notification("access", "seen");
        let notifications = notifications(&fixture.folders);
        let mut events = notifications.events.subscribe();

        notifications.catch_up().await.unwrap();
        notifications.catch_up().await.unwrap();

        assert_eq!(shown(&mut events), [["seen"]]);
        let cursor = notifications.saved_cursor().unwrap();
        assert_eq!(cursor.notification_id.as_deref(), Some("seen"));
    }

    /// `quadrantmc notifications watch` can run beside the app, which may just have
    /// no connection.
    #[tokio::test]
    async fn what_another_process_has_shown_is_shown_here_too() {
        let fixture = Fixture::new();
        let [here, there] = [(); 2].map(|()| notifications(&fixture.folders));
        let mut events = here.events.subscribe();
        assert!(here.catch_up().await.is_err());

        fixture.serve_notification("access", "missed");
        there.catch_up().await.unwrap();
        here.catch_up().await.unwrap();

        assert_eq!(shown(&mut events), [["missed"]]);
    }

    #[tokio::test]
    async fn the_socket_brings_everything_since_the_history_was_fetched_here() {
        let fixture = Fixture::new();
        let [here, there] = [(); 2].map(|()| notifications(&fixture.folders));
        let fetched = |created_at: &str| NotificationCursor {
            created_at: Some(created_at.to_string()),
            notification_id: Some("seen".to_string()),
        };
        here.save_cursor(fetched("2026-12-01T00:00:00Z")).unwrap();
        let socket = fixture.server.mock(|when, then| {
            when.path("/account/notifications/ws")
                .header("authorization", "Bearer access")
                .query_param("since", "2026-12-01T00:00:00Z");
            then.status(503);
        });

        assert!(here.connect().await.is_err());
        there.save_cursor(fetched("2026-12-02T00:00:00Z")).unwrap();
        assert!(here.connect().await.is_err());

        socket.assert_calls(2);
    }

    #[tokio::test]
    async fn a_notification_from_the_socket_is_shown_until_it_is_forgotten() {
        let fixture = Fixture::new();
        let notifications = notifications(&fixture.folders);
        let mut events = notifications.events.subscribe();

        let live = frame(&notification("live"));
        notifications.take_in_frame(&live).await.unwrap();
        notifications.take_in_frame(&live).await.unwrap();
        assert_eq!(shown(&mut events), [["live"]]);

        notifications.mark_read("live");
        notifications.mark_read("live");
        notifications.mark_read("unknown");
        let HostEvent::NotificationsChanged(list) = events.try_recv().unwrap() else {
            panic!("no list");
        };
        assert!(list[0].read);
        assert!(events.try_recv().is_err());

        notifications.forget();
        assert_eq!(shown(&mut events), [[""; 0]]);
    }

    #[tokio::test]
    async fn the_socket_is_followed_until_it_brings_another_accounts() {
        let folders = Folders::new();
        folders.sign_in();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _api = ApiBase::set(&format!("http://{}", listener.local_addr().unwrap()));
        let someone_elses = Notification {
            user_id: "someone else".to_string(),
            ..notification("theirs")
        };
        let live = [notification("1"), notification("2"), someone_elses];
        tokio::spawn(async move {
            loop {
                let (stream, _) = listener.accept().await.unwrap();
                // A request for the history is no handshake, so it fails.
                let Ok(mut socket) = accept_async(stream).await else {
                    continue;
                };
                for notification in &live {
                    let frame = Message::text(frame(notification));
                    socket.send(frame).await.unwrap();
                }
            }
        });
        let notifications = notifications(&folders);
        let mut events = notifications.events.subscribe();

        let watched = tokio::time::timeout(Duration::from_secs(90), notifications.watch());
        watched.await.expect("the other account went unnoticed");

        assert_eq!(shown(&mut events), [vec!["1"], vec!["2", "1"]]);
    }

    #[tokio::test]
    async fn what_the_socket_left_out_comes_from_the_history() {
        let truncated = json!({ "event": "replay_complete", "count": 500, "truncated": true });
        let lagged = json!({ "event": "error", "error": "Receiver lagged behind" });
        for (gap, stays_open) in [(truncated, true), (lagged, false)] {
            let fixture = Fixture::new();
            fixture.serve_notification("access", "missed");
            let notifications = notifications(&fixture.folders);
            let mut events = notifications.events.subscribe();

            let taken = notifications.take_in_frame(&gap.to_string()).await;

            assert_eq!(taken.is_ok(), stays_open);
            assert_eq!(shown(&mut events), [["missed"]]);
        }
    }

    #[tokio::test]
    async fn a_frame_from_a_newer_api_is_ignored() {
        let fixture = Fixture::new();
        let notifications = notifications(&fixture.folders);
        let frame = json!({ "event": "maintenance", "minutes": 5 }).to_string();
        notifications.take_in_frame(&frame).await.unwrap();
    }

    #[tokio::test]
    async fn a_modpack_whose_members_changed_is_listed_again_once() {
        let fixture = Fixture::new();
        let notifications = notifications(&fixture.folders);
        let mut events = notifications.events.subscribe();
        let membership = |id: &str, modpack_id: &str| Notification {
            notification_type: Some("modpack_membership".to_string()),
            resource_id: Some(modpack_id.to_string()),
            ..notification(id)
        };
        let mut listed_again = || {
            std::iter::from_fn(|| events.try_recv().ok())
                .filter_map(|event| match event {
                    HostEvent::SyncedModpacksChanged { modpack_id } => modpack_id,
                    _ => None,
                })
                .collect::<Vec<_>>()
        };

        let history = vec![
            membership("m1", "pack-1"),
            membership("m2", "pack-1"),
            membership("m3", "pack-2"),
            Notification {
                notification_type: Some("invite_to_sync".to_string()),
                ..membership("i1", "pack-3")
            },
        ];
        notifications.take_in(history).await.unwrap();
        assert_eq!(listed_again(), ["pack-1", "pack-2"]);

        let seen = vec![membership("m1", "pack-1")];
        notifications.take_in(seen).await.unwrap();
        assert!(listed_again().is_empty());
    }

    /// The synced modpack was pushed elsewhere, minutes after it was last synced
    /// here. The API has one notification per modpack: each push gives it another
    /// time and message but leaves its id.
    fn pushed_after(minutes: i64) -> Notification {
        Notification {
            created_at: format!("2026-12-01T00:{minutes:02}:00Z"),
            ..update_notification(
                "update",
                &SyncedModpack {
                    name: PACK.to_string(),
                    minecraft_version: "1.21.1".to_string(),
                    mod_loader: ModLoader::Fabric,
                    mods: "[]".to_string(),
                    owners: Vec::new(),
                    last_synced: SYNCED_AT + minutes * 60,
                    modpack_id: CLOUD_PACK.to_string(),
                },
            )
        }
    }

    async fn minutes_synced(fixture: &Fixture) -> i64 {
        (fixture.folders.pack(PACK).await.last_synced / 1000 - SYNCED_AT) / 60
    }

    #[tokio::test]
    async fn every_push_to_a_modpack_updates_it_here() {
        let fixture = Fixture::new();
        let notifications = notifications(&fixture.folders);
        for minutes in [1, 2] {
            let update = frame(&pushed_after(minutes));
            notifications.take_in_frame(&update).await.unwrap();
            assert_eq!(minutes_synced(&fixture).await, minutes);
        }
    }

    #[tokio::test]
    async fn an_update_left_to_the_user_is_carried_out_after_signing_in_again() {
        let fixture = Fixture::new();
        let notifications = notifications(&fixture.folders);
        let update = frame(&pushed_after(1));
        fixture.folders.set(&settings::AUTO_QUADRANT_SYNC, false);
        notifications.take_in_frame(&update).await.unwrap();
        fixture.folders.set(&settings::AUTO_QUADRANT_SYNC, true);
        notifications.take_in_frame(&update).await.unwrap();
        assert_eq!(minutes_synced(&fixture).await, 0);

        notifications.forget();
        notifications.take_in_frame(&update).await.unwrap();
        assert_eq!(minutes_synced(&fixture).await, 1);
    }

    #[tokio::test]
    async fn an_update_cut_off_by_a_quit_comes_again_at_the_next_start() {
        let fixture = Fixture::new();
        // Its modpack still has to be asked for, which is where it is cut off.
        let update = Notification {
            message: "{}".to_string(),
            ..pushed_after(1)
        };
        fixture.serve_history("access", &update);
        let [quit, next] = [(); 2].map(|()| notifications(&fixture.folders));
        let mut events = quit.events.subscribe();
        tokio::select! {
            biased;
            _ = events.recv() => {}
            _ = quit.catch_up() => panic!("the update waited for nothing"),
        }

        let mut events = next.events.subscribe();
        next.catch_up().await.unwrap();
        assert!(lists_the_cloud_pack_again(&mut events), "it is carried out");
        let cursor = next.saved_cursor().unwrap();
        assert_eq!(cursor.notification_id.as_deref(), Some("update"));
    }

    /// The user can then install it from the list of cloud packs, so that has to
    /// show it.
    #[tokio::test]
    async fn an_update_that_cant_be_applied_still_refreshes_the_cloud_packs() {
        let from_a_newer_quadrant = update_notification(
            "update",
            &SyncedModpack {
                name: PACK.to_string(),
                minecraft_version: "1.21.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: r#"[{"id":"new","source":"ModSource.future","downloadUrl":"https://x/new.jar"}]"#
                    .to_string(),
                owners: Vec::new(),
                last_synced: SYNCED_AT + 100,
                modpack_id: CLOUD_PACK.to_string(),
            },
        );
        let without_the_pack = Notification {
            message: "{}".to_string(),
            ..from_a_newer_quadrant.clone()
        };
        // The second one names its pack only by id, and asking for it fails.
        for update in [from_a_newer_quadrant, without_the_pack] {
            let fixture = Fixture::new();
            *fixture.cloud.lock().unwrap() = None;
            fixture.serve_history("access", &update);
            let notifications = notifications(&fixture.folders);
            let mut events = notifications.events.subscribe();

            notifications.catch_up().await.unwrap();

            assert!(lists_the_cloud_pack_again(&mut events));
            let cursor = notifications.saved_cursor().unwrap();
            assert_eq!(
                cursor.notification_id, None,
                "the next start tries it again"
            );
            let pack = fixture.folders.pack(PACK).await;
            assert_eq!(pack.last_synced, SYNCED_AT * 1000);
        }
    }
}
