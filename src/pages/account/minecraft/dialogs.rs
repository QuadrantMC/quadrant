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
    MinecraftError,
    secret::{Password, PasswordRefusal},
};
use quadrant_host::minecraft::Lock;

use super::{
    MinecraftSection,
    op::{Op, Outcome},
};
use crate::{
    dialog::{self, Ask, Ready},
    i18n::{t, t_with},
    ops::InFlight,
    theme, widgets,
};

/// Why the user is sent to Microsoft.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    First,
    /// To replace a connection, which may have had a password.
    Again {
        had_password: bool,
    },
    /// Turning a password on takes a fresh sign-in.
    AddPassword,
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
                    this.child(problem(wrong))
                }),
            )
    }
}

fn field(label: &str, selector: &'static str, input: &Entity<InputState>) -> Div {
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

fn problem(text: SharedString) -> Div {
    hint(text).text_color(theme::palette().text_danger)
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
    let protect = cx.new(|_| {
        matches!(
            reason,
            Reason::AddPassword | Reason::Again { had_password: true }
        )
    });
    let ask_every_time = cx.new(|_| asks_every_time);
    let password = NewPassword::new(window, cx);
    let title = match reason {
        Reason::First => "minecraftConnectTitle",
        Reason::Again { .. } => "minecraftConnectAgainTitle",
        Reason::AddPassword => "minecraftAddPassword",
    };
    let body = {
        let (protect, ask_every_time) = (protect.clone(), ask_every_time.clone());
        let password = password.clone();
        move |_: &mut Window, cx: &mut App| {
            let protects = *protect.read(cx);
            v_flex()
                .gap_4()
                .child(t(match reason {
                    Reason::First => "minecraftConnectText",
                    Reason::Again { .. } => "minecraftReplaceText",
                    Reason::AddPassword => "minecraftAddPasswordText",
                }))
                .when(reason != Reason::AddPassword, |this| {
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
                .when(
                    !protects && reason == Reason::Again { had_password: true },
                    |this| {
                        this.child(
                            div()
                                .debug_selector(|| "minecraft-password-dropped".into())
                                .child(widgets::warning_note(t("minecraftPasswordDropped"))),
                        )
                    },
                )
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
    let ready = {
        let chosen = chosen.clone();
        move |cx: &App| ready_if(chosen(cx).is_some(), cx)
    };
    let section = cx.weak_entity();
    let confirm = move |dialog, window: &mut Window, cx: &mut App| {
        if let Some(lock) = chosen(cx) {
            window.close_dialog_by_id(dialog, cx);
            let _ = section.update(cx, |section, cx| section.connect(lock, cx));
        }
    };
    Ask::new(t(title), t("minecraftOpenBrowser"))
        .of_launcher()
        .open_form(body, ready, confirm, window, cx);
}

/// Asks for the password, and runs `then` once it was right.
pub fn unlock(
    then: impl FnOnce(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let ask = Ask::new(t("minecraftUnlockTitle"), t("minecraftUnlock")).of_launcher();
    let op = |current, _: &App| Some(Op::Unlock(current));
    with_password(ask, "minecraftUnlockText", None, op, then, window, cx);
}

pub fn remove_password(window: &mut Window, cx: &mut App) {
    let ask = Ask::new(
        t("minecraftRemovePassword"),
        t("minecraftRemovePasswordConfirm"),
    )
    .of_launcher();
    let op = |current, _: &App| Some(Op::RemovePassword(current));
    let text = "minecraftRemovePasswordText";
    with_password(ask, text, None, op, |_, _| {}, window, cx);
}

pub fn change_password(window: &mut Window, cx: &mut App) {
    let ask = Ask::new(
        t("minecraftChangePassword"),
        t("minecraftChangePasswordConfirm"),
    )
    .of_launcher();
    let new = NewPassword::new(window, cx);
    let chosen = new.clone();
    let op = move |current, cx: &App| {
        let new = chosen.read(cx).ok()?;
        Some(Op::ChangePassword { current, new })
    };
    with_password(
        ask,
        "minecraftChangePasswordText",
        Some(new),
        op,
        |_, _| {},
        window,
        cx,
    );
}

/// Asks for the current password, and the `new` one's fields when there are
/// some, runs what `op` makes of them, and `then` once that worked.
fn with_password(
    ask: Ask,
    text: &'static str,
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
                .child(t(text))
                .child(
                    field(label, "minecraft-current-password", &current)
                        .when_some(wrong, |this, wrong| this.child(problem(wrong))),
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
        move |cx: &App| ready_if(chosen(cx).is_some(), cx)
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

fn ready_if(complete: bool, cx: &App) -> Ready {
    if InFlight::<Op>::is_any(cx, |_| true) {
        Ready::Working
    } else if complete {
        Ready::Yes
    } else {
        Ready::No
    }
}

pub fn disconnect(op: Op, window: &mut Window, cx: &mut App) {
    Ask::destructive(t("minecraftDisconnectTitle"), t("minecraftDisconnect"))
        .of_launcher()
        .open(
            dialog::text(t("minecraftDisconnectText")),
            move |_, cx| {
                InFlight::start(op, cx);
            },
            window,
            cx,
        );
}
