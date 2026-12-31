//! Whether the launcher is shown. The app, the command line and the host all
//! ask here.

use std::{
    path::{Path, PathBuf},
    sync::{Arc, atomic::Ordering},
};

use chrono::Utc;
use quadrant_core::{
    Result,
    events::HostEvent,
    launcher::instance::{Instance, InstanceList, Instances},
    ports::{EventSink as _, SettingsStore as _},
    settings::{INSTANCES_FOLDER, Setting, Values},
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

/// What the server last said the account has, so that a start begins with it.
/// Another sign-in than `login` can be another account's.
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

const ANSWER: Setting<Option<Answer>> = Setting::new("accountFeatures", || None);

/// The last answer, unless it was to another sign-in.
fn kept(values: &Values) -> Option<Answer> {
    let answer = ANSWER.read(values);
    answer.filter(|answer| answer.login == LAST_LOGIN.read(values))
}

/// Whether the launcher is shown whatever is under way.
fn is_granted(always_shown: bool, values: &Values) -> bool {
    always_shown || kept(values).is_some_and(|answer| names_it(&answer.features))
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
        is_granted(names_it(&self.features), &values) || is_busy(&instances)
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
    /// Whether the account has the launcher, or something of it is under way:
    /// a game keeps the page it can be stopped on, and a copy too.
    pub fn is_shown(&self) -> bool {
        *lock(&self.inner.shown)
    }

    /// The instances, for what lists them beside other game folders.
    pub(crate) fn shown_instances(&self) -> Option<&Instances> {
        self.is_shown().then_some(&self.inner.instances)
    }

    /// Finds out whether it is shown now, and tells if that changed.
    pub(crate) fn decide(&self) {
        let mut shown = lock(&self.inner.shown);
        let values = self.inner.config.entries().unwrap_or_default();
        let is_settled = is_granted(self.inner.always_shown, &values) || self.has_a_job();
        let is_others = !is_settled && is_busy(&self.inner.instances);
        let now = is_settled || is_others;
        if std::mem::replace(&mut *shown, now) != now {
            self.inner.events.publish(HostEvent::LauncherShown(now));
        }
        drop(shown);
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

    fn answer(&self) -> Option<Answer> {
        kept(&self.inner.config.entries().ok()?)
    }

    /// Whether the server said it lately.
    pub(crate) fn answer_is_fresh(&self) -> bool {
        let age = self
            .answer()
            .map(|answer| Utc::now().timestamp_millis() - answer.at);
        age.is_some_and(|age| (0..FRESH).contains(&age))
    }

    /// Keeps `features` as the server's answer to the sign-in `login`, which was
    /// `asked` for at that time, unless the sign-in has ended meanwhile or a
    /// later request was answered first.
    pub(crate) fn keep_answer(
        &self,
        login: Option<String>,
        asked: i64,
        features: &[String],
        is_signed_in: impl FnOnce() -> bool,
    ) -> Result<()> {
        self.inner.config.edit(|values| {
            // One from the future is from before the clock was set back.
            let later = asked + 1..=Utc::now().timestamp_millis();
            let is_overtaken = kept(values).is_some_and(|last| later.contains(&last.at));
            // Signing out deletes the tokens before it forgets the answer.
            if LAST_LOGIN.read(values) == login && !is_overtaken && is_signed_in() {
                let answer = Answer {
                    login,
                    features: features.to_vec(),
                    at: asked,
                };
                ANSWER.write(values, Some(answer));
            }
        })
    }

    pub(crate) fn forget_answer(&self) -> Result<()> {
        self.inner.config.edit(|values| ANSWER.write(values, None))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use httpmock::Method::{GET, POST};
    use quadrant_core::models::ModType;
    use tokio::sync::broadcast;

    use super::*;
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
    fn told(events: &mut broadcast::Receiver<HostEvent>) -> Vec<bool> {
        let told = std::iter::from_fn(|| events.try_recv().ok());
        told.filter_map(|event| match event {
            HostEvent::LauncherShown(shown) => Some(shown),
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
        assert_eq!(told(&mut events), [true, false, true]);

        // The server is down now, which changes nothing.
        host.get_account_info().await.unwrap_err();
        assert!(is_shown(&host) && is_shown(&start(&fixture)));
    }

    #[tokio::test]
    async fn signing_out_forgets_the_answer() {
        let fixture = Fixture::new();
        fixture.serve_account("access", &["launcher"]);
        fixture.server.mock(|when, then| {
            when.method(POST).path("/oauth2/revoke");
            then.status(200);
        });
        let host = start(&fixture);
        host.get_account_info().await.unwrap();

        host.clear_account_token().await.unwrap();

        assert!(!is_shown(&host) && !is_shown(&start(&fixture)));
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
        assert_eq!(told(&mut events), [true]);
        // Asking again for the scope that connecting Minecraft needs.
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
            launcher
                .keep_answer(login.map(str::to_string), 0, &features, || is_signed_in)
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
        make_the_answer_old(&fixture);
        assert!(!start(&fixture).is_launcher_shown().await);
        // It may have been turned on since.
        assert!(!start(&fixture).is_launcher_shown().await);
        assert_eq!(account.calls(), 2);
    }

    fn make_the_answer_old(fixture: &Fixture) {
        let edited = fixture.folders.config.edit(|values| {
            let mut answer = ANSWER.read(values).unwrap();
            answer.at -= FRESH;
            ANSWER.write(values, Some(answer));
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
        make_the_answer_old(&fixture);
        let mut events = host.subscribe_events();
        host.start_background_workers().await.unwrap();

        // The clock runs as fast as the workers can wait, until shortly before
        // they look, since a request needs real time.
        tokio::time::pause();
        tokio::time::sleep(Duration::from_secs(5 * 60 - 1)).await;
        tokio::time::resume();
        let shown = |event: &HostEvent| *event == HostEvent::LauncherShown(true);
        next_event(&mut events, shown).await;
        host.stop_background_workers().await.unwrap();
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
