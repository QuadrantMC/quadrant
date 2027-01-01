//! Signing in and out, and the background work for whoever is signed in.

use std::{sync::Arc, time::Duration};

use quadrant_core::{
    Result,
    account::{id::AccountInfo, quadrant_settings_sync::SettingsPull},
    error::is_signed_out,
    events::HostEvent,
    ports::{EventSink as _, SettingsStore as _},
    settings,
};
#[cfg(feature = "launcher")]
use tokio::sync::Notify;
use tokio::{sync::Mutex, task::JoinHandle, time::interval};
use uuid::Uuid;

use crate::{
    config_store::ConfigStore,
    events::Events,
    features::{Features, FeaturesOf},
    keyring::{Account, LAST_LOGIN},
    library::LibrarySync,
    notifications::Notifications,
};
#[cfg(feature = "launcher")]
use crate::{launcher::Launcher, minecraft::Minecraft};

const SETTINGS_SYNC_INTERVAL: Duration = Duration::from_secs(120);
/// How often the background work checks whether the access token is there and
/// due for a proactive refresh. Refresh timing is governed by the stored
/// deadline, not this interval, so a short poll just bounds how late a refresh
/// can fire.
const TOKEN_CHECK_INTERVAL: Duration = Duration::from_secs(60);

/// How often it is looked whether the last answer about the features is too
/// old.
const FEATURES_CHECK_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// How long signing out waits to hear which features everybody has.
#[cfg(feature = "launcher")]
const FEATURES_TIMEOUT: Duration = Duration::from_secs(5);

/// Whoever is signed in on this computer.
pub(crate) struct Session {
    account: Arc<Account>,
    config: ConfigStore,
    events: Events,
    notifications: Arc<Notifications>,
    features: Arc<Features>,
    library: Arc<LibrarySync>,
    #[cfg(feature = "launcher")]
    minecraft: Arc<Minecraft>,
    #[cfg(feature = "launcher")]
    launcher: Launcher,
    /// Told that nobody is signed in, for [`Self::follow_features_of_all`].
    #[cfg(feature = "launcher")]
    signed_out: Notify,
    /// The background work while it runs. Signing in or out replaces it, so
    /// nothing of one account reaches the next.
    work: Mutex<Option<JoinHandle<()>>>,
}

impl Session {
    #[cfg_attr(feature = "launcher", expect(clippy::too_many_arguments))]
    pub(crate) fn new(
        account: Arc<Account>,
        config: ConfigStore,
        events: Events,
        notifications: Arc<Notifications>,
        features: Arc<Features>,
        library: Arc<LibrarySync>,
        #[cfg(feature = "launcher")] minecraft: Arc<Minecraft>,
        #[cfg(feature = "launcher")] launcher: Launcher,
    ) -> Self {
        let list = Arc::downgrade(&notifications);
        features.follow(move || {
            if let Some(list) = list.upgrade() {
                list.show_again();
            }
        });
        Self {
            account,
            config,
            events,
            notifications,
            features,
            library,
            #[cfg(feature = "launcher")]
            minecraft,
            #[cfg(feature = "launcher")]
            launcher,
            #[cfg(feature = "launcher")]
            signed_out: Notify::new(),
            work: Mutex::default(),
        }
    }

    pub(crate) async fn start_work(self: &Arc<Self>) {
        let mut work = self.work.lock().await;
        if work.is_none() {
            *work = Some(self.spawn_work());
        }
    }

    /// The app also calls this when it finds nobody signed in, at its start or
    /// before the work noticed. Then what is kept of the account goes too.
    pub(crate) async fn stop_work(&self) {
        let mut work = self.work.lock().await;
        end(&mut work).await;
        self.notifications.clear();
        if self.forget_once_signed_out() {
            #[cfg(feature = "launcher")]
            self.signed_out.notify_one();
        }
    }

    fn is_signed_out(&self) -> bool {
        matches!(self.account.is_signed_in(), Ok(false))
    }

    /// Returns whether nobody is signed in. While someone is, a key here may be
    /// the one of another process's sign-in.
    fn forget_once_signed_out(&self) -> bool {
        if !self.is_signed_out() {
            return false;
        }
        if let Err(error) = self.forget_account() {
            log::warn!("Couldn't forget the last account: {error:#}");
        }
        true
    }

    fn forget_account(&self) -> Result<()> {
        #[cfg(feature = "launcher")]
        let forgotten = self.minecraft.forget();
        #[cfg(feature = "launcher")]
        let forgotten = forgotten.and(self.launcher.fall_back_to_all());
        #[cfg(not(feature = "launcher"))]
        let forgotten = Ok(());
        let forgotten = forgotten.and(self.features.forget());
        self.decide_what_is_shown();
        forgotten
    }

    fn decide_what_is_shown(&self) {
        #[cfg(feature = "launcher")]
        self.launcher.decide();
        #[cfg(not(feature = "launcher"))]
        self.features.decide(false);
    }

    /// Asks the server for the account, and keeps which features it has.
    pub(crate) async fn account_info(&self) -> Result<AccountInfo> {
        let login = self.config.get(&LAST_LOGIN);
        let asked = chrono::Utc::now().timestamp_millis();
        let answer = self.account.get_account_info().await;
        let is_signed_in = || self.account.is_signed_in().unwrap_or(false);
        let kept = match &answer {
            Ok(info) => login.and_then(|login| {
                let (of, features) = (FeaturesOf::ACCOUNT, &info.features);
                self.features.keep(of, login, asked, features, is_signed_in)
            }),
            Err(error) => {
                if is_signed_out(error) {
                    self.forget_once_signed_out();
                }
                Ok(())
            }
        };
        if let Err(error) = kept {
            log::warn!("Couldn't keep which features the account has: {error:#}");
        }
        self.decide_what_is_shown();
        answer
    }

    /// Asks the server which features everybody has, and keeps them unless
    /// somebody has signed in meanwhile.
    #[cfg(feature = "launcher")]
    async fn features_of_all(&self) -> Result<()> {
        let login = self.config.get(&LAST_LOGIN)?;
        let asked = chrono::Utc::now().timestamp_millis();
        let features = self.account.get_features_of_all().await?;
        self.keep_features_of_all(login, asked, &features)
    }

    #[cfg(feature = "launcher")]
    fn keep_features_of_all(
        &self,
        login: Option<String>,
        asked: i64,
        features: &[String],
    ) -> Result<()> {
        let of = FeaturesOf::ALL;
        let still = || self.is_signed_out();
        let kept = self.features.keep(of, login, asked, features, still);
        self.launcher.decide();
        kept
    }

    /// Asks the server what whoever is here has: the account, or everybody while
    /// nobody is signed in.
    #[cfg(feature = "launcher")]
    pub(crate) async fn ask_for_features(&self) -> Result<()> {
        match self.account_info().await {
            Err(error) if is_signed_out(&error) => self.features_of_all().await,
            answer => answer.map(drop),
        }
    }

    /// Follows which features everybody has while nobody is signed in, until it
    /// is dropped. It asks whenever [`Self::stop_work`] found nobody and when
    /// the last answer is old.
    #[cfg(feature = "launcher")]
    pub(crate) async fn follow_features_of_all(&self) {
        loop {
            let told = tokio::time::timeout(FEATURES_CHECK_INTERVAL, self.signed_out.notified());
            let is_told = told.await.is_ok();
            // Another process can have asked, or have started something.
            self.launcher.decide();
            if (is_told || !self.launcher.answer_is_fresh())
                && self.is_signed_out()
                && let Err(error) = self.features_of_all().await
            {
                log::warn!("Couldn't ask which features everybody has: {error:#}");
            }
        }
    }

    /// Follows which features the account has. The app also asks for the
    /// account by itself, after which nothing is asked here for a while.
    async fn keep_features_fresh(&self) {
        loop {
            tokio::time::sleep(FEATURES_CHECK_INTERVAL).await;
            // Another process can have asked, or have started something.
            self.decide_what_is_shown();
            if !self.features.is_fresh()
                && let Err(error) = self.account_info().await
            {
                log::warn!("Couldn't ask which features the account has: {error:#}");
            }
        }
    }

    /// Asks the server to end the session, then deletes the local tokens. A
    /// server that can't be reached or refuses doesn't keep the user signed in
    /// here.
    pub(crate) async fn sign_out(self: &Arc<Self>) -> Result<()> {
        let mut work = self.work.lock().await;
        let was_working = end(&mut work).await;
        self.notifications.forget();
        self.library.sync_in_time().await;
        #[cfg(not(feature = "launcher"))]
        let signed_out = self.account.sign_out().await.and(self.forget_account());
        #[cfg(feature = "launcher")]
        let signed_out = {
            self.minecraft.send_deleted_skins().await;
            // Known by the time that the account's own features go, so that a
            // launcher which everybody has isn't gone for a moment.
            let asked = chrono::Utc::now().timestamp_millis();
            let of_all = self.account.get_features_of_all();
            let of_all = tokio::time::timeout(FEATURES_TIMEOUT, of_all);
            let (signed_out, of_all) = tokio::join!(self.account.sign_out(), of_all);
            if let Ok(Ok(features)) = of_all
                && let Err(error) = self
                    .config
                    .get(&LAST_LOGIN)
                    .and_then(|login| self.keep_features_of_all(login, asked, &features))
            {
                log::warn!("Couldn't keep which features everybody has: {error:#}");
            }
            signed_out.and(self.forget_account())
        };
        self.library.stopped();
        if was_working {
            *work = Some(self.spawn_work());
        }
        signed_out
    }

    /// Finishes a sign-in with the code the browser came back with.
    pub(crate) async fn sign_in(
        self: &Arc<Self>,
        code: &str,
        redirect_uri: &str,
        code_verifier: Option<&str>,
    ) -> Result<()> {
        self.account
            .log_in(code, redirect_uri, code_verifier)
            .await?;
        let login = Uuid::now_v7().to_string();
        let signed_in = self.config.edit(|values| {
            LAST_LOGIN.write(values, Some(login));
            // Whoever signs in now may be somebody else, whom nobody asked yet
            // whether others may see their IP address.
            #[cfg(feature = "launcher")]
            values.remove(settings::PLAY_DIRECTLY.key);
        });
        if let Err(error) = signed_in {
            log::warn!("Couldn't tell other Quadrant processes about the sign-in: {error:#}");
        }
        self.library.stopped();
        #[cfg(feature = "launcher")]
        if let Err(error) = self.minecraft.forget() {
            log::warn!("Couldn't delete the last account's Minecraft key: {error:#}");
        }
        let mut work = self.work.lock().await;
        let was_working = end(&mut work).await;
        self.notifications.forget();
        // Before anybody hears of the sign-in, so that the next account, or the
        // same one again, starts with what it has.
        if let Err(error) = self.account_info().await {
            log::warn!("Couldn't ask which features the account has: {error:#}");
        }
        if was_working {
            *work = Some(self.spawn_work());
        }
        drop(work);
        self.events.publish(HostEvent::AccountChanged);
        Ok(())
    }

    fn spawn_work(self: &Arc<Self>) -> JoinHandle<()> {
        let session = Arc::clone(self);
        tokio::spawn(async move {
            tokio::join!(session.work(), session.library.keep_tidy());
        })
    }

    /// Works for whoever is signed in. That can also change without a call
    /// here, when the refresh token is refused or another Quadrant process
    /// signs in or out. Whichever loop notices first ends all of them. One task
    /// runs them, so ending it leaves none of them behind.
    async fn work(&self) {
        loop {
            while !self.account.is_signed_in().unwrap_or(false) {
                tokio::time::sleep(TOKEN_CHECK_INTERVAL).await;
            }
            tokio::select! {
                () = self.notifications.watch() => {}
                () = self.keep_settings_synced() => {}
                () = self.library.keep_synced() => {}
                () = self.keep_token_fresh() => {}
                () = self.keep_features_fresh() => {}
            }
            log::info!("The session has ended");
            self.notifications.forget();
            self.forget_once_signed_out();
            self.events.publish(HostEvent::AccountChanged);
        }
    }

    async fn keep_settings_synced(&self) {
        let mut interval = interval(SETTINGS_SYNC_INTERVAL);
        loop {
            interval.tick().await;
            if let Err(error) = self.sync_settings().await {
                log::warn!("Settings sync worker failed: {error:#}");
            }
        }
    }

    async fn sync_settings(&self) -> Result<()> {
        if !self.config.get(&settings::SYNC_SETTINGS)? {
            return Ok(());
        }
        let pull = self
            .account
            .get_quadrant_settings(&self.config, &self.events)
            .await?;
        match pull {
            SettingsPull::LocalNewer | SettingsPull::NoRemote => {
                self.account.submit_quadrant_settings(&self.config).await
            }
            SettingsPull::UpToDate | SettingsPull::Applied => Ok(()),
        }
    }

    /// Keeps the access token fresh in the background so token-dependent actions
    /// never fire with an expired token. The first tick fires immediately, so a
    /// token that expired while the app was closed is refreshed on startup.
    ///
    /// Returns once the account is gone or another process signed in. Any
    /// request can find the refresh token refused, so each round looks for the
    /// tokens as well.
    async fn keep_token_fresh(&self) {
        let mut interval = interval(TOKEN_CHECK_INTERVAL);
        let mut failures = 0;
        let mut ticks_to_skip = 0;
        let last_login = || self.config.get(&LAST_LOGIN).ok();
        let login = last_login();
        loop {
            interval.tick().await;
            let signed_in_elsewhere = last_login().is_some_and(|last| Some(last) != login);
            if signed_in_elsewhere || matches!(self.account.is_signed_in(), Ok(false)) {
                return;
            }
            if ticks_to_skip > 0 {
                ticks_to_skip -= 1;
                continue;
            }
            match self.refresh_token_if_due().await {
                Ok(()) => failures = 0,
                Err(error) if is_signed_out(&error) => return,
                Err(error) => {
                    failures += 1;
                    ticks_to_skip = ticks_to_skip_after(failures);
                    log::warn!("Proactive token refresh worker failed: {error:#}");
                }
            }
        }
    }

    /// Refreshes the access token when its recorded deadline has passed and
    /// signals the frontend to re-read account state. A no-op when the user is
    /// signed out or the token is not yet due.
    async fn refresh_token_if_due(&self) -> Result<()> {
        if self.account.needs_refresh()? {
            self.account.refresh().await?;
            self.events.publish(HostEvent::AccountChanged);
        }
        Ok(())
    }
}

/// Ends the background work and returns whether it ran. Nothing of it runs
/// anymore then, so nothing can store or show something of its account
/// afterwards.
async fn end(work: &mut Option<JoinHandle<()>>) -> bool {
    let Some(work) = work.take() else {
        return false;
    };
    work.abort();
    let _ = work.await;
    true
}

/// After `failures` refreshes in a row failed, how many checks to let pass
/// before the next try: 1, 3, 7, ... up to 31, so an unreachable server is
/// asked at most every 32 minutes instead of every minute.
fn ticks_to_skip_after(failures: u32) -> u32 {
    (1 << failures.min(5)) - 1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{
        CLOUD_PACK, Fixture, PACK, SYNCED_AT, jar, next_event, update_notification,
    };
    use httpmock::Method::{GET, POST};
    use quadrant_core::{
        account::quadrant_sync::SyncedModpack,
        fs::sha512_hex,
        models::{InstalledMod, ModLoader, ModSource},
        ports::SecretStore as _,
    };
    use serde_json::{Value, json};
    use tokio::sync::broadcast;

    async fn account_changed(events: &mut broadcast::Receiver<HostEvent>) {
        next_event(events, |event| *event == HostEvent::AccountChanged).await;
    }

    /// The ids of the notifications the frontend is told to show next.
    async fn next_shown(events: &mut broadcast::Receiver<HostEvent>) -> Vec<String> {
        let shown = |event: &HostEvent| matches!(event, HostEvent::NotificationsChanged(_));
        let HostEvent::NotificationsChanged(shown) = next_event(events, shown).await else {
            unreachable!();
        };
        shown
            .into_iter()
            .map(|notification| notification.notification_id)
            .collect()
    }

    /// How far the notifications were fetched, for the next start of Quadrant.
    fn place_in_the_history(fixture: &Fixture) -> Option<Value> {
        let stored = fixture
            .host
            .get_config_value("notificationCursorNotificationId");
        stored.unwrap()
    }

    #[test]
    fn failed_token_refreshes_back_off() {
        let skipped: Vec<_> = (1..=7).map(ticks_to_skip_after).collect();
        assert_eq!(skipped, [1, 3, 7, 15, 31, 31, 31]);
    }

    #[tokio::test]
    async fn the_next_account_starts_without_anything_of_the_last_one() {
        for signs_out_first in [true, false] {
            let fixture = Fixture::new();
            let host = &fixture.host;
            fixture.serve_notification("access", "first account's");
            fixture.serve_notification("second-access", "second account's");
            fixture.accept_sign_in("second-access");
            fixture.server.mock(|when, then| {
                when.method(POST).path("/oauth2/revoke");
                then.status(200);
            });
            // Nothing of the second account may be shown before this is over.
            fixture.server.mock(|when, then| {
                when.method(GET).path("/account/info/get");
                then.status(404).delay(Duration::from_millis(300));
            });

            let mut events = host.subscribe_events();
            host.start_background_workers().await.unwrap();
            assert_eq!(next_shown(&mut events).await, ["first account's"]);

            if signs_out_first {
                host.clear_account_token().await.unwrap();
                assert!(next_shown(&mut events).await.is_empty());
                assert_eq!(place_in_the_history(&fixture), None);
            }
            host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
                .await
                .unwrap();

            // An account without notifications would show nothing itself.
            assert!(next_shown(&mut events).await.is_empty());
            account_changed(&mut events).await;
            assert_eq!(next_shown(&mut events).await, ["second account's"]);
            host.stop_background_workers().await.unwrap();
        }
    }

    #[cfg(feature = "launcher")]
    #[tokio::test]
    async fn nobody_connects_directly_because_the_last_account_agreed() {
        for signs_out_first in [true, false] {
            let fixture = Fixture::new();
            let host = &fixture.host;
            fixture.accept_sign_in("second-access");
            fixture.server.mock(|when, then| {
                when.method(POST).path("/oauth2/revoke");
                then.status(200);
            });
            let agree = |values: &mut _| settings::PLAY_DIRECTLY.write(values, true);
            host.change_settings(agree).unwrap();
            if signs_out_first {
                host.clear_account_token().await.unwrap();
            }
            host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
                .await
                .unwrap();

            // Without an answer the app asks.
            let values = host.config_values().unwrap();
            assert!(!values.contains_key(settings::PLAY_DIRECTLY.key));
        }
    }

    #[tokio::test]
    async fn stopping_the_workers_keeps_the_place_in_the_notifications() {
        let fixture = Fixture::new();
        fixture.serve_notification("access", "seen");
        let mut events = fixture.host.subscribe_events();
        fixture.host.start_background_workers().await.unwrap();
        next_shown(&mut events).await;

        fixture.host.stop_background_workers().await.unwrap();

        assert_eq!(place_in_the_history(&fixture), Some(json!("seen")));
    }

    /// The app stops the workers once it finds nobody signed in, which can be
    /// before they do.
    #[tokio::test]
    async fn workers_started_again_show_nothing_from_before() {
        let fixture = Fixture::new();
        fixture.serve_notification("access", "first account's");
        fixture.serve_notification("second-access", "second account's");
        fixture.accept_sign_in("second-access");
        let mut events = fixture.host.subscribe_events();
        fixture.host.start_background_workers().await.unwrap();
        next_shown(&mut events).await;
        fixture.host.stop_background_workers().await.unwrap();

        let other_process = fixture.folders.host();
        other_process
            .oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
            .await
            .unwrap();
        fixture.host.start_background_workers().await.unwrap();

        assert_eq!(next_shown(&mut events).await, ["second account's"]);
    }

    #[tokio::test]
    async fn a_token_that_is_due_is_refreshed_without_a_request_needing_it() {
        let fixture = Fixture::new();
        fixture.accept_sign_in_with("refresh_token=refresh", "new-access");
        let secrets = fixture.folders.secrets();
        secrets.set_secret("accountTokenRefreshAt", "0").unwrap();

        let mut events = fixture.host.subscribe_events();
        fixture.host.start_background_workers().await.unwrap();
        account_changed(&mut events).await;

        let token = secrets.get_secret("accountToken").unwrap();
        assert_eq!(token.as_deref(), Some("new-access"));
    }

    #[tokio::test]
    async fn settings_changed_here_are_pushed_to_the_cloud() {
        let fixture = Fixture::new();
        fixture.server.mock(|when, then| {
            when.method(GET).path("/quadrant/settings_sync/get");
            then.status(200).json_body(json!({
                "settings": "{}",
                "sync_date": "2020-01-01T00:00:00+00:00",
            }));
        });
        let push = fixture.server.mock(|when, then| {
            when.method(POST).path("/quadrant/settings_sync/submit");
            then.status(200);
        });
        fixture
            .host
            .set_config_value("silentNews", json!(true))
            .unwrap();

        fixture.host.start_background_workers().await.unwrap();
        let pushed = async {
            while push.calls_async().await == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let pushed = tokio::time::timeout(Duration::from_secs(90), pushed);
        pushed.await.expect("no push");
    }

    #[tokio::test]
    async fn a_refused_token_refresh_ends_the_session() {
        let fixture = Fixture::new();
        fixture.serve_notification("access", "seen");
        fixture.server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(400)
                .json_body(json!({ "error": "invalid_grant" }));
        });
        let mut events = fixture.host.subscribe_events();
        fixture.host.start_background_workers().await.unwrap();
        next_shown(&mut events).await;
        fixture.host.stop_background_workers().await.unwrap();

        fixture
            .folders
            .secrets()
            .set_secret("accountTokenRefreshAt", "0")
            .unwrap();
        fixture.host.start_background_workers().await.unwrap();
        account_changed(&mut events).await;

        assert_eq!(place_in_the_history(&fixture), None);
    }

    /// The app stops the workers once it finds nobody signed in, at its start
    /// too, and never starts them for a signed-out user.
    #[cfg(feature = "launcher")]
    #[tokio::test]
    async fn a_session_the_server_ended_leaves_no_minecraft_key() {
        let fixture = Fixture::new();
        fixture.server.mock(|when, then| {
            when.method(POST).path("/oauth2/token");
            then.status(400)
                .json_body(json!({ "error": "invalid_grant" }));
        });
        let secrets = fixture.folders.secrets();
        let id = "8b0f2c5e-6f0e-4a53-9d0a-0c5b9a1d7e42";
        let entry = format!("minecraftDataKey-{id}");
        let has_key = || secrets.get_secret(&entry).unwrap().is_some();
        let keep_key = || {
            let known = settings::Setting::<Value>::new("minecraftAccounts", || Value::Null);
            fixture.folders.set(&known, json!([id]));
            secrets.set_secret(&entry, "user-1/id:key").unwrap()
        };
        let host = &fixture.host;

        keep_key();
        host.start_background_workers().await.unwrap();
        host.stop_background_workers().await.unwrap();
        assert!(has_key(), "someone is still signed in");

        host.start_background_workers().await.unwrap();
        host.account().refresh().await.unwrap_err();
        host.stop_background_workers().await.unwrap();
        assert!(!has_key());

        // `quadrantmc` found it out while the app was closed.
        keep_key();
        let started_again = fixture.folders.host();
        started_again.stop_background_workers().await.unwrap();
        assert!(!has_key());
    }

    /// `quadrantmc` shares the keyring and tells a running app nothing.
    #[tokio::test]
    async fn the_workers_follow_another_process_that_signs_out_and_in() {
        let fixture = Fixture::new();
        fixture.serve_notification("access", "first account's");
        fixture.serve_notification("second-access", "second account's");
        let mut events = fixture.host.subscribe_events();
        fixture.host.start_background_workers().await.unwrap();
        next_shown(&mut events).await;

        fixture.folders.delete_tokens();
        // The clock now runs as fast as the workers can wait.
        tokio::time::pause();
        account_changed(&mut events).await;
        assert_eq!(place_in_the_history(&fixture), None);

        fixture.folders.store_tokens("second-access");
        tokio::time::advance(Duration::from_secs(60)).await;
        tokio::time::resume();
        assert_eq!(next_shown(&mut events).await, ["second account's"]);
    }

    /// The workers never find the keyring empty then.
    #[tokio::test]
    async fn the_workers_follow_another_process_that_only_signs_in() {
        let fixture = Fixture::new();
        fixture.serve_notification("access", "first account's");
        fixture.serve_notification("second-access", "second account's");
        fixture.accept_sign_in("second-access");
        let mut events = fixture.host.subscribe_events();
        fixture.host.start_background_workers().await.unwrap();
        assert_eq!(next_shown(&mut events).await, ["first account's"]);

        let other_process = fixture.folders.host();
        other_process
            .oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
            .await
            .unwrap();
        // The clock now runs as fast as the workers can wait.
        tokio::time::pause();
        assert!(next_shown(&mut events).await.is_empty());
        account_changed(&mut events).await;
        tokio::time::resume();

        assert_eq!(next_shown(&mut events).await, ["second account's"]);
    }

    /// The workers notice another process's sign-in only within a minute. Their
    /// connection drops here every time, so they ask for notifications before that.
    #[tokio::test]
    async fn notifications_of_two_accounts_are_never_shown_together() {
        let fixture = Fixture::new();
        fixture.serve_notification("access", "first account's");
        fixture.serve_notification("second-access", "second account's");
        fixture.accept_sign_in("second-access");
        let mut events = fixture.host.subscribe_events();
        fixture.host.start_background_workers().await.unwrap();
        assert_eq!(next_shown(&mut events).await, ["first account's"]);

        let other_process = fixture.folders.host();
        other_process
            .oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
            .await
            .unwrap();

        assert!(next_shown(&mut events).await.is_empty());
        account_changed(&mut events).await;
        assert_eq!(next_shown(&mut events).await, ["second account's"]);
    }

    #[tokio::test]
    async fn an_update_signing_out_interrupts_is_made_after_the_next_sign_in() {
        let fixture = Fixture::new();
        let host = &fixture.host;
        let jar = jar();
        let sha512 = sha512_hex(&jar);
        let route = format!("/quadrant/uploads/files/{sha512}/mine.jar");
        let download_url = fixture.server.url(&route);
        fixture.server.mock(|when, then| {
            when.method(GET).path("/quadrant/uploads");
            then.status(200).json_body(json!({
                "can_upload": true,
                "limits": { "max_file_size": 1000, "max_file_count": 5, "max_total_size": 1000 },
                "usage": { "file_count": 1, "total_size": jar.len() },
                "files": [{
                    "id": "upload-1",
                    "sha512": sha512,
                    "size": jar.len(),
                    "file_name": "mine.jar",
                    "created_at": "2026-12-18T00:00:00Z",
                    "download_url": download_url,
                }],
            }));
        });
        let uploaded = InstalledMod {
            name: "mine.jar".to_string(),
            sha512: Some(sha512.clone()),
            ..InstalledMod::minimal(sha512.clone(), ModSource::Quadrant, download_url)
        };
        let update = update_notification(
            "update",
            &SyncedModpack {
                name: PACK.to_string(),
                minecraft_version: "1.21.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: serde_json::to_string(&[uploaded]).unwrap(),
                owners: Vec::new(),
                last_synced: SYNCED_AT + 100,
                modpack_id: CLOUD_PACK.to_string(),
            },
        );
        for token in ["access", "second-access"] {
            fixture.serve_history(token, &update);
        }
        fixture.accept_sign_in("second-access");
        let serve_jar = |delay| {
            fixture.server.mock(|when, then| {
                when.method(GET).path(&route);
                then.status(200).delay(delay).body(&jar);
            })
        };

        let mut stalled = serve_jar(Duration::from_secs(5));
        host.start_background_workers().await.unwrap();
        while stalled.calls_async().await == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        host.clear_account_token().await.unwrap();
        stalled.delete();
        serve_jar(Duration::ZERO);
        let interrupted = fixture.folders.pack(PACK).await;
        assert_eq!(interrupted.last_synced, SYNCED_AT * 1000);
        assert_eq!(interrupted.mods[0].id, "kept");

        let mut events = host.subscribe_events();
        host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
            .await
            .unwrap();
        next_event(&mut events, |event| {
            matches!(event, HostEvent::SyncedModpacksChanged { .. })
        })
        .await;
        let updated = fixture.folders.pack(PACK).await;
        assert_eq!(updated.last_synced, (SYNCED_AT + 100) * 1000);
        assert_eq!(updated.mods[0].id, sha512);
    }
}
