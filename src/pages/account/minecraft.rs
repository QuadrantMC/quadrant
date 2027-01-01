//! The Minecraft accounts connected to the signed-in Quadrant ID: connecting
//! them through the browser, which one is the default, their optional
//! passwords, and disconnecting them, and the names to play offline with, which
//! are there once an account is connected. What a player wears is on a page of its
//! own, [`skins`].
//!
//! The section is there while someone is signed in, and draws nothing unless
//! the server offers Minecraft accounts or still has a connection from when it
//! did. What can be done to a connected account is an [`Op`]. Connecting isn't
//! one, since it waits for the browser and can be cancelled: it belongs to the
//! section and ends with it.

mod dialogs;
mod op;
mod picture;
#[cfg(feature = "screenshot")]
mod preview;
mod row;
pub mod skins;
#[cfg(test)]
pub mod tests;

use std::collections::{HashMap, HashSet};

use gpui::{
    App, Context, Div, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    account::minecraft::{Connection, ConnectionId, MinecraftError, Protection, xbox::Profile},
    error::is_signed_out,
    events::HostEvent,
};
use quadrant_host::{
    QuadrantHost,
    minecraft::{ConnectError, ConnectedAccount, Lock},
};
use tokio::sync::oneshot;
use url::Url;

use crate::{
    assets::MdIcon,
    backend::Backend,
    events::HostEvents,
    i18n::{describe, t, t_with},
    instances::Players,
    loadable::Loadable,
    motion,
    ops::{Ended, InFlight},
    pages::modpacks::menu::entry,
    sign_in,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    web,
    widgets::{self, Button, Inside},
};
use dialogs::Reason;
pub use dialogs::{Whose, unlock};
pub use op::known_words;
use op::{Op, Outcome, Remedy};
pub use picture::Picture;
#[cfg(feature = "screenshot")]
pub use preview::{Preview, sample_head};

/// The card's id for its entrance once the server has answered.
const CARD: &str = "minecraft-card";

/// Sharp on a screen with twice the pixels too.
pub const HEAD_SCALE: u32 = 12;

/// What the section asks the page for.
pub enum Asks {
    /// A new sign-in to Quadrant ID, which may then use Minecraft accounts.
    SignInAgain,
    /// The page with what this player wears.
    Skins { id: ConnectionId, name: String },
}

/// An account as its row shows it.
struct Shown {
    account: ConnectedAccount,
    /// Their head, once this computer saw their skin.
    head: Option<Picture>,
}

impl Shown {
    /// Whether their skin can be asked for without the user having to do
    /// something about the account first.
    fn can_be_seen(&self) -> bool {
        let connection = &self.account.connection;
        self.head.is_none()
            && connection.uuid.is_some()
            && !connection.needs_reconnect
            && !self.account.password_needed
    }
}

/// What the server and this computer say of the accounts.
enum Accounts {
    /// The server doesn't offer Minecraft accounts. What is connected can only
    /// be disconnected.
    Off(Vec<Shown>),
    /// The sign-in to Quadrant ID is from before Minecraft accounts.
    SignInAgain,
    On {
        /// The default one first.
        accounts: Vec<Shown>,
        asks_every_time: bool,
        offline_names: Vec<Profile>,
    },
}

impl Accounts {
    async fn read(host: QuadrantHost) -> anyhow::Result<Self> {
        let status = match host.minecraft().status().await {
            Err(MinecraftError::SignInAgain) => return Ok(Self::SignInAgain),
            status => status?,
        };
        let asks_every_time = host.minecraft().asks_every_time()?;
        let offline_names = host.minecraft().offline_names()?;
        let is_on = status.enabled;
        let show = move || {
            let head = |uuid| Some(Picture::new(&host.minecraft().head(uuid)?, HEAD_SCALE));
            let accounts = status.accounts.into_iter().map(|account| Shown {
                head: account.connection.uuid.and_then(head),
                account,
            });
            accounts.collect()
        };
        // It reads their skins.
        let accounts = tokio::task::spawn_blocking(show).await?;
        Ok(if is_on {
            Self::On {
                accounts,
                asks_every_time,
                offline_names,
            }
        } else {
            Self::Off(accounts)
        })
    }

    /// Shows `head` for a player who has none yet.
    fn show_head(&mut self, id: ConnectionId, head: Picture) {
        if let Self::On { accounts, .. } = self
            && let Some(shown) = accounts
                .iter_mut()
                .find(|shown| shown.account.connection.id == id)
        {
            shown.head.get_or_insert(head);
        }
    }

    fn all(&self) -> &[Shown] {
        match self {
            Self::On { accounts, .. } | Self::Off(accounts) => accounts,
            Self::SignInAgain => &[],
        }
    }

    /// Frees the pictures, once other accounts are shown.
    fn forget(self, cx: &mut App) {
        if let Self::On { accounts, .. } | Self::Off(accounts) = self {
            let heads = accounts.into_iter().filter_map(|shown| shown.head);
            heads.for_each(|head| head.forget(cx));
        }
    }

    fn connection(&self, id: ConnectionId) -> Option<&Connection> {
        let mut connections = self.all().iter().map(|shown| &shown.account.connection);
        connections.find(|connection| connection.id == id)
    }
}

/// What is wrong with a connected account. It stays on screen until an action
/// works, or until another computer changes the connection.
struct Problem {
    text: SharedString,
    remedy: Remedy,
    seen_at: SeenAt,
}

/// The connection's revision when the accounts were first read after a failure.
#[derive(Default)]
struct SeenAt(Option<i64>);

impl SeenAt {
    /// Whether the connection is still there as it was then.
    fn is_now(&mut self, connection: Option<&Connection>) -> bool {
        connection.is_some_and(|connection| {
            let revision = connection.revision;
            *self.0.get_or_insert(revision) == revision
        })
    }
}

/// Why the last try to connect an account didn't work. It stays as a
/// [`Problem`] does, and ends with the next try too.
struct Refusal {
    /// The account that was to be connected again, whose row says it. Nothing
    /// needs to be wrong with that one.
    again: Option<ConnectionId>,
    text: SharedString,
    seen_at: SeenAt,
}

/// A connection being made. Dropping it cancels the wait for the browser.
struct Connecting {
    /// Whether the browser hasn't answered yet.
    waiting: bool,
    /// The connection to make anew, if it isn't another one.
    again: Option<ConnectionId>,
    /// Taken by Cancel. The host's answer says whether that came in time.
    cancel: Option<oneshot::Sender<()>>,
    _answer: Task<()>,
}

pub struct MinecraftSection {
    accounts: Loadable<Accounts>,
    /// Why the last reading after the first one failed; what it would have
    /// replaced stays.
    refresh_failed: Option<SharedString>,
    /// The newest reading; replacing it drops a stale answer.
    reading: Task<()>,
    /// Whose skin was asked for since the page was opened.
    asked_for: HashSet<ConnectionId>,
    connecting: Option<Connecting>,
    refusal: Option<Refusal>,
    /// What is wrong with those that are connected.
    problems: HashMap<ConnectionId, Problem>,
}

impl EventEmitter<Asks> for MinecraftSection {}

impl MinecraftSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let ops = InFlight::follow(cx);
        cx.subscribe(&ops, |this: &mut Self, _, ended: &Ended<Op>, cx| {
            this.ended(&ended.op, &ended.result, cx)
        })
        .detach();
        // Signing in again, to the same account too, changes what it may do.
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            if matches!(event, HostEvent::AccountChanged) {
                this.refresh(cx);
            }
        })
        .detach();
        cx.on_release(|this, cx| this.replace(Loadable::Idle, cx))
            .detach();
        let mut section = Self {
            accounts: Loadable::Loading,
            refresh_failed: None,
            reading: Task::ready(()),
            asked_for: HashSet::new(),
            connecting: None,
            refusal: None,
            problems: HashMap::new(),
        };
        section.refresh(cx);
        section
    }

    pub fn is_connecting(&self) -> bool {
        self.connecting.is_some()
    }

    /// Reads everything again as the page is opened again.
    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        self.asked_for.clear();
        self.refresh(cx);
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.accounts.reload();
        let task = Backend::global(cx).run(cx, Accounts::read);
        self.reading = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.show(result, cx);
                this.look_at_players(cx);
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Asks for the skins of the players this computer hasn't seen yet, such
    /// as one who was connected on another.
    fn look_at_players(&mut self, cx: &mut Context<Self>) {
        let Loadable::Ready(Accounts::On { accounts, .. }) = &self.accounts else {
            return;
        };
        let unseen = accounts.iter().filter(|shown| shown.can_be_seen());
        for id in unseen.map(|shown| shown.account.connection.id) {
            if !self.asked_for.insert(id) {
                continue;
            }
            // Nobody waits for it: the page is of use without a picture.
            let looking = Backend::global(cx).start(cx, move |host| async move {
                let head = host.minecraft().see_head(id).await?;
                Ok(head.map(|head| Picture::new(&head, HEAD_SCALE)))
            });
            cx.spawn(async move |this, cx| {
                let head = match looking.await {
                    Ok(head) => head,
                    Err(error) => return log::warn!("Couldn't see a player's skin: {error:#}"),
                };
                let _ = this.update(cx, |this, cx| {
                    let Some(head) = head else {
                        return;
                    };
                    // A reading that began before this one ended doesn't have it.
                    this.asked_for.remove(&id);
                    if let Loadable::Ready(accounts) = &mut this.accounts {
                        accounts.show_head(id, head);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn replace(&mut self, accounts: Loadable<Accounts>, cx: &mut App) {
        if let Loadable::Ready(old) = std::mem::replace(&mut self.accounts, accounts) {
            old.forget(cx);
        }
    }

    fn show(&mut self, result: anyhow::Result<Accounts>, cx: &mut App) {
        self.refresh_failed = None;
        match (result, &self.accounts) {
            (Ok(accounts), _) => {
                self.problems
                    .retain(|id, problem| problem.seen_at.is_now(accounts.connection(*id)));
                self.refusal.take_if(|refusal| {
                    let again = refusal.again;
                    again.is_some_and(|id| !refusal.seen_at.is_now(accounts.connection(id)))
                });
                self.replace(Loadable::Ready(accounts), cx);
            }
            // The page is about to show the same.
            (Err(error), _) if is_signed_out(&error) => self.replace(Loadable::Idle, cx),
            (Err(error), Loadable::Ready(_)) => {
                let message = t_with("minecraftRefreshFailed", &[("error", &describe(error))]);
                self.refresh_failed = Some(message);
            }
            (Err(error), _) => self.accounts = Loadable::Failed(describe(error)),
        }
    }

    fn ended(&mut self, op: &Op, result: &Result<Outcome, SharedString>, cx: &mut Context<Self>) {
        if let Some(id) = op.account() {
            match result {
                Ok(Ok(())) => {
                    self.refusal = None;
                    // Being the default doesn't mend anything.
                    if !matches!(op, Op::MakeDefault(_)) {
                        self.problems.remove(&id);
                    }
                }
                Ok(Err(error)) => {
                    if let Some((text, remedy)) = op::lasting(error) {
                        // It is newer than what was said there.
                        self.refusal.take_if(|refusal| refusal.again == Some(id));
                        let problem = Problem {
                            text,
                            remedy,
                            seen_at: SeenAt::default(),
                        };
                        self.problems.insert(id, problem);
                    }
                }
                Err(_) => {}
            }
        }
        Players::changed(cx);
        self.refresh(cx);
    }

    /// Opens the browser at Microsoft and waits for its answer.
    fn connect(&mut self, again: Option<ConnectionId>, lock: Option<Lock>, cx: &mut Context<Self>) {
        if self.connecting.is_some() {
            return;
        }
        let (browser, opened) = oneshot::channel();
        let (cancel, cancelled) = oneshot::channel();
        let (waiting, answered) = oneshot::channel::<()>();
        let task = Backend::global(cx).start(cx, move |host| async move {
            let open = |url: &Url| {
                let _ = browser.send(url.to_string());
            };
            let cancelled = async move {
                // The host drops this once the browser has answered.
                let _waiting = waiting;
                let _ = cancelled.await;
            };
            let minecraft = host.minecraft();
            Ok(minecraft
                .connect(again, lock, open, cancelled, sign_in::pages())
                .await)
        });
        let answer = cx.spawn(async move |this, cx| {
            if let Ok(url) = opened.await {
                let _ = this.update(cx, |this, cx| {
                    if this
                        .connecting
                        .as_ref()
                        .is_some_and(Connecting::cancellable)
                    {
                        web::open_external(&url, cx);
                    }
                });
                let _ = answered.await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(connecting) = &mut this.connecting {
                        connecting.waiting = false;
                    }
                    cx.notify();
                });
            }
            let result = task
                .await
                .unwrap_or_else(|error| Err(MinecraftError::from(error).into()));
            let _ = this.update(cx, |this, cx| this.connected(result, cx));
        });
        self.refusal = None;
        self.connecting = Some(Connecting {
            waiting: true,
            again,
            cancel: Some(cancel),
            _answer: answer,
        });
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if let Some(connecting) = &mut self.connecting {
            connecting.cancel = None;
            cx.notify();
        }
    }

    fn connected(&mut self, result: Result<Connection, ConnectError>, cx: &mut Context<Self>) {
        let again = self
            .connecting
            .take()
            .and_then(|connecting| connecting.again);
        let refused = match result {
            Ok(connection) => {
                self.problems.remove(&connection.id);
                snackbar::show(cx, SnackbarKind::Success, t("minecraftConnected"));
                None
            }
            Err(ConnectError::NoAnswer(reason)) => {
                sign_in::describe(reason.into()).map(|text| (again, text))
            }
            // Another one can be connected once this one is gone.
            Err(ConnectError::Minecraft(MinecraftError::TooManyAccounts)) if again.is_some() => {
                Some((again, t("errorMinecraftNoRoomToConnectAgain")))
            }
            // The account to connect again has nothing to do with it. An outage
            // is no fault of either, and to another account its own words say it all.
            Err(ConnectError::Unfit(error))
                if again.is_some()
                    && !matches!(
                        error,
                        MinecraftError::OtherAccount
                            | MinecraftError::NotApproved
                            | MinecraftError::Failed(_)
                    ) =>
            {
                let error = op::words(error);
                let text = t_with("minecraftNothingChanged", &[("error", &error)]);
                Some((again, text))
            }
            // Its sign-in was replaced by that one, so its row is gone too.
            Err(ConnectError::Minecraft(error @ MinecraftError::NoMinecraft)) => {
                Some((None, op::words(error)))
            }
            Err(ConnectError::Unfit(error) | ConnectError::Minecraft(error)) => {
                Some((again, op::words(error)))
            }
        };
        self.refusal = refused.map(|(again, text)| {
            snackbar::show(cx, SnackbarKind::Error, text.clone());
            Refusal {
                again,
                text,
                seen_at: SeenAt::default(),
            }
        });
        // Part of it may have worked.
        Players::changed(cx);
        self.refresh(cx);
    }

    /// Why the account couldn't be connected again, or for none why another one
    /// couldn't be connected.
    fn refused(&self, again: Option<ConnectionId>) -> Option<SharedString> {
        let refusal = self.refusal.as_ref()?;
        (refusal.again == again).then(|| refusal.text.clone())
    }
}

impl Connecting {
    fn cancellable(&self) -> bool {
        self.waiting && self.cancel.is_some()
    }
}

fn button(id: &'static str, tone: Tone, label: &str, cx: &Context<MinecraftSection>) -> Button {
    widgets::small_pill_button(id, tone, t(label), None, cx).debug_selector(move || id.into())
}

fn line(text: impl Into<SharedString>) -> impl IntoElement {
    div().w_full().text_center().child(text.into())
}

fn buttons() -> Div {
    h_flex().w_full().flex_wrap().justify_center().gap_2()
}

impl MinecraftSection {
    /// Whether the section draws its card, or will most likely once it was
    /// read: the page keeps its place until then.
    pub fn has_card(&self) -> bool {
        !matches!(&self.accounts, Loadable::Ready(Accounts::Off(accounts)) if accounts.is_empty())
    }

    fn render_connecting(&self, connecting: &Connecting, cx: &mut Context<Self>) -> Div {
        let text = if connecting.waiting {
            "minecraftWaiting"
        } else {
            "minecraftFinishing"
        };
        let cancelling = connecting.cancel.is_none();
        v_flex()
            .w_full()
            .py_2()
            .gap_3()
            .items_center()
            .child(widgets::spinner())
            .child(line(t(text)))
            .when(connecting.waiting, |this| {
                this.child(
                    button("minecraft-cancel", Tone::Control, "cancel", cx)
                        .loading(cancelling)
                        .map(widgets::disabled_when(cancelling))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                )
            })
    }

    /// The button that connects the first account.
    fn connect_button(&self, asks_every_time: bool, cx: &mut Context<Self>) -> Button {
        button("minecraft-connect", Tone::Primary, "minecraftConnect", cx).on_click(cx.listener(
            move |_, _, window, cx| dialogs::connect(Reason::Another, asks_every_time, window, cx),
        ))
    }

    /// The button that adds to the players: another account, or a name to play
    /// offline with.
    fn add_button(
        &self,
        accounts: &[Shown],
        asks_every_time: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let mut accounts = accounts.iter().map(|shown| &shown.account);
        let locked = accounts.find(|account| account.password_needed);
        let locked = locked.map(|account| Whose::of(&account.connection, cx));
        let connecting = self.connecting.is_some();
        let section = cx.weak_entity();
        widgets::wide_button(
            "player-add",
            Tone::Positive,
            t("playerAdd"),
            MdIcon::Add,
            cx,
        )
        .debug_selector(|| "player-add".into())
        .with_menu(move |menu, _, _| {
            let (section, locked) = (section.clone(), locked.clone());
            let connect = move |window: &mut Window, cx: &mut App| {
                let _ = section.update(cx, |_, cx| {
                    dialogs::connect(Reason::Another, asks_every_time, window, cx)
                });
            };
            menu.item(
                entry(
                    "minecraft-connect-another",
                    "minecraftConnectTitle",
                    MdIcon::PersonAdd,
                    connect,
                )
                .disabled(connecting),
            )
            .item(entry(
                "offline-name-add",
                "offlineNameTitle",
                MdIcon::CloudOff,
                move |window, cx| dialogs::add_name(locked.clone(), window, cx),
            ))
        })
    }

    fn render_sign_in_again(&self, cx: &mut Context<Self>) -> Div {
        let again = button(
            "minecraft-sign-in-again",
            Tone::Primary,
            "minecraftSignInAgain",
            cx,
        );
        v_flex()
            .gap_3()
            .child(line(t("minecraftSignInAgainText")))
            .child(buttons().child(again.on_click(cx.listener(|_, _, _, cx| {
                cx.emit(Asks::SignInAgain);
            }))))
    }

    fn render_accounts(
        &self,
        accounts: &[Shown],
        offline_names: &[Profile],
        asks_every_time: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let protected = |shown: &Shown| shown.account.connection.protection == Protection::Password;
        let ask = accounts.iter().any(protected).then(|| {
            let ask = widgets::setting_switch("minecraft-ask-every-time", asks_every_time)
                .debug_selector(|| "minecraft-ask-every-time".into())
                .on_click(cx.listener(move |_, _, _, cx| {
                    InFlight::start(Op::AskEveryTime(!asks_every_time), cx);
                }));
            h_flex()
                .px_2()
                .gap_3()
                .child(ask)
                .child(div().min_w_0().child(t("minecraftAskEveryTime")))
        });
        let rows = accounts.iter().enumerate();
        let rows: Vec<_> = rows
            .map(|(index, shown)| self.render_row(index, shown, asks_every_time, cx))
            .collect();
        // They belong to whoever owns the game.
        let names = offline_names.iter().enumerate();
        let names: Vec<_> = names
            .filter(|_| !accounts.is_empty())
            .map(|(index, player)| row::offline_name(index, player, cx))
            .collect();
        v_flex()
            .w_full()
            .gap_2p5()
            .when(accounts.is_empty() && self.connecting.is_none(), |this| {
                this.child(line(t("minecraftIntro")))
                    .child(buttons().child(self.connect_button(asks_every_time, cx)))
            })
            .children(rows)
            .children(names)
            .children(ask)
    }
}

impl Render for MinecraftSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut title = "minecraftAccounts";
        let mut add = None;
        let mut hint = None;
        let body = match &self.accounts {
            Loadable::Idle | Loadable::Loading => {
                return motion::arriving(v_flex(), CARD, false, motion::PART);
            }
            Loadable::Ready(_) if !self.has_card() => {
                return motion::arriving(v_flex(), CARD, false, motion::PART);
            }
            Loadable::Failed(error) => v_flex().child(line(error.clone())),
            Loadable::Ready(Accounts::Off(accounts)) => {
                let rows = accounts.iter().enumerate();
                let rows: Vec<_> = rows
                    .map(|(index, shown)| self.render_turned_off(index, shown, cx))
                    .collect();
                v_flex()
                    .gap_2p5()
                    .child(line(t("minecraftTurnedOff")))
                    .children(rows)
            }
            Loadable::Ready(Accounts::SignInAgain) => self.render_sign_in_again(cx),
            Loadable::Ready(Accounts::On {
                accounts,
                asks_every_time,
                offline_names,
            }) => {
                if !accounts.is_empty() {
                    title = "players";
                    add = Some(self.add_button(accounts, *asks_every_time, cx));
                    hint = (!offline_names.is_empty()).then(|| t("offlineNamesHint"));
                }
                let connecting = self.connecting.as_ref();
                v_flex()
                    .gap_2p5()
                    .children(connecting.map(|connecting| self.render_connecting(connecting, cx)))
                    .child(self.render_accounts(accounts, offline_names, *asks_every_time, cx))
            }
        };
        let refused = self
            .refused(None)
            .map(|refusal| widgets::note(refusal).debug_selector(|| "minecraft-problem".into()));
        let refresh_failed = self.refresh_failed.clone().map(widgets::note);
        let card = widgets::panel()
            .debug_selector(|| "minecraft-section".into())
            .w_full()
            .flex_1()
            .p_4()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(
                        widgets::heading(t(title))
                            .px_1()
                            .text_lg()
                            .font_weight(FontWeight::EXTRA_BOLD),
                    )
                    .children(add),
            )
            .child(body)
            .children(hint.map(|hint| {
                div()
                    .mt_auto()
                    .px_1()
                    .text_sm()
                    .text_color(theme::palette().text_muted)
                    .child(hint)
            }))
            .children(widgets::strip_below(
                refused.into_iter().chain(refresh_failed),
                Inside::all(1.),
                theme::radius_panel(),
            ));
        motion::arriving(card, CARD, true, motion::PART)
    }
}
