//! Whether the launcher is shown, and whether it waits for a Quadrant ID. The
//! app, the command line and the host all ask here.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

use chrono::Utc;
use quadrant_core::{
    Result,
    error::ErrorCode,
    events::{HostEvent, LauncherAccess},
    launcher::instance::{Instance, InstanceList, Instances},
    ports::{EventSink as _, SettingsStore as _},
    settings::{INSTANCES_FOLDER, LAUNCHER_ONLY, Setting, Values},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    InstanceState, Launcher, lock, others::LOOK_AGAIN, record::Record, slot::is_installing,
};
use crate::{QuadrantHostOptions, config_store::ConfigStore, keyring::LAST_LOGIN};

/// The feature's name, as the server and `QUADRANT_FEATURES` say it.
const FEATURE: &str = "launcher";

/// After this many milliseconds the server is asked again, the next time that
/// it is looked at. While Quadrant runs, that is soon enough for once an hour.
const FRESH: i64 = 55 * 60 * 1000;

/// What the server last said that somebody has, so that a start begins with it.
/// It holds until the next sign-in after `login`, which can be another
/// account's.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Answer {
    login: Option<String>,
    features: Vec<String>,
    /// When it was asked, in unix milliseconds.
    at: i64,
}

impl From<Answer> for Value {
    fn from(answer: Answer) -> Self {
        serde_json::to_value(answer).unwrap_or_default()
    }
}

/// Whose features were asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeaturesOf {
    /// Whoever is signed in.
    Account,
    /// Everybody, which is only asked for and kept while nobody is signed in.
    All,
}

impl FeaturesOf {
    fn setting(self) -> Setting<Option<Answer>> {
        match self {
            Self::Account => Setting::new("accountFeatures", || None),
            Self::All => Setting::new("featuresOfAll", || None),
        }
    }

    /// The last answer, unless somebody has signed in since.
    fn kept(self, values: &Values) -> Option<Answer> {
        let answer = self.setting().read(values);
        answer.filter(|answer| answer.login == LAST_LOGIN.read(values))
    }
}

/// What there is of the launcher whatever is under way. Of somebody who is
/// signed in only the account's own answer counts.
fn granted(always_shown: bool, values: &Values) -> LauncherAccess {
    if always_shown {
        return LauncherAccess::Shown;
    }
    let names_it = |answer: Answer| names_it(&answer.features);
    match FeaturesOf::Account.kept(values).map(names_it) {
        Some(true) => LauncherAccess::Shown,
        Some(false) => LauncherAccess::Hidden,
        None if FeaturesOf::All.kept(values).is_some_and(names_it) => {
            LauncherAccess::NeedsQuadrantId
        }
        None => LauncherAccess::Hidden,
    }
}

pub(super) fn names_it(features: &[String]) -> bool {
    features.iter().any(|name| name == FEATURE)
}

impl QuadrantHostOptions {
    /// Whether [`Launcher::is_shown`] begins with yes on a host with these.
    /// Makes none, asks nobody and changes nothing. What can't be read counts
    /// as a no.
    pub fn shows_launcher(&self) -> bool {
        let config = self.data_dir.join(&self.config_store_name);
        let values = ConfigStore::read_values_from_disk(&config).unwrap_or_default();
        let folder = INSTANCES_FOLDER.read(&values).map(PathBuf::from);
        let chosen = Arc::new(move || Ok(folder.clone()));
        let instances = Instances::in_chosen(&self.data_dir, chosen);
        granted(names_it(&self.features), &values).is_shown() || is_busy(&instances)
    }
}

/// Whether a game or an install of an instance is under way in any process.
fn is_busy(instances: &Instances) -> bool {
    // An install ends once its game's record is there, so that comes second.
    let is_busy = |folder: &Path| is_installing(folder) || has_a_game(folder);
    let found = instances
        .list()
        .and_then(|list| any(instances, &list, is_busy));
    found.unwrap_or_else(|error| {
        log::warn!("Couldn't look for games that run: {error:#}");
        false
    })
}

/// Whether `is` holds for the run folder of one of `list`.
pub(super) fn any(
    instances: &Instances,
    list: &InstanceList,
    is: impl Fn(&Path) -> bool,
) -> Result<bool> {
    let ids = list.instances.iter().map(Instance::id);
    for id in ids.chain(list.unreadable.iter().map(String::as_str)) {
        if is(&instances.run_folder(id)?) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the game of this run folder runs, which another process may have
/// started.
pub(super) fn has_a_game(folder: &Path) -> bool {
    Record::read(folder).is_some_and(|record| record.is_running())
}

impl Launcher {
    /// What there is of the launcher: what the account has or, signed out, what
    /// everybody has. Something of it that is under way keeps it: a game the
    /// page it can be stopped on, and a copy too.
    pub fn access(&self) -> LauncherAccess {
        *lock(&self.inner.access)
    }

    /// Whether there is any of it, also while it needs a Quadrant ID.
    pub fn is_shown(&self) -> bool {
        self.access().is_shown()
    }

    /// Fails with [`ErrorCode::QuadrantIdNeeded`] while somebody has to sign in
    /// first. What starts a game or makes an instance begins with it.
    pub(crate) fn require_quadrant_id(&self) -> Result<()> {
        // Another process can have signed in or out.
        self.decide();
        match self.access() {
            LauncherAccess::NeedsQuadrantId => Err(ErrorCode::QuadrantIdNeeded.into()),
            LauncherAccess::Hidden | LauncherAccess::Shown => Ok(()),
        }
    }

    /// Whether the user only plays in Quadrant, so that there is no other
    /// launcher. Until Quadrant can start a game the setting has no effect: the
    /// others are the only way to play a modpack then.
    pub fn is_only(&self) -> bool {
        self.inner.is_only.load(Ordering::Relaxed)
    }

    /// Finds out [`Self::is_only`] as the settings are now, which another process
    /// can have changed, and tells if that changed.
    pub(crate) fn decide_only(&self) -> Result<bool> {
        let access = lock(&self.inner.access);
        let wanted = self.inner.config.get(&LAUNCHER_ONLY)?;
        Ok(self.set_only(*access, wanted))
    }

    fn set_only(&self, access: LauncherAccess, wanted: bool) -> bool {
        let now = wanted && access == LauncherAccess::Shown;
        if self.inner.is_only.swap(now, Ordering::Relaxed) != now {
            self.inner.events.publish(HostEvent::LauncherOnly(now));
        }
        now
    }

    /// The instances, for what lists them beside other game folders.
    pub(crate) fn shown_instances(&self) -> Option<&Instances> {
        self.is_shown().then_some(&self.inner.instances)
    }

    /// The instances even while nobody sees them, for keeping order in them.
    pub(crate) fn instances_for_maintenance(&self) -> &Instances {
        &self.inner.instances
    }

    /// Finds out what there is of it now, and tells if that changed.
    pub(crate) fn decide(&self) {
        let mut access = lock(&self.inner.access);
        let values = self.inner.config.entries().unwrap_or_default();
        let mut now = granted(self.inner.always_shown, &values);
        let mut is_others = false;
        if now == LauncherAccess::Hidden {
            let is_mine = self.has_a_job();
            is_others = !is_mine && is_busy(&self.inner.instances);
            if is_mine || is_others {
                now = LauncherAccess::Shown;
            }
        }
        if std::mem::replace(&mut *access, now) != now {
            self.inner.events.publish(HostEvent::LauncherShown(now));
        }
        self.set_only(now, LAUNCHER_ONLY.read(&values));
        drop(access);
        if is_others {
            self.decide_again();
        }
    }

    /// Decides again in a moment, since another process doesn't tell when it is
    /// done. The session's work can't look for that: it ends with the sign-in.
    fn decide_again(&self) {
        // The app has no runtime yet when it makes its host. It asks for the
        // account soon after, which decides too.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if self.inner.decides_again.swap(true, Ordering::Relaxed) {
            return;
        }
        let launcher = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(LOOK_AGAIN).await;
            launcher.inner.decides_again.store(false, Ordering::Relaxed);
            launcher.decide();
        });
    }

    /// Whether this process has a game or an install, also one that its files
    /// couldn't tell of.
    fn has_a_job(&self) -> bool {
        let jobs: Vec<_> = lock(&self.inner.jobs).values().cloned().collect();
        self.is_copying()
            || jobs
                .iter()
                .any(|job| *lock(&job.state) != InstanceState::Idle)
    }

    /// The answer that counts.
    fn answer(&self) -> Option<Answer> {
        let values = self.inner.config.entries().ok()?;
        let of_account = FeaturesOf::Account.kept(&values);
        of_account.or_else(|| FeaturesOf::All.kept(&values))
    }

    /// Whether the server said it lately.
    pub(crate) fn answer_is_fresh(&self) -> bool {
        let age = self
            .answer()
            .map(|answer| Utc::now().timestamp_millis() - answer.at);
        age.is_some_and(|age| (0..FRESH).contains(&age))
    }

    /// Keeps `features` as the server's answer about those `of` somebody, which
    /// was `asked` for at that time and after the sign-in `login`. Drops it if
    /// that is no longer the last one, if it isn't `still` for whoever is here,
    /// or if a later request was answered first.
    pub(crate) fn keep_answer(
        &self,
        of: FeaturesOf,
        login: Option<String>,
        asked: i64,
        features: &[String],
        still: impl FnOnce() -> bool,
    ) -> Result<()> {
        self.inner.config.edit(|values| {
            // One from the future is from before the clock was set back.
            let later = asked + 1..=Utc::now().timestamp_millis();
            let is_overtaken = of.kept(values).is_some_and(|last| later.contains(&last.at));
            // Signing out deletes the tokens before it forgets the answer.
            if LAST_LOGIN.read(values) == login && !is_overtaken && still() {
                let answer = Answer {
                    login,
                    features: features.to_vec(),
                    at: asked,
                };
                of.setting().write(values, Some(answer));
            }
        })
    }

    /// Forgets what the account had, now that nobody is signed in. What
    /// everybody had when that was last asked counts again until the server says
    /// more.
    pub(crate) fn forget_answer(&self) -> Result<()> {
        self.inner.config.edit(|values| {
            FeaturesOf::Account.setting().write(values, None);
            let of_all = FeaturesOf::All.setting();
            if let Some(last) = of_all.read(values) {
                let login = LAST_LOGIN.read(values);
                of_all.write(values, Some(Answer { login, ..last }));
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use httpmock::Method::{GET, POST};
    use quadrant_core::models::ModType;
    use tokio::sync::broadcast;

    use super::{
        LauncherAccess::{Hidden, NeedsQuadrantId, Shown},
        *,
    };
    use crate::{
        QuadrantHost,
        testing::{Fixture, Folders, PACK, next_event},
    };

    /// As a release starts.
    fn start(fixture: &Fixture) -> QuadrantHost {
        fixture.folders.host_with(&[])
    }

    fn is_shown(host: &QuadrantHost) -> bool {
        host.launcher().is_shown()
    }

    /// What was told so far.
    fn told(events: &mut broadcast::Receiver<HostEvent>) -> Vec<LauncherAccess> {
        let told = std::iter::from_fn(|| events.try_recv().ok());
        told.filter_map(|event| match event {
            HostEvent::LauncherShown(access) => Some(access),
            _ => None,
        })
        .collect()
    }

    async fn sign_in(host: &QuadrantHost) {
        host.oauth2_login("code".into(), "http://127.0.0.1:4000".into(), None)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_servers_last_answer_decides_at_once_and_at_the_next_start() {
        let fixture = Fixture::new();
        let host = start(&fixture);
        let mut events = host.subscribe_events();
        assert!(!is_shown(&host), "no server said anything yet");

        for (features, shows) in [
            (vec!["another"], false),
            (vec!["another", "launcher"], true),
            (vec![], false),
            (vec!["launcher"], true),
        ] {
            let mut account = fixture.serve_account("access", &features);
            host.get_account_info().await.unwrap();
            assert_eq!(is_shown(&host), shows, "{features:?}");
            assert_eq!(is_shown(&start(&fixture)), shows, "{features:?}");
            assert_eq!(host.options().shows_launcher(), shows, "{features:?}");
            account.delete();
        }
        assert_eq!(told(&mut events), [Shown, Hidden, Shown]);

        // The server is down now, which changes nothing.
        host.get_account_info().await.unwrap_err();
        assert!(is_shown(&host) && is_shown(&start(&fixture)));
    }

    #[tokio::test]
    async fn signing_out_forgets_the_answer() {
        let fixture = Fixture::new();
        fixture.serve_account("access", &["launcher"]);
        accept_sign_out(&fixture);
        let host = start(&fixture);
        host.get_account_info().await.unwrap();

        host.clear_account_token().await.unwrap();

        assert!(!is_shown(&host) && !is_shown(&start(&fixture)));
    }

    fn accept_sign_out(fixture: &Fixture) {
        fixture.server.mock(|when, then| {
            when.method(POST).path("/oauth2/revoke");
            then.status(200);
        });
    }

    fn access(host: &QuadrantHost) -> LauncherAccess {
        host.launcher().access()
    }

    #[tokio::test]
    async fn signed_out_it_waits_for_a_quadrant_id_once_everybody_has_it() {
        let fixture = Fixture::new();
        fixture.folders.delete_tokens();
        let host = start(&fixture);
        for (features, expected) in [
            (vec!["another"], Hidden),
            (vec!["another", "launcher"], NeedsQuadrantId),
            (vec![], Hidden),
            (vec!["launcher"], NeedsQuadrantId),
        ] {
            let mut of_all = fixture.serve_features_of_all(&features);
            make_the_answer_old(&fixture, FeaturesOf::All);
            let shows = host.is_launcher_shown().await;
            assert_eq!(access(&host), expected, "{features:?}");
            assert_eq!(access(&start(&fixture)), expected, "{features:?}");
            assert_eq!(shows, expected.is_shown());
            assert_eq!(host.options().shows_launcher(), shows);
            of_all.delete();
        }
        // It said so lately, and later it can't be reached.
        assert!(host.is_launcher_shown().await);
        make_the_answer_old(&fixture, FeaturesOf::All);
        fixture.server.mock(|when, then| {
            when.method(GET).path("/features");
            then.status(503);
        });
        assert!(host.is_launcher_shown().await);
        assert_eq!(access(&start(&fixture)), NeedsQuadrantId);
    }

    #[tokio::test]
    async fn of_a_signed_in_account_only_its_own_answer_counts() {
        let fixture = Fixture::new();
        fixture.folders.delete_tokens();
        fixture.serve_features_of_all(&["launcher"]);
        fixture.accept_sign_in("second-access");
        let host = start(&fixture);
        assert!(host.is_launcher_shown().await);

        let mut events = host.subscribe_events();
        let mut account = fixture.serve_account("second-access", &["launcher"]);
        sign_in(&host).await;
        // Not hidden in between.
        assert_eq!(told(&mut events), [Shown]);
        account.delete();
        fixture.serve_account("second-access", &["another"]);
        sign_in(&host).await;
        assert_eq!(access(&host), Hidden);
        assert_eq!(access(&start(&fixture)), Hidden);
    }

    /// Whose features the server can't tell just now.
    #[tokio::test]
    async fn an_answer_to_nobody_ends_with_a_sign_in_of_another_process() {
        let fixture = Fixture::new();
        fixture.folders.delete_tokens();
        fixture.serve_features_of_all(&["launcher"]);
        assert!(start(&fixture).is_launcher_shown().await);

        fixture.folders.store_tokens("third-access");
        fixture.folders.set(&LAST_LOGIN, Some("now".to_string()));
        let host = start(&fixture);
        assert_eq!(access(&host), Hidden);
        assert!(!host.is_launcher_shown().await);
        host.launcher().require_quadrant_id().unwrap();
    }

    #[tokio::test]
    async fn signing_out_leaves_what_everybody_has() {
        for is_online in [true, false] {
            let fixture = Fixture::new();
            fixture.serve_account("access", &["launcher"]);
            accept_sign_out(&fixture);
            // From before the sign-in.
            let old = FeaturesOf::All.setting();
            let answer = Answer {
                login: Some("before".to_string()),
                features: if is_online {
                    vec![]
                } else {
                    vec!["launcher".into()]
                },
                at: 0,
            };
            fixture.folders.set(&old, Some(answer));
            if is_online {
                fixture.serve_features_of_all(&["launcher"]);
            } else {
                fixture.server.mock(|when, then| {
                    when.method(GET).path("/features");
                    then.status(503);
                });
            }
            let host = start(&fixture);
            host.get_account_info().await.unwrap();
            let mut events = host.subscribe_events();
            host.clear_account_token().await.unwrap();
            // Not hidden in between.
            assert_eq!(told(&mut events), [NeedsQuadrantId], "{is_online}");
            assert_eq!(access(&start(&fixture)), NeedsQuadrantId);
        }
    }

    /// Another process signed out, or the server ended the session.
    #[tokio::test]
    async fn a_session_that_ended_forgets_the_answer() {
        let fixture = Fixture::new();
        fixture.serve_account("access", &["launcher"]);
        let host = start(&fixture);
        host.get_account_info().await.unwrap();
        let next = start(&fixture);
        fixture.folders.delete_tokens();

        host.get_account_info().await.unwrap_err();
        assert!(!is_shown(&host));
        next.stop_background_workers().await.unwrap();
        assert!(!is_shown(&next));
    }

    #[tokio::test]
    async fn only_the_next_accounts_own_answer_counts_for_it() {
        let fixture = Fixture::new();
        fixture.serve_account("access", &["launcher"]);
        fixture.accept_sign_in("second-access");
        let host = start(&fixture);
        host.get_account_info().await.unwrap();

        sign_in(&host).await;
        assert!(!is_shown(&host) && !is_shown(&start(&fixture)));

        fixture.serve_account("second-access", &["launcher"]);
        let mut events = host.subscribe_events();
        sign_in(&host).await;
        assert_eq!(told(&mut events), [Shown]);
        // The same account signs in once more.
        sign_in(&host).await;
        assert!(told(&mut events).is_empty());
        assert!(is_shown(&start(&fixture)));
    }

    #[tokio::test]
    async fn an_answer_that_comes_after_its_session_is_dropped() {
        let folders = Folders::new();
        let host = folders.host_with(&[]);
        let launcher = host.launcher();
        let keep = |login: Option<&str>, is_signed_in| {
            let features = ["launcher".to_string()];
            let (of, login) = (FeaturesOf::Account, login.map(str::to_string));
            launcher
                .keep_answer(of, login, 0, &features, || is_signed_in)
                .unwrap();
            launcher.answer().is_some()
        };
        assert!(!keep(None, false));
        folders.set(&LAST_LOGIN, Some("now".to_string()));
        assert!(!keep(None, true));
        assert!(keep(Some("now"), true));
    }

    #[tokio::test]
    async fn an_answer_that_was_overtaken_changes_nothing() {
        let fixture = Fixture::new();
        for (slow, quick) in [(["launcher"], ["another"]), (["another"], ["launcher"])] {
            let host = start(&fixture);
            let account = fixture.server.mock(|when, then| {
                when.method(GET).path("/account/info/get");
                then.status(200)
                    .delay(Duration::from_millis(600))
                    .json_body(Fixture::account_info("access", &slow));
            });
            let asks = tokio::spawn({
                let host = host.clone();
                async move { host.get_account_info().await }
            });
            while account.calls_async().await == 0 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            account.delete_async().await;
            let mut account = fixture.serve_account("access", &quick);
            host.get_account_info().await.unwrap();
            assert_eq!(is_shown(&host), quick == ["launcher"]);

            assert_eq!(asks.await.unwrap().unwrap().features, slow);
            assert_eq!(is_shown(&host), quick == ["launcher"]);
            assert_eq!(is_shown(&start(&fixture)), quick == ["launcher"]);
            account.delete();
        }
    }

    #[tokio::test]
    async fn a_command_asks_only_when_it_has_to() {
        let fixture = Fixture::new();
        let mut account = fixture.serve_account("access", &["launcher"]);
        assert!(start(&fixture).is_launcher_shown().await);
        assert!(start(&fixture).is_launcher_shown().await);
        assert_eq!(account.calls(), 1);

        account.delete();
        let account = fixture.serve_account("access", &[]);
        make_the_answer_old(&fixture, FeaturesOf::Account);
        assert!(!start(&fixture).is_launcher_shown().await);
        // It may have been turned on since.
        assert!(!start(&fixture).is_launcher_shown().await);
        assert_eq!(account.calls(), 2);
    }

    /// If there is one.
    fn make_the_answer_old(fixture: &Fixture, of: FeaturesOf) {
        let setting = of.setting();
        let edited = fixture.folders.config.edit(|values| {
            if let Some(mut answer) = setting.read(values) {
                answer.at -= FRESH;
                setting.write(values, Some(answer));
            }
        });
        edited.unwrap();
    }

    #[tokio::test]
    async fn while_quadrant_runs_it_asks_again_by_itself() {
        let fixture = Fixture::new();
        let mut account = fixture.serve_account("access", &[]);
        let host = start(&fixture);
        host.get_account_info().await.unwrap();
        account.delete();
        fixture.serve_account("access", &["launcher"]);
        make_the_answer_old(&fixture, FeaturesOf::Account);
        let mut events = host.subscribe_events();
        host.start_background_workers().await.unwrap();

        until_it_looks_again().await;
        let shown = |event: &HostEvent| *event == HostEvent::LauncherShown(Shown);
        next_event(&mut events, shown).await;
        host.stop_background_workers().await.unwrap();
    }

    /// The clock runs as fast as the workers can wait, until shortly before they
    /// look, since a request needs real time.
    async fn until_it_looks_again() {
        tokio::time::pause();
        tokio::time::sleep(Duration::from_secs(5 * 60 - 1)).await;
        tokio::time::resume();
    }

    #[tokio::test]
    async fn while_nobody_is_signed_in_it_asks_what_everybody_has() {
        let fixture = Fixture::new();
        fixture.folders.delete_tokens();
        let mut of_all = fixture.serve_features_of_all(&["launcher"]);
        let host = start(&fixture);
        let mut events = host.subscribe_events();
        let follows = tokio::spawn({
            let host = host.clone();
            async move { host.follow_features_of_all().await }
        });
        // As the app does once it found nobody signed in.
        host.stop_background_workers().await.unwrap();
        let is = |expected| move |event: &HostEvent| *event == HostEvent::LauncherShown(expected);
        next_event(&mut events, is(NeedsQuadrantId)).await;

        // Fewer people have it again.
        of_all.delete();
        fixture.serve_features_of_all(&[]);
        make_the_answer_old(&fixture, FeaturesOf::All);
        until_it_looks_again().await;
        next_event(&mut events, is(Hidden)).await;
        follows.abort();
    }

    /// Its folders are left as they are.
    #[test]
    fn a_hidden_instance_is_no_place_to_install_to() {
        let folders = Folders::new();
        folders.write_pack(&[]);
        let shown = folders.host();
        let instance = shown.launcher().for_modpack(PACK).unwrap();
        let location = format!("instance:{}", instance.id());
        let locations = |host: &QuadrantHost| host.get_installed_content(false).unwrap().len();
        let folder = |host: &QuadrantHost| host.content_folder(&location, ModType::ShaderPack);

        let hidden = folders.host_with(&[]);
        assert_eq!((locations(&shown), locations(&hidden)), (2, 1));
        assert!(folder(&shown).is_ok());
        assert_eq!(
            folder(&hidden).unwrap_err().to_string(),
            "errorInvalidRequest"
        );
    }
}
