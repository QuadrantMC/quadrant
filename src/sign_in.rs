//! Signing in to Quadrant ID through the browser. There is one [`SignIn`], which
//! any page starts and follows; it ends by itself once somebody is signed in.
//!
//! While the launcher waits for a Quadrant ID
//! ([`launcher::needs_sign_in`](crate::launcher::needs_sign_in)), a page shows
//! the [`SignInCard`] over what it lists, [`to_play`] stands where a Play button
//! would be the only one, and what would play or make an instance asks with
//! [`ask`] instead.

use gpui::{App, AppContext as _, Context, Entity, Global, SharedString, Subscription, Task};
use quadrant_host::sign_in::{AnswerPages, PORTS, SignInError};
use tokio::sync::oneshot;
use url::Url;

use crate::{
    backend::Backend,
    i18n::{self, t, t_with},
    session::Session,
    snackbar::{self, SnackbarKind},
};

#[cfg(feature = "launcher")]
#[cfg_attr(not(feature = "screenshot"), allow(dead_code))]
mod card;

// The Play list shows them once it is there.
#[cfg(feature = "launcher")]
#[cfg_attr(not(feature = "screenshot"), allow(unused_imports))]
pub use card::{SignInCard, ask, to_play};

const REGISTER_URL: &str = "https://mrquantumoff.dev/account/register";

/// The app's sign-in.
pub struct SignIn {
    state: State,
    _session_changed: Subscription,
}

enum State {
    Idle,
    Underway(Attempt),
    /// Why the last one failed, shown until the next one starts.
    Failed(SharedString),
}

/// A sign-in that hasn't ended. Dropping it cancels it and drops its answer,
/// so a new one takes its place by being assigned.
struct Attempt {
    /// Whether it is still setting up its listener, before the browser opens.
    starting: bool,
    /// Whether someone was signed in already, for a sign-in that may do more.
    again: bool,
    _cancel: oneshot::Sender<()>,
    _answer: Task<()>,
}

struct GlobalSignIn(Entity<SignIn>);

impl Global for GlobalSignIn {}

impl SignIn {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(sign_in) = cx.try_global::<GlobalSignIn>() {
            return sign_in.0.clone();
        }
        let session = Session::global(cx);
        let sign_in = cx.new(|cx| Self {
            state: State::Idle,
            _session_changed: cx.observe(&session, |this: &mut Self, session, cx| {
                // An earlier attempt or a login link can sign in first. The one
                // still waiting would only time out and report a failure.
                let again = matches!(&this.state, State::Underway(attempt) if attempt.again);
                if session.read(cx).signed_in().is_some() && !again {
                    this.state = State::Idle;
                    cx.notify();
                }
            }),
        });
        cx.set_global(GlobalSignIn(sign_in.clone()));
        sign_in
    }

    /// Whether one was started that hasn't opened the browser yet.
    pub fn is_starting(&self) -> bool {
        matches!(&self.state, State::Underway(attempt) if attempt.starting)
    }

    /// Why the last one failed.
    pub fn failure(&self) -> Option<&SharedString> {
        match &self.state {
            State::Failed(reason) => Some(reason),
            State::Idle | State::Underway(_) => None,
        }
    }

    /// Opens the browser at Quadrant ID and waits for its answer. Starting
    /// again drops the sign-in that was waiting.
    pub fn start(cx: &mut App) {
        Self::global(cx).update(cx, Self::begin);
    }

    fn begin(&mut self, cx: &mut Context<Self>) {
        if self.is_starting() {
            return;
        }
        let session = Session::global(cx);
        let again = session.read(cx).signed_in().is_some();
        let (browser, opened) = oneshot::channel();
        let (cancel, cancelled) = oneshot::channel();
        let task = Backend::global(cx).run(cx, move |host| async move {
            let open = |url: &Url| {
                let _ = browser.send(url.to_string());
            };
            let cancelled = async {
                let _ = cancelled.await;
            };
            Ok(host.sign_in(open, cancelled, pages()).await)
        });
        let answer = cx.spawn(async move |this, cx| {
            if let Ok(url) = opened.await {
                let _ = this.update(cx, |this, cx| {
                    if let State::Underway(attempt) = &mut this.state {
                        attempt.starting = false;
                    }
                    cx.open_url(&url);
                    cx.notify();
                });
            }
            let result = task.await.unwrap_or_else(|error| Err(error.into()));
            let _ = this.update(cx, |this, cx| {
                this.state = match result.err().and_then(describe) {
                    None => State::Idle,
                    // Only what a signed-out user sees has a place for the
                    // reason.
                    Some(reason) if again => {
                        snackbar::show(cx, SnackbarKind::Error, reason);
                        State::Idle
                    }
                    Some(reason) => {
                        snackbar::show(cx, SnackbarKind::Error, t("accountLoginFailed"));
                        State::Failed(reason)
                    }
                };
                session.update(cx, |session, cx| session.refresh(cx));
                cx.notify();
            });
        });
        self.state = State::Underway(Attempt {
            starting: true,
            again,
            _cancel: cancel,
            _answer: answer,
        });
        cx.notify();
    }
}

/// Opens the page that makes a new Quadrant ID.
pub fn register(cx: &App) {
    cx.open_url(REGISTER_URL);
}

pub fn pages() -> AnswerPages {
    AnswerPages {
        signed_in: t("returnToTheApp").into(),
        denied: t("signInDeniedPage").into(),
        foreign: t("signInForeignPage").into(),
    }
}

/// Why a sign-in didn't happen; nothing where there is nothing to tell, for
/// one that was cancelled and for a link that answers none started here.
pub fn describe(error: SignInError) -> Option<SharedString> {
    Some(match error {
        SignInError::NoCredentials => t("signInNoCredentials"),
        SignInError::PortsBusy => {
            let ports = format!("{}-{}", PORTS.start(), PORTS.end());
            t_with("signInPortsBusy", &[("ports", &ports)])
        }
        SignInError::TimedOut => t("signInTimedOut"),
        SignInError::Denied(reason) => t_with("signInDenied", &[("reason", &reason)]),
        SignInError::Failed(error) => i18n::describe(error),
        SignInError::Cancelled | SignInError::Foreign | SignInError::NoCode => return None,
    })
}

#[cfg(test)]
mod tests {
    use gpui::{IntoElement, Render, Window, div};
    use quadrant_core::account::id::AccountInfo;

    use super::*;

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// An app whose sign-ins get as far as the browser.
    fn open_signed_out(
        dir: &std::path::Path,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<SignIn>, gpui::VisualTestContext) {
        let (_, mut cx) = crate::test_app::open(dir, cx, |_, cx| {
            let host = crate::startup::build_host(
                Some(dir.join("data")),
                Some(dir.join("mc")),
                None,
                ["client", "secret", ""],
            )
            .unwrap();
            let runtime = tokio::runtime::Runtime::new().unwrap();
            cx.set_global(Backend::new(host, runtime));
            Blank
        });
        (cx.update(|_, cx| SignIn::global(cx)), cx)
    }

    /// Where the browser was sent last, and the port and state it answers to.
    fn browser(cx: &gpui::VisualTestContext) -> Option<(u16, String)> {
        let url = url::Url::parse(&cx.opened_url()?).unwrap();
        let param = |name: &str| {
            let mut pairs = url.query_pairs();
            pairs.find(|(key, _)| key == name).unwrap().1.into_owned()
        };
        let redirect = url::Url::parse(&param("redirect_uri")).unwrap();
        Some((redirect.port().unwrap(), param("state")))
    }

    fn answer(port: u16, target: &str) -> std::io::Result<String> {
        use std::io::{Read as _, Write as _};
        let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))?;
        write!(stream, "GET {target} HTTP/1.1\r\n\r\n")?;
        let mut response = String::new();
        stream.read_to_string(&mut response)?;
        Ok(response)
    }

    #[gpui::test]
    fn an_earlier_sign_in_that_fails_leaves_the_new_one_waiting(cx: &mut gpui::TestAppContext) {
        let _ports = crate::test_app::browser_ports();
        let dir = tempfile::tempdir().unwrap();
        let (sign_in, mut cx) = open_signed_out(dir.path(), cx);
        cx.update(|_, cx| SignIn::start(cx));
        crate::test_app::wait_for(&mut cx, "the browser", |cx| browser(cx).is_some());
        let (port, first) = browser(&cx).unwrap();
        answer(port, &format!("/?error=access_denied&state={first}")).unwrap();
        // The first one's failure is on its way to the page.
        std::thread::sleep(std::time::Duration::from_millis(100));
        cx.update(|_, cx| SignIn::start(cx));
        crate::test_app::wait_for(&mut cx, "the second browser", |cx| {
            let opened = browser(cx).unwrap().1 != first;
            assert_eq!(
                sign_in.read_with(cx, |sign_in, _| sign_in.is_starting()),
                !opened
            );
            opened
        });
        for _ in 0..10 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let (port, _) = browser(&cx).unwrap();
        let stray = answer(port, "/favicon.ico").expect("the new sign-in still waits");
        assert!(stray.starts_with("HTTP/1.1 404"), "{stray}");
        assert_eq!(cx.update(|_, cx| snackbar::text(cx)), None);
    }

    #[gpui::test]
    fn a_refused_sign_in_says_why(cx: &mut gpui::TestAppContext) {
        let _ports = crate::test_app::browser_ports();
        let dir = tempfile::tempdir().unwrap();
        let (sign_in, mut cx) = open_signed_out(dir.path(), cx);
        cx.update(|_, cx| SignIn::start(cx));
        crate::test_app::wait_for(&mut cx, "the browser", |cx| browser(cx).is_some());
        let (port, state) = browser(&cx).unwrap();
        let shown = answer(port, &format!("/?error=access_denied&state={state}")).unwrap();
        assert!(shown.contains("The sign-in was not completed."), "{shown}");
        crate::test_app::wait_for(&mut cx, "the reason", |cx| {
            let failure = sign_in.read_with(cx, |sign_in, _| sign_in.failure().cloned());
            failure.is_some_and(|reason| reason == "The sign-in was not completed: access_denied")
        });
    }

    #[gpui::test]
    fn a_waiting_sign_in_ends_once_someone_is_signed_in(cx: &mut gpui::TestAppContext) {
        let _ports = crate::test_app::browser_ports();
        let dir = tempfile::tempdir().unwrap();
        let (sign_in, mut cx) = open_signed_out(dir.path(), cx);
        cx.update(|_, cx| SignIn::start(cx));
        crate::test_app::wait_for(&mut cx, "the browser", |cx| browser(cx).is_some());
        // The sign-in before this one got its answer after all.
        cx.update(|_, cx| {
            let session = Session::global(cx);
            session.update(cx, |session, cx| session.preview_signed_in(info(), cx));
        });
        cx.run_until_parked();
        assert!(sign_in.read_with(&cx, |sign_in, _| matches!(sign_in.state, State::Idle)));
    }

    fn info() -> AccountInfo {
        AccountInfo {
            id: "1".into(),
            name: "Alex".into(),
            email: String::new(),
            quadrant_sync_limit: 1,
            quadrant_share_limit: 1,
            login: "alex".into(),
            notifications: Vec::new(),
            can_upload_mods: false,
            features: Vec::new(),
        }
    }
}
