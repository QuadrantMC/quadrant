//! Which features the account has, as the server last said it. What is hidden
//! without one asks here.

use std::sync::{Mutex, OnceLock, PoisonError};

use chrono::Utc;
use quadrant_core::{
    Result,
    account::notice::{Body, Notice},
    events::HostEvent,
    ports::{EventSink as _, SettingsStore as _},
    settings::{Setting, Values},
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{QuadrantHostOptions, config_store::ConfigStore, events::Events, keyring::LAST_LOGIN};

/// Friends, blocks and invites.
const SOCIAL: &str = "social";
/// Hosting and joining worlds, which needs [`SOCIAL`] too.
const PLAY_TOGETHER: &str = "p2p";

/// After this many milliseconds the server is asked again, the next time that
/// it is looked at. While Quadrant runs, that is soon enough for once an hour.
pub(crate) const FRESH: i64 = 55 * 60 * 1000;

/// What the server last said that somebody has, so that a start begins with it.
/// It holds until the next sign-in after `login`, which can be another
/// account's.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Answer {
    pub(crate) login: Option<String>,
    pub(crate) features: Vec<String>,
    /// When it was asked, in unix milliseconds.
    pub(crate) at: i64,
}

impl Answer {
    pub(crate) fn names(&self, feature: &str) -> bool {
        names(&self.features, feature)
    }

    /// Whether the server said it lately.
    pub(crate) fn is_fresh(&self) -> bool {
        (0..FRESH).contains(&(Utc::now().timestamp_millis() - self.at))
    }
}

impl From<Answer> for Value {
    fn from(answer: Answer) -> Self {
        serde_json::to_value(answer).unwrap_or_default()
    }
}

pub(crate) fn names(features: &[String], feature: &str) -> bool {
    features.iter().any(|name| name == feature)
}

/// Whose features were asked for, by the key that the answer is kept under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FeaturesOf(pub(crate) &'static str);

impl FeaturesOf {
    /// Whoever is signed in.
    pub(crate) const ACCOUNT: Self = Self("accountFeatures");

    pub(crate) fn setting(self) -> Setting<Option<Answer>> {
        Setting::new(self.0, || None)
    }

    /// The last answer, unless somebody has signed in since.
    pub(crate) fn kept(self, values: &Values) -> Option<Answer> {
        let answer = self.setting().read(values);
        answer.filter(|answer| answer.login == LAST_LOGIN.read(values))
    }
}

/// What the account's features show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Shown {
    social: bool,
    play_together: bool,
}

pub(crate) struct Features {
    config: ConfigStore,
    events: Events,
    /// Those that are there whatever the server says.
    always: Vec<String>,
    /// What [`Self::decide`] last decided.
    shown: Mutex<Shown>,
    /// Called after that changed.
    follower: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

impl Features {
    pub(crate) fn new(config: ConfigStore, events: Events, always: &[String]) -> Self {
        let features = Self {
            config,
            events,
            always: always.to_vec(),
            shown: Mutex::default(),
            follower: OnceLock::new(),
        };
        features.decide(false);
        features
    }

    /// Has `follower` called whenever something came to be shown or hidden.
    pub(crate) fn follow(&self, follower: impl Fn() + Send + Sync + 'static) {
        let _ = self.follower.set(Box::new(follower));
    }

    /// Whether `feature` is there whatever the server says.
    pub(crate) fn is_always_there(&self, feature: &str) -> bool {
        names(&self.always, feature)
    }

    /// Whether friends, blocks and invites are shown.
    pub(crate) fn shows_social(&self) -> bool {
        self.shown().social
    }

    /// Whether hosting and joining worlds is shown.
    pub(crate) fn shows_play_together(&self) -> bool {
        self.shown().play_together
    }

    /// Whether `notice` is about something that isn't shown.
    pub(crate) fn hides(&self, notice: &Notice) -> bool {
        match notice.body {
            Body::Friend { .. } => !self.shows_social(),
            Body::Play { .. } => !self.shows_play_together(),
            Body::Text(_) | Body::Invite { .. } | Body::ModpackUpdate { .. } => false,
        }
    }

    fn shown(&self) -> Shown {
        *self.shown.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Finds out what is shown now, and tells if that changed. Playing together
    /// is a part of the launcher, which says by `has_launcher` whether the
    /// account has all of it.
    pub(crate) fn decide(&self, has_launcher: bool) {
        let mut shown = self.shown.lock().unwrap_or_else(PoisonError::into_inner);
        let values = self.config.entries().unwrap_or_default();
        let answer = FeaturesOf::ACCOUNT.kept(&values);
        let has = |feature| {
            self.is_always_there(feature) || answer.as_ref().is_some_and(|it| it.names(feature))
        };
        let social = has(SOCIAL);
        let now = Shown {
            social,
            play_together: social && has_launcher && has(PLAY_TOGETHER),
        };
        let last = std::mem::replace(&mut *shown, now);
        if last.social != now.social {
            self.events.publish(HostEvent::SocialShown(now.social));
        }
        #[cfg(feature = "launcher")]
        if last.play_together != now.play_together {
            let event = HostEvent::PlayTogetherShown(now.play_together);
            self.events.publish(event);
        }
        drop(shown);
        if last != now
            && let Some(follower) = self.follower.get()
        {
            follower();
        }
    }

    /// Whether the server lately said what the account has.
    pub(crate) fn is_fresh(&self) -> bool {
        let values = self.config.entries().unwrap_or_default();
        let answer = FeaturesOf::ACCOUNT.kept(&values);
        answer.is_some_and(|answer| answer.is_fresh())
    }

    /// Keeps `features` as the server's answer about those `of` somebody, which
    /// was `asked` for at that time and after the sign-in `login`. Drops it if
    /// that is no longer the last one, if it isn't `still` for whoever is here,
    /// or if a later request was answered first.
    pub(crate) fn keep(
        &self,
        of: FeaturesOf,
        login: Option<String>,
        asked: i64,
        features: &[String],
        still: impl FnOnce() -> bool,
    ) -> Result<()> {
        self.config.edit(|values| {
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

    /// Forgets what the account had, now that nobody is signed in.
    pub(crate) fn forget(&self) -> Result<()> {
        let forget = |values: &mut Values| FeaturesOf::ACCOUNT.setting().write(values, None);
        self.config.edit(forget)
    }
}

impl QuadrantHostOptions {
    /// Whether [`crate::QuadrantHost::shows_social`] begins with yes on a host with these.
    /// Makes none, asks nobody and changes nothing. What can't be read counts as
    /// a no.
    pub fn shows_social(&self) -> bool {
        let config = self.data_dir.join(&self.config_store_name);
        let values = ConfigStore::read_values_from_disk(&config).unwrap_or_default();
        let answer = FeaturesOf::ACCOUNT.kept(&values);
        names(&self.features, SOCIAL) || answer.is_some_and(|answer| answer.names(SOCIAL))
    }
}

#[cfg(test)]
mod tests {
    use httpmock::Method::POST;

    use super::*;
    use crate::{QuadrantHost, testing::Fixture};

    /// As a release starts.
    fn start(fixture: &Fixture) -> QuadrantHost {
        fixture.folders.host_with(&[])
    }

    fn told(events: &mut tokio::sync::broadcast::Receiver<HostEvent>) -> Vec<HostEvent> {
        let told = std::iter::from_fn(|| events.try_recv().ok());
        told.filter(|event| matches!(event, HostEvent::SocialShown(_)))
            .collect()
    }

    #[tokio::test]
    async fn friends_are_shown_while_the_account_has_them() {
        let fixture = Fixture::new();
        fixture.server.mock(|when, then| {
            when.method(POST).path("/oauth2/revoke");
            then.status(200);
        });
        let host = start(&fixture);
        let mut events = host.subscribe_events();
        assert!(!host.shows_social(), "no server said anything yet");

        for (features, shows) in [
            (vec!["p2p"], false),
            (vec!["p2p", "social"], true),
            (vec![], false),
            (vec!["social"], true),
        ] {
            let mut account = fixture.serve_account("access", &features);
            host.get_account_info().await.unwrap();
            assert_eq!(host.shows_social(), shows, "{features:?}");
            assert_eq!(start(&fixture).shows_social(), shows, "{features:?}");
            account.delete();
        }
        assert_eq!(
            told(&mut events),
            [true, false, true].map(HostEvent::SocialShown)
        );

        // The server is down now, which changes nothing.
        host.get_account_info().await.unwrap_err();
        assert!(host.shows_social() && start(&fixture).shows_social());

        host.clear_account_token().await.unwrap();
        assert!(!host.shows_social() && !start(&fixture).shows_social());
        assert_eq!(told(&mut events), [HostEvent::SocialShown(false)]);
    }

    #[tokio::test]
    async fn a_command_asks_only_when_it_has_to() {
        let fixture = Fixture::new();
        let mut account = fixture.serve_account("access", &["social"]);
        assert!(start(&fixture).is_social_shown().await);
        assert!(start(&fixture).is_social_shown().await);
        assert_eq!(account.calls(), 1);
        account.delete();

        // It may have been turned on since.
        fixture
            .folders
            .host_with(&[])
            .inner
            .features
            .forget()
            .unwrap();
        let account = fixture.serve_account("access", &[]);
        assert!(!start(&fixture).is_social_shown().await);
        assert!(!start(&fixture).is_social_shown().await);
        assert_eq!(account.calls(), 2);
    }

    #[cfg(feature = "launcher")]
    #[tokio::test]
    async fn playing_together_needs_all_three_features() {
        let fixture = Fixture::new();
        let host = start(&fixture);
        let all = ["launcher", "social", "p2p"];
        for missing in [None, Some("launcher"), Some("social"), Some("p2p")] {
            let features: Vec<_> = all.into_iter().filter(|it| Some(*it) != missing).collect();
            let mut account = fixture.serve_account("access", &features);
            host.get_account_info().await.unwrap();
            assert_eq!(host.shows_play_together(), missing.is_none(), "{missing:?}");
            account.delete();
        }
    }
}
