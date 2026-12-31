//! The section's dialogs. The ones that take the current password stay open
//! when it is wrong or the server can't be reached, so nothing is typed twice.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{
    WindowExt as _,
    dialog::DialogId,
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use quadrant_core::account::minecraft::{
    Connection, ConnectionId, MinecraftError, Protection,
    offline_name::OfflineName,
    secret::{Password, PasswordRefusal},
};
use quadrant_host::minecraft::{Lock, NoPlayer};

use super::{
    MinecraftSection,
    op::{Op, Outcome},
};
use crate::{
    dialog::{self, Ask, Ready},
    i18n::{t, t_with},
    ops::{InFlight, Op as _},
    prefs::Prefs,
    theme, widgets,
};

/// Why the user is sent to Microsoft.
#[derive(Clone)]
pub enum Reason {
    /// To connect one more account.
    Another,
    /// To renew a connection, which may have had a password.
    Again { whose: Whose, had_password: bool },
    /// Turning a password on takes a fresh sign-in.
    AddPassword(Whose),
}

impl Reason {
    pub fn again(connection: &Connection, cx: &App) -> Self {
        Self::Again {
            whose: Whose::of(connection, cx),
            had_password: connection.protection == Protection::Password,
        }
    }

    /// The connection that it makes anew.
    fn connection(&self) -> Option<ConnectionId> {
        match self {
            Self::Another => None,
            Self::Again { whose, .. } | Self::AddPassword(whose) => Some(whose.id),
        }
    }

    fn had_password(&self) -> bool {
        matches!(
            self,
            Self::Again {
                had_password: true,
                ..
            }
        )
    }
}

/// The account a dialog is about.
#[derive(Clone)]
pub struct Whose {
    pub id: ConnectionId,
    /// As it may be shown, once it is known.
    pub name: Option<SharedString>,
}

impl Whose {
    pub fn of(connection: &Connection, cx: &App) -> Self {
        Self {
            id: connection.id,
            name: shown(connection.name.as_deref(), cx),
        }
    }

    /// Whoever there was nobody to play as for want of.
    pub fn of_player(nobody: &NoPlayer, cx: &App) -> Option<Self> {
        Some(Self {
            id: nobody.connection?,
            name: shown(nobody.name.as_deref(), cx),
        })
    }

    /// The words of `key`, or of `<key>Unnamed`, since no name fits into every
    /// sentence.
    pub fn text(&self, key: &str) -> SharedString {
        match &self.name {
            Some(name) => t_with(key, &[("name", name)]),
            None => t(&format!("{key}Unnamed")),
        }
    }
}

fn shown(name: Option<&str>, cx: &App) -> Option<SharedString> {
    name.map(|name| Prefs::hide(name, cx))
}

pub fn password_input(window: &mut Window, cx: &mut App) -> Entity<InputState> {
    cx.new(|cx| InputState::new(window, cx).masked(true))
}

/// What is typed in `input` as a password, or what to say about it.
fn typed(input: &Entity<InputState>, cx: &App) -> Result<Password, Option<SharedString>> {
    Password::new(input.read(cx).value().to_string()).map_err(|refusal| match refusal {
        PasswordRefusal::Empty => None,
        PasswordRefusal::TooLong => {
            let most = Password::MAX_CHARS.to_string();
            Some(t_with("minecraftPasswordTooLong", &[("count", &most)]))
        }
    })
}

/// A new password, typed twice.
#[derive(Clone)]
struct NewPassword {
    password: Entity<InputState>,
    repeated: Entity<InputState>,
}

impl NewPassword {
    fn new(window: &mut Window, cx: &mut App) -> Self {
        Self {
            password: password_input(window, cx),
            repeated: password_input(window, cx),
        }
    }

    fn read(&self, cx: &App) -> Result<Password, Option<SharedString>> {
        let password = typed(&self.password, cx)?;
        let repeated = self.repeated.read(cx).value();
        if repeated == self.password.read(cx).value() {
            return Ok(password);
        }
        Err((!repeated.is_empty()).then(|| t("minecraftPasswordsDiffer")))
    }

    fn fields(&self, label: &str, cx: &App) -> Div {
        let short = typed(&self.password, cx).is_ok_and(|password| password.is_short());
        v_flex()
            .gap_4()
            .child(
                field(label, "minecraft-new-password", &self.password).when(short, |this| {
                    this.child(
                        hint(t("minecraftPasswordShort"))
                            .debug_selector(|| "minecraft-short-password".into()),
                    )
                }),
            )
            .child(
                field(
                    "minecraftRepeatPassword",
                    "minecraft-repeat-password",
                    &self.repeated,
                )
                .when_some(self.read(cx).err().flatten(), |this, wrong| {
                    this.child(widgets::note(wrong))
                }),
            )
    }
}

pub fn field(label: &str, selector: &'static str, input: &Entity<InputState>) -> Div {
    let label = t(label);
    v_flex()
        .gap_2()
        .child(div().font_weight(FontWeight::BOLD).child(label.clone()))
        .child(
            div()
                .debug_selector(move || selector.into())
                .child(theme::field(
                    Input::new(input)
                        .aria_label(label)
                        .appearance(false)
                        .h_10()
                        .rounded(theme::radius_pill()),
                )),
        )
}

fn hint(text: SharedString) -> Div {
    div()
        .text_sm()
        .text_color(theme::palette().text_muted)
        .child(text)
}

/// A switch for `on` beside its label.
fn switch(id: &'static str, label: &str, on: &Entity<bool>, cx: &App) -> Div {
    let is_on = *on.read(cx);
    let on = on.clone();
    h_flex()
        .gap_3()
        .child(
            widgets::setting_switch(id, is_on)
                .debug_selector(move || id.into())
                .on_click(move |_, window, cx| {
                    on.update(cx, |on, _| *on = !*on);
                    window.refresh();
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .font_weight(FontWeight::BOLD)
                .child(t(label)),
        )
}

/// Asks how to keep the sign-in, then sends the user to Microsoft.
pub fn connect(
    reason: Reason,
    asks_every_time: bool,
    window: &mut Window,
    cx: &mut Context<MinecraftSection>,
) {
    let adds_password = matches!(reason, Reason::AddPassword(_));
    let protect = cx.new(|_| adds_password || reason.had_password());
    let ask_every_time = cx.new(|_| asks_every_time);
    let password = NewPassword::new(window, cx);
    let title = match reason {
        Reason::Another => "minecraftConnectTitle",
        Reason::Again { .. } => "minecraftConnectAgainTitle",
        Reason::AddPassword(_) => "minecraftAddPassword",
    };
    let body = {
        let (protect, ask_every_time) = (protect.clone(), ask_every_time.clone());
        let (password, reason) = (password.clone(), reason.clone());
        move |_: &mut Window, cx: &mut App| {
            let protects = *protect.read(cx);
            let text = match &reason {
                Reason::Another => t("minecraftConnectText"),
                Reason::Again { whose, .. } => whose.text("minecraftReplaceText"),
                Reason::AddPassword(_) => t("minecraftAddPasswordText"),
            };
            v_flex()
                .gap_4()
                .child(text)
                .when(!adds_password, |this| {
                    this.child(switch(
                        "minecraft-protect",
                        "minecraftProtect",
                        &protect,
                        cx,
                    ))
                })
                .when(protects, |this| {
                    this.child(hint(t("minecraftProtectHint")))
                        .child(password.fields("minecraftPassword", cx))
                        .child(switch(
                            "minecraft-connect-ask-every-time",
                            "minecraftAskEveryTime",
                            &ask_every_time,
                            cx,
                        ))
                })
                .when(!protects && reason.had_password(), |this| {
                    this.child(
                        widgets::note(t("minecraftPasswordDropped"))
                            .debug_selector(|| "minecraft-password-dropped".into()),
                    )
                })
        }
    };
    // How confirming locks the connection, if at all, or nothing while the passwords don't do.
    let chosen = move |cx: &App| {
        if !*protect.read(cx) {
            return Some(None);
        }
        Some(Some(Lock {
            password: password.read(cx).ok()?,
            ask_every_time: *ask_every_time.read(cx),
        }))
    };
    let again = reason.connection();
    let ready = {
        let chosen = chosen.clone();
        move |cx: &App| {
            let is_its = |op: &Op| op.account().is_some() && op.account() == again;
            ready_if(chosen(cx).is_some(), InFlight::is_any(cx, is_its))
        }
    };
    let section = cx.weak_entity();
    let confirm = move |dialog, window: &mut Window, cx: &mut App| {
        if let Some(lock) = chosen(cx) {
            window.close_dialog_by_id(dialog, cx);
            let _ = section.update(cx, |section, cx| section.connect(again, lock, cx));
        }
    };
    Ask::new(t(title), t("minecraftOpenBrowser"))
        .of_launcher()
        .open_form(body, ready, confirm, window, cx);
}

/// Asks for the password of `whose`, and runs `then` once it was right.
pub fn unlock(
    whose: &Whose,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let ask = Ask::new(t("minecraftUnlockTitle"), t("minecraftUnlock")).of_launcher();
    let id = whose.id;
    let op = move |current, _: &App| Some(Op::Unlock(id, current));
    let text = whose.text("minecraftUnlockText");
    with_password(ask, text, None, op, then, window, cx);
}

pub fn remove_password(whose: &Whose, window: &mut Window, cx: &mut App) {
    let ask = Ask::new(
        t("minecraftRemovePassword"),
        t("minecraftRemovePasswordConfirm"),
    )
    .of_launcher();
    let id = whose.id;
    let op = move |current, _: &App| Some(Op::RemovePassword(id, current));
    let text = whose.text("minecraftRemovePasswordText");
    with_password(ask, text, None, op, |_, _| {}, window, cx);
}

pub fn change_password(whose: &Whose, window: &mut Window, cx: &mut App) {
    let ask = Ask::new(
        t("minecraftChangePassword"),
        t("minecraftChangePasswordConfirm"),
    )
    .of_launcher();
    let new = NewPassword::new(window, cx);
    let (id, chosen) = (whose.id, new.clone());
    let op = move |current, cx: &App| {
        let new = chosen.read(cx).ok()?;
        Some(Op::ChangePassword { id, current, new })
    };
    let text = whose.text("minecraftChangePasswordText");
    with_password(ask, text, Some(new), op, |_, _| {}, window, cx);
}

/// Asks for the current password, and the `new` one's fields when there are
/// some, runs what `op` makes of them, and `then` once that worked.
fn with_password(
    ask: Ask,
    text: SharedString,
    new: Option<NewPassword>,
    op: impl Fn(Password, &App) -> Option<Op> + 'static,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let current = password_input(window, cx);
    let refused = cx.new(|_| false);
    let label = if new.is_some() {
        "minecraftCurrentPassword"
    } else {
        "minecraftPassword"
    };
    let body = {
        let (current, refused) = (current.clone(), refused.clone());
        move |_: &mut Window, cx: &mut App| {
            let wrong = refused
                .read(cx)
                .then(|| t("errorMinecraftWrongPassword"))
                .or_else(|| typed(&current, cx).err().flatten());
            v_flex()
                .gap_4()
                .child(text.clone())
                .child(
                    field(label, "minecraft-current-password", &current)
                        .when_some(wrong, |this, wrong| this.child(widgets::note(wrong))),
                )
                .children(
                    new.as_ref()
                        .map(|new| new.fields("minecraftNewPassword", cx)),
                )
        }
    };
    let chosen = Rc::new(move |cx: &App| op(typed(&current, cx).ok()?, cx));
    let ready = {
        let chosen = chosen.clone();
        move |cx: &App| {
            let op = chosen(cx);
            let waits = |op: &Op| InFlight::is_any(cx, |running| op.waits_for(running));
            ready_if(op.is_some(), op.as_ref().is_some_and(waits))
        }
    };
    let then = Rc::new(Cell::new(Some(then)));
    let confirm = move |dialog, window: &mut Window, cx: &mut App| {
        if let Some(op) = chosen(cx) {
            let then = then.clone();
            let then = move |window: &mut Window, cx: &mut App| {
                if let Some(then) = then.take() {
                    then(window, cx);
                }
            };
            run(op, dialog, refused.clone(), then, window, cx);
        }
    };
    ask.open_form(body, ready, confirm, window, cx);
}

/// Runs `op` for the open `dialog`, and closes that unless another try with it
/// may work, and then runs `then` if it did.
fn run(
    op: Op,
    dialog: DialogId,
    refused: Entity<bool>,
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &Window,
    cx: &mut App,
) {
    let handle = window.window_handle();
    let ended = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
        let wrong = matches!(result, Ok(Err(MinecraftError::WrongPassword)));
        refused.update(cx, |refused, _| *refused = wrong);
        let stays = wrong || result.is_err();
        let worked = matches!(result, Ok(Ok(())));
        let _ = handle.update(cx, |_, window, cx| {
            if stays {
                window.refresh();
            } else {
                window.close_dialog_by_id(dialog, cx);
                if worked {
                    then(window, cx);
                }
            }
        });
    };
    InFlight::start_then(op, ended, cx);
}

/// Asks for a name to play offline with. It stays open until one was added, or
/// makes way for the password of `locked` when only that can prove that the user
/// owns the game.
pub fn add_name(locked: Option<Whose>, window: &mut Window, cx: &mut App) {
    let input = cx.new(|cx| InputState::new(window, cx));
    let chosen = {
        let input = input.clone();
        move |cx: &App| OfflineName::new(input.read(cx).value().trim())
    };
    let body = move |_: &mut Window, _: &mut App| {
        v_flex()
            .gap_4()
            .child(t("offlineNameText"))
            .child(field("offlineName", "offline-name", &input).child(hint(t("offlineNameRule"))))
    };
    let ready = {
        let chosen = chosen.clone();
        move |cx: &App| {
            let adds = |op: &Op| matches!(op, Op::AddName(_) | Op::RemoveName(_));
            ready_if(chosen(cx).is_some(), InFlight::is_any(cx, adds))
        }
    };
    let confirm = move |dialog, window: &mut Window, cx: &mut App| {
        let Some(name) = chosen(cx) else {
            return;
        };
        let op = Op::AddName(name);
        let (again, locked) = (op.clone(), locked.clone());
        let handle = window.window_handle();
        let ended = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
            let _ = handle.update(cx, |_, window, cx| match (result, &locked) {
                (Ok(Ok(())), _) => window.close_dialog_by_id(dialog, cx),
                (Ok(Err(MinecraftError::PasswordRequired)), Some(whose)) => {
                    window.close_dialog_by_id(dialog, cx);
                    let add = |_: &mut Window, cx: &mut App| {
                        InFlight::start(again, cx);
                    };
                    unlock(whose, add, window, cx);
                }
                _ => window.refresh(),
            });
        };
        InFlight::start_then(op, ended, cx);
    };
    Ask::new(t("offlineNameTitle"), t("offlineNameAdd"))
        .of_launcher()
        .open_form(body, ready, confirm, window, cx);
}

pub fn ready_if(complete: bool, working: bool) -> Ready {
    if working {
        Ready::Working
    } else if complete {
        Ready::Yes
    } else {
        Ready::No
    }
}

/// Asks before disconnecting `whose`. While something else is done to the
/// account it can't be confirmed yet.
pub fn disconnect(whose: &Whose, window: &mut Window, cx: &mut App) {
    let title = whose.text("minecraftDisconnectTitle");
    let op = Op::Disconnect(whose.id);
    let ready = {
        let op = op.clone();
        move |cx: &App| ready_if(true, InFlight::is_any(cx, |running| op.waits_for(running)))
    };
    Ask::destructive(title, t("minecraftDisconnect"))
        .of_launcher()
        .open_form(
            dialog::text(t("minecraftDisconnectText")),
            ready,
            move |dialog, window, cx| {
                window.close_dialog_by_id(dialog, cx);
                InFlight::start(op.clone(), cx);
            },
            window,
            cx,
        );
}
