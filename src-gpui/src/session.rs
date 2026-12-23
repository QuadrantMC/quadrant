//! The Quadrant ID account every page shares: whether someone is signed in,
//! and the host's background workers that only make sense while they are.

use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use quadrant_core::{
    account::id::AccountInfo,
    error::{is_signed_out, is_temporary},
    events::HostEvent,
};

use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::describe,
    loadable::{Loadable, Reload},
};

/// How long an account that couldn't be reached waits before it is asked about
/// again.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// `Ready(None)` is signed out; `Failed` is an account that couldn't be read,
/// e.g. while offline.
pub type Account = Loadable<Option<AccountInfo>>;

pub struct Session {
    account: Account,
    /// Whether the host's notification, settings sync and token refresh
    /// workers run. The desktop app starts them at launch whenever it is
    /// built with Quadrant ID; here they follow the sign-in.
    workers: bool,
    /// The newest account check; replacing it drops a stale one's answer.
    checking: Reload,
    /// Waits to ask again about an account that couldn't be reached.
    retry: Task<()>,
}

struct GlobalSession(Entity<Session>);

impl Global for GlobalSession {}

impl Session {
    /// The app's session, created and first checked on first use.
    pub fn global(cx: &mut App) -> Entity<Session> {
        if let Some(session) = cx.try_global::<GlobalSession>() {
            return session.0.clone();
        }
        let session = cx.new(Session::new);
        cx.set_global(GlobalSession(session.clone()));
        session
    }

    fn new(cx: &mut Context<Self>) -> Self {
        // Raised after a sign-in and whenever a token refresh changes things.
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            if matches!(event, HostEvent::AccountChanged) {
                this.refresh(cx);
            }
        })
        .detach();
        let mut session = Self {
            account: Loadable::Idle,
            workers: false,
            checking: Reload::default(),
            retry: Task::ready(()),
        };
        session.refresh(cx);
        session
    }

    pub fn account(&self) -> &Account {
        &self.account
    }

    /// The signed-in account, if there is one.
    pub fn signed_in(&self) -> Option<&AccountInfo> {
        match &self.account {
            Loadable::Ready(Some(info)) => Some(info),
            _ => None,
        }
    }

    /// Asks the host who is signed in, showing the check while it runs.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.account = Loadable::Loading;
        self.check(cx);
        cx.notify();
    }

    /// Asks again while the account shown stays on screen.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        if self.checking.ask() {
            self.account.reload();
            self.check(cx);
            cx.notify();
        }
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.retry = Task::ready(());
        let task = Backend::global(cx).run(cx, |host| async move {
            signed_in(host.account().get_account_info().await)
        });
        self.checking.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.show(result, cx);
                if this.checking.landed() {
                    this.check(cx);
                }
            });
        }));
    }

    fn show(&mut self, found: anyhow::Result<Option<AccountInfo>>, cx: &mut Context<Self>) {
        // Other failures, such as a keyring the user didn't unlock, would only
        // come back, and may ask the user something each time.
        if found.as_ref().is_err_and(is_temporary) {
            self.retry = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(RETRY_AFTER).await;
                let _ = this.update(cx, |this, cx| this.check(cx));
            });
        }
        let found = Loadable::from_result(found);
        if let (Loadable::Failed(shown), Loadable::Failed(error)) = (&self.account, &found)
            && shown == error
        {
            // The pages load their own data again whenever they hear of a change.
            return;
        }
        self.account = found;
        self.match_workers(cx);
        cx.notify();
    }

    /// Starts the workers once signed in and stops them once signed out. An
    /// account that couldn't be read leaves them as they are.
    fn match_workers(&mut self, cx: &mut Context<Self>) {
        let wanted = match &self.account {
            Loadable::Ready(account) => account.is_some(),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => return,
        };
        if wanted == self.workers {
            return;
        }
        self.workers = wanted;
        let task = Backend::global(cx).run(cx, move |host| async move {
            if wanted {
                host.start_background_workers().await
            } else {
                host.stop_background_workers().await
            }
        });
        cx.spawn(async move |_, _| {
            if let Err(error) = task.await {
                log::warn!("Quadrant ID workers: {}", describe(error));
            }
        })
        .detach();
    }

    /// Shows `info` as signed in without asking the host or starting the
    /// workers, for screenshots and tests of the signed-in pages.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn preview_signed_in(&mut self, info: AccountInfo, cx: &mut Context<Self>) {
        self.checking = Reload::default();
        self.account = Loadable::Ready(Some(info));
        cx.notify();
    }

    /// Shows nobody as signed in, whatever the keyring says.
    #[cfg(feature = "screenshot")]
    pub fn preview_signed_out(&mut self, cx: &mut Context<Self>) {
        self.checking = Reload::default();
        self.account = Loadable::Ready(None);
        cx.notify();
    }

    /// As if the account couldn't be read.
    #[cfg(test)]
    pub fn preview_failed(&mut self, cx: &mut Context<Self>) {
        self.checking = Reload::default();
        self.show(Err(quadrant_host::ErrorCode::Network.into()), cx);
    }
}

/// Who an account check found, with nobody signed in as `None`.
fn signed_in(checked: anyhow::Result<AccountInfo>) -> anyhow::Result<Option<AccountInfo>> {
    match checked {
        Ok(info) => Ok(Some(info)),
        Err(error) if is_signed_out(&error) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Render, Window, div};
    use quadrant_host::{ErrorCode, QuadrantHost, QuadrantHostOptions};

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl gpui::IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn an_account_that_couldnt_be_reached_is_asked_about_again(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| Blank);
        let session = cx.update(|_, cx| Session::global(cx));
        session.update(&mut cx, |session, cx| session.preview_failed(cx));
        cx.run_until_parked();
        assert!(session.read_with(&cx, |session, _| matches!(
            session.account,
            Loadable::Failed(_)
        )));

        let told = std::rc::Rc::new(std::cell::Cell::new(0));
        let _counting = cx.update(|_, cx| {
            let told = told.clone();
            cx.observe(&session, move |_, _| told.set(told.get() + 1))
        });
        session.update(&mut cx, |session, cx| session.preview_failed(cx));
        cx.run_until_parked();
        assert_eq!(told.get(), 0, "the pages heard about the same failure");

        cx.executor().advance_clock(RETRY_AFTER);
        // Without a token the check finds nobody signed in.
        crate::test_app::wait_for(&mut cx, "the next check", |cx| {
            session.read_with(cx, |session, _| {
                matches!(session.account, Loadable::Ready(None))
            })
        });
        assert_eq!(told.get(), 1, "the pages heard about the check itself");

        cx.executor().advance_clock(RETRY_AFTER * 3);
        cx.run_until_parked();
        assert_eq!(told.get(), 1, "a signed-out account was polled");
    }

    #[test]
    fn a_keyring_without_a_token_reads_as_signed_out() {
        let temp = tempfile::tempdir().unwrap();
        let mut options = QuadrantHostOptions::new(temp.path().to_path_buf(), "", "", "");
        options.keyring_service_name = "quadrant-gpui-tests-signed-out".into();
        let host = QuadrantHost::new(options).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let checked = runtime.block_on(host.account().get_account_info());
        assert!(signed_in(checked).unwrap().is_none());
        assert!(signed_in(Err(anyhow::anyhow!("offline"))).is_err());
    }

    /// As the host answers once the server has ended the session.
    #[test]
    fn a_session_the_server_ended_reads_as_signed_out() {
        let refused = anyhow::anyhow!("Token refresh failed with 400 Bad Request")
            .context(ErrorCode::SignedOut);
        assert!(signed_in(Err(refused)).unwrap().is_none());
    }
}
