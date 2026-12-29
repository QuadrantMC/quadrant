//! The Minecraft account connected to the signed-in Quadrant ID: connecting it
//! through the browser, its optional password, and disconnecting it.
//!
//! The section is there while someone is signed in, and draws nothing unless
//! the server offers Minecraft accounts or still has a connection from when it
//! did. What can be done to a connected
//! account is an [`Op`]. Connecting isn't one, since it waits for the browser
//! and can be cancelled: it belongs to the section and ends with it.

mod dialogs;
mod op;
#[cfg(feature = "screenshot")]
mod preview;
#[cfg(test)]
pub mod tests;

use gpui::{
    Context, Div, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    account::minecraft::{Connection, MinecraftError, Protection},
    error::is_signed_out,
    events::HostEvent,
};
use quadrant_host::{
    QuadrantHost,
    minecraft::{ConnectError, Lock},
};
use tokio::sync::oneshot;
use url::Url;

use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::{describe, t, t_with},
    loadable::Loadable,
    motion,
    ops::{self, Ended, InFlight, op_button, opener},
    sign_in,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    web,
    widgets::{self, Button},
};
use dialogs::Reason;
pub use dialogs::unlock;
pub use op::known_words;
use op::{Op, Outcome, Remedy};
#[cfg(feature = "screenshot")]
pub use preview::Preview;

/// The card's id for its entrance once the server has answered.
const CARD: &str = "minecraft-card";

/// Asks the page for a new sign-in to Quadrant ID, which may then use Minecraft
/// accounts.
pub struct SignInAgain;

/// What the server and this computer say of the account.
enum Account {
    /// The server doesn't offer Minecraft accounts. What is connected can only
    /// be disconnected.
    Off(Option<Connection>),
    /// The sign-in to Quadrant ID is from before Minecraft accounts.
    SignInAgain,
    On {
        connection: Option<Connection>,
        /// Whether this computer has to ask for the password.
        locked: bool,
        asks_every_time: bool,
    },
}

impl Account {
    async fn read(host: QuadrantHost) -> anyhow::Result<Self> {
        let minecraft = host.minecraft();
        let status = match minecraft.status().await {
            Err(MinecraftError::SignInAgain) => return Ok(Self::SignInAgain),
            status => status?,
        };
        if !status.enabled {
            return Ok(Self::Off(status.connection));
        }
        Ok(Self::On {
            connection: status.connection,
            locked: status.password_needed,
            asks_every_time: minecraft.asks_every_time()?,
        })
    }

    fn connection(&self) -> Option<&Connection> {
        match self {
            Self::On { connection, .. } | Self::Off(connection) => connection.as_ref(),
            Self::SignInAgain => None,
        }
    }
}

/// A failure that stays on screen until an action works, or until another
/// computer changes the connection.
struct Problem {
    text: SharedString,
    remedy: Option<Remedy>,
    /// The connection's revision when the account was first read after it.
    seen_at: Option<Option<i64>>,
}

impl Problem {
    fn new(text: SharedString, remedy: Option<Remedy>) -> Self {
        Self {
            text,
            remedy,
            seen_at: None,
        }
    }
}

/// A connection being made. Dropping it cancels the wait for the browser.
struct Connecting {
    /// Whether the browser hasn't answered yet.
    waiting: bool,
    /// Taken by Cancel. The host's answer says whether that came in time.
    cancel: Option<oneshot::Sender<()>>,
    _answer: Task<()>,
}

pub struct MinecraftSection {
    account: Loadable<Account>,
    /// Why the last reading after the first one failed; what it would have
    /// replaced stays.
    refresh_failed: Option<SharedString>,
    /// The newest reading; replacing it drops a stale answer.
    reading: Task<()>,
    connecting: Option<Connecting>,
    problem: Option<Problem>,
}

impl EventEmitter<SignInAgain> for MinecraftSection {}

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
        let mut section = Self {
            account: Loadable::Loading,
            refresh_failed: None,
            reading: Task::ready(()),
            connecting: None,
            problem: None,
        };
        section.refresh(cx);
        section
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.account.reload();
        let task = Backend::global(cx).run(cx, Account::read);
        self.reading = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.show(result);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn show(&mut self, result: anyhow::Result<Account>) {
        self.refresh_failed = None;
        match (result, &self.account) {
            (Ok(account), _) => {
                let revision = account.connection().map(|connection| connection.revision);
                self.problem
                    .take_if(|problem| *problem.seen_at.get_or_insert(revision) != revision);
                self.account = Loadable::Ready(account);
            }
            // The page is about to show the same.
            (Err(error), _) if is_signed_out(&error) => self.account = Loadable::Idle,
            (Err(error), Loadable::Ready(_)) => {
                let message = t_with("minecraftRefreshFailed", &[("error", &describe(error))]);
                self.refresh_failed = Some(message);
            }
            (Err(error), _) => self.account = Loadable::Failed(describe(error)),
        }
    }

    fn ended(&mut self, op: &Op, result: &Result<Outcome, SharedString>, cx: &mut Context<Self>) {
        match result {
            Ok(Ok(())) if !matches!(op, Op::AskEveryTime(_)) => self.problem = None,
            Ok(Err(error)) => {
                if let Some((text, remedy)) = op::lasting(error) {
                    self.problem = Some(Problem::new(text, Some(remedy)));
                }
            }
            Ok(Ok(())) | Err(_) => {}
        }
        self.refresh(cx);
    }

    /// Opens the browser at Microsoft and waits for its answer.
    fn connect(&mut self, lock: Option<Lock>, cx: &mut Context<Self>) {
        if self.connecting.is_some() {
            return;
        }
        let (browser, opened) = oneshot::channel();
        let (cancel, cancelled) = oneshot::channel();
        let (waiting, answered) = oneshot::channel::<()>();
        let task = Backend::global(cx).run(cx, move |host| async move {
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
                .connect(lock, open, cancelled, sign_in::pages())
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
        self.problem = None;
        self.connecting = Some(Connecting {
            waiting: true,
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
        self.connecting = None;
        self.problem = match result {
            Ok(_) => {
                snackbar::show(cx, SnackbarKind::Success, t("minecraftConnected"));
                None
            }
            Err(ConnectError::NoAnswer(reason)) => {
                sign_in::describe(reason.into()).map(|text| Problem::new(text, None))
            }
            Err(ConnectError::Minecraft(error)) => {
                let remedy = op::lasting(&error).map(|(_, remedy)| remedy);
                Some(Problem::new(op::words(error), remedy))
            }
        };
        if let Some(problem) = &self.problem {
            snackbar::show(cx, SnackbarKind::Error, problem.text.clone());
        }
        // Part of it may have worked.
        self.refresh(cx);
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

fn name_line(connection: &Connection) -> Div {
    let who = match &connection.name {
        Some(name) => t_with("minecraftConnectedAs", &[("name", name)]),
        None => t("minecraftConnectedUnnamed"),
    };
    div().font_weight(FontWeight::BOLD).child(line(who))
}

fn disconnect_button(cx: &mut Context<MinecraftSection>) -> impl IntoElement {
    op_button(
        button(
            "minecraft-disconnect",
            Tone::DestructiveControl,
            "minecraftDisconnect",
            cx,
        ),
        Op::Disconnect,
        |_: &mut MinecraftSection, op, window, cx| dialogs::disconnect(op, window, cx),
        cx,
    )
}

fn buttons() -> Div {
    h_flex().w_full().flex_wrap().justify_center().gap_2()
}

impl MinecraftSection {
    /// The problem, or what the server says is wrong with the connection.
    fn warning(&self) -> Option<SharedString> {
        // While the feature is off, nothing can be done about either.
        if self.connecting.is_some() || matches!(self.account, Loadable::Ready(Account::Off(_))) {
            return None;
        }
        let ended = || match &self.account {
            Loadable::Ready(account) => account.connection().is_some_and(|it| it.needs_reconnect),
            _ => false,
        };
        let problem = self.problem.as_ref().map(|problem| problem.text.clone());
        problem.or_else(|| ended().then(|| t("errorMinecraftReconnectNeeded")))
    }

    fn render_connecting(&self, connecting: &Connecting, cx: &mut Context<Self>) -> Div {
        let text = if connecting.waiting {
            "minecraftWaiting"
        } else {
            "minecraftFinishing"
        };
        let cancelling = connecting.cancel.is_none();
        v_flex()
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

    fn render_unconnected(&self, asks_every_time: bool, cx: &mut Context<Self>) -> Div {
        v_flex()
            .gap_3()
            .child(line(t("minecraftIntro")))
            .child(buttons().child(
                button("minecraft-connect", Tone::Primary, "minecraftConnect", cx).on_click(
                    cx.listener(move |_, _, window, cx| {
                        dialogs::connect(Reason::First, asks_every_time, window, cx)
                    }),
                ),
            ))
    }

    fn render_turned_off(&self, connection: &Connection, cx: &mut Context<Self>) -> Div {
        v_flex()
            .gap_3()
            .child(name_line(connection))
            .child(line(t("minecraftTurnedOff")))
            .child(buttons().child(disconnect_button(cx)))
    }

    fn render_connection(
        &self,
        connection: &Connection,
        locked: bool,
        asks_every_time: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let has_password = connection.protection == Protection::Password;
        let remedy = self.problem.as_ref().and_then(|problem| problem.remedy);
        let refused = connection.needs_reconnect || remedy == Some(Remedy::Reconnect);
        let unproven = connection.name.is_none() || remedy == Some(Remedy::TryAgain);
        let protection = if has_password {
            "minecraftHasPassword"
        } else {
            "minecraftNoPassword"
        };

        let connect_again = {
            let tone = if refused {
                Tone::Primary
            } else {
                Tone::Control
            };
            button("minecraft-connect-again", tone, "minecraftConnectAgain", cx).on_click(
                cx.listener(move |_, _, window, cx| {
                    let reason = Reason::Again {
                        had_password: has_password,
                    };
                    dialogs::connect(reason, asks_every_time, window, cx)
                }),
            )
        };
        let password_buttons = |cx: &mut Context<Self>| {
            let change = button(
                "minecraft-change-password",
                Tone::Control,
                "minecraftChangePassword",
                cx,
            );
            let remove = button(
                "minecraft-remove-password",
                Tone::Control,
                "minecraftRemovePassword",
                cx,
            );
            [
                opener(
                    change,
                    |op| matches!(op, Op::ChangePassword { .. }),
                    |_: &mut Self, window, cx| dialogs::change_password(window, cx),
                    cx,
                ),
                opener(
                    remove,
                    |op| matches!(op, Op::RemovePassword(_)),
                    |_: &mut Self, window, cx| dialogs::remove_password(window, cx),
                    cx,
                ),
            ]
        };
        let actions = buttons()
            .when(!refused && locked, |this| {
                let unlock = button("minecraft-unlock", Tone::Primary, "minecraftUnlock", cx);
                this.child(opener(
                    unlock,
                    |op| matches!(op, Op::Unlock(_)),
                    |_: &mut Self, window, cx| dialogs::unlock(|_, _| {}, window, cx),
                    cx,
                ))
            })
            .when(!refused && !locked, |this| {
                let (tone, label) = if unproven {
                    (Tone::Primary, "tryAgain")
                } else {
                    (Tone::Control, "minecraftCheck")
                };
                let check = button("minecraft-check", tone, label, cx);
                if !(has_password && asks_every_time) {
                    return this.child(op_button(check, Op::Check, ops::start, cx));
                }
                // Only the password can renew the sign-in here.
                this.child(opener(
                    check,
                    |op| matches!(op, Op::Unlock(_)),
                    |_: &mut Self, window, cx| dialogs::unlock(|_, _| {}, window, cx),
                    cx,
                ))
            })
            .when(!refused && has_password, |this| {
                this.children(password_buttons(cx))
            })
            .when(!refused && !has_password, |this| {
                this.child(
                    button(
                        "minecraft-add-password",
                        Tone::Control,
                        "minecraftAddPassword",
                        cx,
                    )
                    .on_click(cx.listener(move |_, _, window, cx| {
                        dialogs::connect(Reason::AddPassword, asks_every_time, window, cx)
                    })),
                )
            })
            .child(connect_again)
            .child(disconnect_button(cx));

        v_flex()
            .gap_3()
            .child(name_line(connection))
            .child(line(t(protection)))
            .when(!refused && locked, |this| {
                this.child(line(t("minecraftLocked")))
            })
            .when(!refused && has_password, |this| {
                let ask = widgets::setting_switch("minecraft-ask-every-time", asks_every_time)
                    .debug_selector(|| "minecraft-ask-every-time".into())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        InFlight::start(Op::AskEveryTime(!asks_every_time), cx);
                    }));
                this.child(
                    h_flex()
                        .justify_center()
                        .gap_3()
                        .child(ask)
                        .child(div().min_w_0().child(t("minecraftAskEveryTime"))),
                )
            })
            .child(actions)
    }
}

impl Render for MinecraftSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let body = match (&self.account, &self.connecting) {
            (Loadable::Idle | Loadable::Loading | Loadable::Ready(Account::Off(None)), _) => {
                return motion::arriving(v_flex(), CARD, false, motion::PART);
            }
            (Loadable::Failed(error), _) => v_flex().child(line(error.clone())),
            (Loadable::Ready(Account::Off(Some(connection))), _) => {
                self.render_turned_off(connection, cx)
            }
            (Loadable::Ready(Account::SignInAgain), _) => v_flex()
                .gap_3()
                .child(line(t("minecraftSignInAgainText")))
                .child(
                    buttons().child(
                        button(
                            "minecraft-sign-in-again",
                            Tone::Primary,
                            "minecraftSignInAgain",
                            cx,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SignInAgain))),
                    ),
                ),
            (Loadable::Ready(Account::On { .. }), Some(connecting)) => {
                self.render_connecting(connecting, cx)
            }
            (
                Loadable::Ready(Account::On {
                    connection,
                    locked,
                    asks_every_time,
                }),
                None,
            ) => match connection {
                None => self.render_unconnected(*asks_every_time, cx),
                Some(connection) => {
                    self.render_connection(connection, *locked, *asks_every_time, cx)
                }
            },
        };
        let note = |text: SharedString| {
            div()
                .text_center()
                .text_sm()
                .text_color(p.text_danger)
                .child(text)
        };
        let card = v_flex()
            .debug_selector(|| "minecraft-section".into())
            .w_full()
            .mt_4()
            .p_4()
            .gap_3()
            .rounded(theme::radius_card())
            .bg(p.surface)
            .child(
                widgets::heading(t("minecraftAccount"))
                    .text_center()
                    .text_lg()
                    .font_weight(FontWeight::EXTRA_BOLD),
            )
            .when_some(self.warning(), |this, warning| {
                this.child(
                    div()
                        .debug_selector(|| "minecraft-problem".into())
                        .child(widgets::warning_box(warning)),
                )
            })
            .child(body)
            .children(self.refresh_failed.clone().map(note));
        motion::arriving(card, CARD, true, motion::PART)
    }
}
