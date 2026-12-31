//! Signing in to Quadrant ID through the browser. A [`Loopback`] on 127.0.0.1
//! takes the answer; a `quadrantnext://login` link can bring it too, to this
//! process or to another one that shares the config.

use std::future::Future;

use quadrant_core::{
    Result,
    account::pkce::{CODE_CHALLENGE_METHOD, Pkce},
    links::SignInLink,
    ports::SettingsStore as _,
    settings::Setting,
};
use url::Url;
use uuid::Uuid;

use crate::{
    QuadrantHost,
    loopback::{Loopback, Name},
};

pub use crate::loopback::{AnswerPages, NoAnswer, PORTS};

const AUTHORIZE_URL: &str = "https://mrquantumoff.dev/account/oauth2/authorize";
/// The last one is for the launcher. Everybody is asked for it, shown the
/// launcher or not, so that nobody has to sign in again once they are.
#[cfg(feature = "launcher")]
const SCOPES: &str = "profile:read profile:write sync:read sync:write share:read share:write \
     settings:read settings:write notifications:read minecraft:access";
#[cfg(not(feature = "launcher"))]
const SCOPES: &str = "profile:read profile:write sync:read sync:write share:read share:write \
     settings:read settings:write notifications:read";

/// The config keys of the sign-in under way. They are in the shared config
/// because a login link can reach another process than the one that opened the
/// browser.
const STATE: Setting<Option<String>> = Setting::new("oauthState", || None);
const VERIFIER: Setting<Option<String>> = Setting::new("oauthVerifier", || None);

/// Why a sign-in didn't happen. Each program has its own words for these.
#[derive(Debug)]
pub enum SignInError {
    /// The build has no OAuth client to sign in with.
    NoCredentials,
    /// Something else holds every one of [`PORTS`].
    PortsBusy,
    /// Nobody answered in the browser.
    TimedOut,
    Cancelled,
    /// Refused in the browser, for this reason.
    Denied(String),
    /// A link that answers no sign-in under way.
    Foreign,
    /// A link without the code it should bring.
    NoCode,
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for SignInError {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<NoAnswer> for SignInError {
    fn from(reason: NoAnswer) -> Self {
        match reason {
            NoAnswer::PortsBusy => Self::PortsBusy,
            NoAnswer::TimedOut => Self::TimedOut,
            NoAnswer::Cancelled => Self::Cancelled,
            NoAnswer::Denied(reason) => Self::Denied(reason),
            NoAnswer::Failed(error) => Self::Failed(error),
        }
    }
}

impl QuadrantHost {
    /// Signs in through the browser: gives `open` the address to open, waits
    /// for the answer, and trades its code for tokens. `cancelled` ends the
    /// wait, but no longer the sign-in once the answer is there.
    pub async fn sign_in(
        &self,
        open: impl FnOnce(&Url),
        cancelled: impl Future<Output = ()>,
        pages: AnswerPages,
    ) -> Result<(), SignInError> {
        let options = self.options();
        if options.oauth_client_id.is_empty() || options.oauth_client_secret.is_empty() {
            return Err(SignInError::NoCredentials);
        }
        let listener = Loopback::start(Name::Address).await?;
        self.sign_in_on(listener, open, cancelled, pages).await
    }

    async fn sign_in_on(
        &self,
        listener: Loopback,
        open: impl FnOnce(&Url),
        cancelled: impl Future<Output = ()>,
        pages: AnswerPages,
    ) -> Result<(), SignInError> {
        let redirect_uri = format!("http://127.0.0.1:{}", listener.port());
        let Pkce {
            verifier,
            challenge,
        } = Pkce::generate()?;
        let pending = Pending::start(self, &verifier)?;
        open(&authorize_url(
            &self.options().oauth_client_id,
            &redirect_uri,
            SCOPES,
            &pending.state,
            &challenge,
        ));
        let code = listener.code(&pending.state, &pages, cancelled).await?;
        self.oauth2_login(code, redirect_uri, Some(verifier))
            .await?;
        Ok(())
    }

    /// Finishes the sign-in under way that `link` answers, whichever process
    /// started it. A link that answers none changes nothing.
    pub async fn finish_sign_in(&self, link: SignInLink) -> Result<(), SignInError> {
        let code = link.code.ok_or(SignInError::NoCode)?;
        let state = link.state.ok_or(SignInError::Foreign)?;
        let verifier = self
            .take_pending_sign_in(&state)?
            .ok_or(SignInError::Foreign)?;
        self.oauth2_login(code, link.redirect_uri, Some(verifier))
            .await?;
        Ok(())
    }

    /// Ends the sign-in under way if it is the one with this `state`, and
    /// returns its verifier. In one step, so a link is good for one sign-in
    /// and a newer one is never ended for an older one.
    fn take_pending_sign_in(&self, state: &str) -> Result<Option<String>> {
        let mut verifier = None;
        self.inner.config_store.edit(|values| {
            if STATE.read(values).as_deref() == Some(state) {
                verifier = VERIFIER.read(values);
                STATE.write(values, None);
                VERIFIER.write(values, None);
            }
        })?;
        Ok(verifier)
    }
}

/// The sign-in under way, in the config until it ends.
struct Pending<'a> {
    host: &'a QuadrantHost,
    state: String,
}

impl<'a> Pending<'a> {
    fn start(host: &'a QuadrantHost, verifier: &str) -> Result<Self> {
        let state = Uuid::new_v4().simple().to_string();
        host.inner.config_store.edit(|values| {
            STATE.write(values, Some(state.clone()));
            VERIFIER.write(values, Some(verifier.to_string()));
        })?;
        Ok(Self { host, state })
    }
}

impl Drop for Pending<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.host.take_pending_sign_in(&self.state) {
            log::warn!("Couldn't forget a sign-in that ended: {error:#}");
        }
    }
}

fn authorize_url(
    client_id: &str,
    redirect_uri: &str,
    scopes: &str,
    state: &str,
    challenge: &str,
) -> Url {
    Url::parse_with_params(
        AUTHORIZE_URL,
        [
            ("client_id", client_id),
            ("redirect_uri", redirect_uri),
            ("scope", scopes),
            ("response_type", "code"),
            ("state", state),
            ("code_challenge", challenge),
            ("code_challenge_method", CODE_CHALLENGE_METHOD),
        ],
    )
    .expect("the authorize URL is a valid base")
}

#[cfg(test)]
mod tests {
    use super::*;
    use quadrant_core::ports::SecretStore as _;
    use std::{collections::HashMap, time::Duration};
    use tokio::{
        io::{AsyncReadExt as _, AsyncWriteExt as _},
        net::TcpStream,
        sync::oneshot,
        task::JoinHandle,
    };

    use crate::{
        QuadrantHostOptions,
        loopback::READ_TIMEOUT,
        testing::{Fixture, Folders},
    };

    /// A sign-in whose browser has been opened.
    struct Attempt {
        port: u16,
        asked: HashMap<String, String>,
        cancel: oneshot::Sender<()>,
        outcome: JoinHandle<Result<(), SignInError>>,
    }

    impl Attempt {
        async fn start(host: &QuadrantHost) -> Self {
            let listener = Loopback::on(0, Name::Address).await.unwrap();
            let port = listener.port();
            let (opened, url) = oneshot::channel();
            let (cancel, cancelled) = oneshot::channel::<()>();
            let host = host.clone();
            let outcome = tokio::spawn(async move {
                host.sign_in_on(
                    listener,
                    |url| opened.send(url.clone()).unwrap(),
                    async {
                        let _ = cancelled.await;
                    },
                    pages(),
                )
                .await
            });
            let url = url.await.unwrap();
            Self {
                port,
                asked: url.query_pairs().into_owned().collect(),
                cancel,
                outcome,
            }
        }

        /// What the browser shows for `target`, with this sign-in's state for
        /// `STATE`.
        async fn visit(&self, target: &str) -> String {
            let target = target.replace("STATE", &self.asked["state"]);
            let mut stream = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
            stream
                .write_all(format!("GET {target} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n").as_bytes())
                .await
                .unwrap();
            let mut response = String::new();
            stream.read_to_string(&mut response).await.unwrap();
            response
        }

        fn link(&self) -> SignInLink {
            SignInLink {
                state: Some(self.asked["state"].clone()),
                code: Some("code".into()),
                redirect_uri: "quadrantnext://login".into(),
            }
        }
    }

    fn pages() -> AnswerPages {
        AnswerPages {
            signed_in: "signed in".into(),
            denied: "denied".into(),
            foreign: "another sign-in".into(),
        }
    }

    fn pending(host: &QuadrantHost) -> [Option<String>; 2] {
        [STATE, VERIFIER].map(|setting| host.setting(&setting).unwrap())
    }

    /// Accepts the sign-in under way, by the verifier only it has.
    fn accept(fixture: &Fixture, host: &QuadrantHost) {
        let verifier = pending(host)[1].clone().unwrap();
        fixture.accept_sign_in_with(&format!("code_verifier={verifier}"), "second-access");
    }

    fn token(fixture: &Fixture) -> String {
        let token = fixture
            .folders
            .secrets()
            .get_secret("accountToken")
            .unwrap();
        token.unwrap()
    }

    #[test]
    fn authorize_url_encodes_every_parameter() {
        let url = authorize_url("client", "http://127.0.0.1:4000", SCOPES, "abc", "chal");
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(key, value)| (key.into_owned(), value.into_owned()))
            .collect();
        assert_eq!(url.path(), "/account/oauth2/authorize");
        for (key, value) in [
            ("client_id", "client"),
            ("redirect_uri", "http://127.0.0.1:4000"),
            ("scope", SCOPES),
            ("response_type", "code"),
            ("state", "abc"),
            ("code_challenge", "chal"),
            ("code_challenge_method", "S256"),
        ] {
            assert!(pairs.contains(&(key.into(), value.into())), "{key}");
        }
        assert!(!url.as_str().contains(' '));
    }

    #[tokio::test]
    async fn the_first_sign_in_asks_for_the_minecraft_account_too() {
        let folders = Folders::new();
        // Nobody said yet whether this account is shown the launcher.
        let host = folders.host_with(&[]);
        let attempt = Attempt::start(&host).await;
        let scopes = &attempt.asked["scope"];
        assert!(scopes.split(' ').all(|scope| scope.contains(':')));
        assert_eq!(
            scopes.split(' ').any(|scope| scope == "minecraft:access"),
            cfg!(feature = "launcher")
        );
    }

    #[tokio::test]
    async fn the_browsers_answer_signs_in_and_ends_the_sign_in() {
        let fixture = Fixture::new();
        let host = &fixture.host;
        let attempt = Attempt::start(host).await;
        accept(&fixture, host);

        assert!(
            attempt
                .visit("/favicon.ico")
                .await
                .starts_with("HTTP/1.1 404")
        );
        for foreign in [
            "/?code=stale&state=someone-elses",
            "/?code=stale",
            "/?error=access_denied&state=someone-elses",
        ] {
            let refused = attempt.visit(foreign).await;
            assert!(refused.starts_with("HTTP/1.1 400"), "{refused}");
            assert!(refused.contains("another sign-in"), "{refused}");
        }
        assert!(!attempt.outcome.is_finished());

        let page = attempt.visit("/?code=code&state=STATE").await;
        assert!(page.starts_with("HTTP/1.1 200"), "{page}");
        assert!(page.contains("<h1>signed in</h1>"), "{page}");
        attempt.outcome.await.unwrap().unwrap();
        assert_eq!(pending(host), [None, None]);
        assert_eq!(token(&fixture), "second-access");
    }

    #[tokio::test]
    async fn a_denial_ends_the_sign_in_with_its_reason() {
        let fixture = Fixture::new();
        let attempt = Attempt::start(&fixture.host).await;
        let page = attempt.visit("/?error=access_denied&state=STATE").await;
        assert!(page.contains("<h1>denied</h1>"), "{page}");
        let outcome = attempt.outcome.await.unwrap();
        assert!(
            matches!(&outcome, Err(SignInError::Denied(reason)) if reason == "access_denied"),
            "{outcome:?}"
        );
        assert_eq!(pending(&fixture.host), [None, None]);
    }

    #[tokio::test]
    async fn a_connection_that_says_nothing_doesnt_hold_up_the_answer() {
        let fixture = Fixture::new();
        let attempt = Attempt::start(&fixture.host).await;
        let _idle = TcpStream::connect(("127.0.0.1", attempt.port))
            .await
            .unwrap();
        // The clock jumps once, while the idle connection is being read. A
        // paused one would also run out on the answer, whose bytes take real
        // time to arrive.
        let skip_the_wait = async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            tokio::time::pause();
            tokio::time::advance(READ_TIMEOUT).await;
            tokio::time::resume();
        };
        tokio::join!(
            attempt.visit("/?error=access_denied&state=STATE"),
            skip_the_wait
        );
        let outcome = attempt.outcome.await.unwrap();
        assert!(
            matches!(outcome, Err(SignInError::Denied(_))),
            "{outcome:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_sign_in_nobody_answers_times_out() {
        let fixture = Fixture::new();
        let attempt = Attempt::start(&fixture.host).await;
        let outcome = attempt.outcome.await.unwrap();
        assert!(matches!(outcome, Err(SignInError::TimedOut)), "{outcome:?}");
        assert_eq!(pending(&fixture.host), [None, None]);
    }

    #[tokio::test]
    async fn an_older_sign_in_that_ends_leaves_a_newer_one_to_its_link() {
        let fixture = Fixture::new();
        let host = &fixture.host;
        let older = Attempt::start(host).await;
        let newer = Attempt::start(host).await;
        accept(&fixture, host);
        let stored = pending(host);
        assert_eq!(stored[0].as_ref(), Some(&newer.asked["state"]));

        let link = older.link();
        drop(older.cancel);
        let outcome = older.outcome.await.unwrap();
        assert!(
            matches!(outcome, Err(SignInError::Cancelled)),
            "{outcome:?}"
        );
        let late = host.finish_sign_in(link).await;
        assert!(matches!(late, Err(SignInError::Foreign)), "{late:?}");
        assert_eq!(pending(host), stored);

        // The browser page still waits; the link brings the answer first.
        host.finish_sign_in(newer.link()).await.unwrap();
        assert_eq!(token(&fixture), "second-access");
        assert_eq!(pending(host), [None, None]);
        let again = host.finish_sign_in(newer.link()).await;
        assert!(matches!(again, Err(SignInError::Foreign)), "{again:?}");
    }

    #[tokio::test]
    async fn a_link_that_brings_no_code_leaves_the_sign_in_waiting() {
        let fixture = Fixture::new();
        let attempt = Attempt::start(&fixture.host).await;
        let stored = pending(&fixture.host);
        let link = SignInLink {
            code: None,
            ..attempt.link()
        };
        let outcome = fixture.host.finish_sign_in(link).await;
        assert!(matches!(outcome, Err(SignInError::NoCode)), "{outcome:?}");
        assert_eq!(pending(&fixture.host), stored);
    }

    #[tokio::test]
    async fn a_build_without_credentials_opens_no_browser() {
        let dir = tempfile::tempdir().unwrap();
        let options = QuadrantHostOptions::new(dir.path().to_path_buf(), "", "", "");
        let host = QuadrantHost::new(options).unwrap();
        let outcome = host
            .sign_in(
                |url| panic!("opened {url}"),
                std::future::pending(),
                pages(),
            )
            .await;
        assert!(
            matches!(outcome, Err(SignInError::NoCredentials)),
            "{outcome:?}"
        );
        assert_eq!(pending(&host), [None, None]);
    }
}
