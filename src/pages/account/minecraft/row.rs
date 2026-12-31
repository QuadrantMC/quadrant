//! A connected account in the section: whether it is the default, who it is,
//! what it needs, and what can be done to it.

use gpui::{
    App, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, h_flex, v_flex};
use quadrant_core::account::minecraft::{Connection, Protection, xbox::Profile};

use super::{
    Asks, MinecraftSection, Shown,
    dialogs::{self, Reason, Whose},
    op::{Op, Remedy},
    picture::Picture,
};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    ops::{self, InFlight, op_button, opener},
    pages::modpacks::menu::{button as menu_button, danger_entry, entry},
    prefs::Prefs,
    theme::{self, Tone},
    widgets::{self, Button, Inside},
};

/// What an account needs before it can be used, if anything.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Needs {
    Nothing,
    /// Another sign-in at Microsoft.
    Reconnect,
    Password,
    /// A new try, once something outside Quadrant was seen to.
    Check,
}

/// An account's name as it may be shown, or that it has none yet.
pub fn title(connection: &Connection, cx: &App) -> SharedString {
    match &connection.name {
        Some(name) => Prefs::hide(name, cx),
        None => t("minecraftAccount"),
    }
}

fn button(part: &str, index: usize, tone: Tone, label: &str, cx: &App) -> Button {
    let id = format!("minecraft-{part}-{index}");
    widgets::small_pill_button(SharedString::from(id.clone()), tone, t(label), None, cx)
        .debug_selector(move || id)
}

fn head(shown: Option<&Picture>) -> Div {
    let p = theme::palette();
    let place = div()
        .flex_none()
        .size(px(44.))
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded(theme::radius_tile())
        .bg(p.surface);
    match shown {
        Some(head) => place
            .debug_selector(|| "minecraft-head".into())
            .child(head.element().size_full().rounded(theme::radius_tile())),
        None => place.child(Icon::new(MdIcon::Person).size_6().text_color(p.text_muted)),
    }
}

fn card() -> Div {
    v_flex()
        .w_full()
        .p_3()
        .gap_2()
        .rounded(theme::radius_card())
        .bg(theme::palette().card)
}

fn who(connection: &Connection, line: SharedString, cx: &App) -> Div {
    let p = theme::palette();
    v_flex()
        .flex_1()
        .min_w(rems(9.))
        .child(
            h_flex()
                .flex_wrap()
                .gap_x_2()
                .child(
                    div()
                        .min_w_0()
                        .font_weight(FontWeight::BOLD)
                        .child(title(connection, cx)),
                )
                .when(connection.is_default, |this| {
                    let label = t("minecraftDefault");
                    this.child(widgets::badge(
                        label,
                        None,
                        p.synced_badge_fill,
                        p.synced_badge_text,
                    ))
                }),
        )
        .child(div().text_sm().text_color(p.text_muted).child(line))
}

/// The names to play offline with, and the button that adds one.
pub(super) fn offline_names(
    names: &[Profile],
    accounts: &[Shown],
    cx: &mut Context<MinecraftSection>,
) -> Div {
    let p = theme::palette();
    let mut accounts = accounts.iter().map(|shown| &shown.account);
    let locked = accounts.find(|account| account.password_needed);
    let locked = locked.map(|account| Whose::of(&account.connection, cx));
    let add = widgets::small_pill_button(
        "offline-name-add",
        Tone::Control,
        t("offlineNameAddEllipsis"),
        None,
        cx,
    )
    .debug_selector(|| "offline-name-add".into())
    .on_click(move |_, window, cx| dialogs::add_name(locked.clone(), window, cx));
    let title = h_flex()
        .w_full()
        .flex_wrap()
        .justify_between()
        .gap_2()
        .pl_1()
        .child(
            v_flex()
                .flex_1()
                .min_w(rems(12.))
                .child(div().font_weight(FontWeight::BOLD).child(t("offlineNames")))
                .child(
                    div()
                        .text_sm()
                        .text_color(p.text_muted)
                        .child(t("offlineNamesHint")),
                ),
        )
        .child(add);
    let rows = names.iter().enumerate().map(|(index, player)| {
        let name = Prefs::hide(&player.name, cx);
        let label = t_with("offlineNameRemove", &[("name", &name)]);
        let remove = button(
            "remove-name",
            index,
            Tone::Neutral,
            "offlineNameRemoveShort",
            cx,
        )
        .accessibility_label(label);
        let row = h_flex().w_full().flex_wrap().gap_3();
        card()
            .debug_selector(move || format!("offline-name-{index}"))
            .child(
                row.child(head(None))
                    .child(
                        div()
                            .flex_1()
                            .min_w(rems(9.))
                            .font_weight(FontWeight::BOLD)
                            .child(name),
                    )
                    .child(op_button(
                        remove,
                        Op::RemoveName(player.uuid),
                        ops::start,
                        cx,
                    )),
            )
    });
    let rows: Vec<_> = rows.collect();
    v_flex()
        .w_full()
        .pt_2()
        .gap_2p5()
        .child(title)
        .children(rows)
}

impl MinecraftSection {
    fn needs(&self, shown: &Shown) -> Needs {
        let connection = &shown.account.connection;
        let problem = self.problems.get(&connection.id);
        let remedy = problem.map(|problem| problem.remedy);
        if connection.needs_reconnect || remedy == Some(Remedy::Reconnect) {
            Needs::Reconnect
        } else if shown.account.password_needed {
            Needs::Password
        } else if connection.name.is_none() || remedy == Some(Remedy::TryAgain) {
            Needs::Check
        } else {
            Needs::Nothing
        }
    }

    /// Why it couldn't be connected again, the problem, or what the server says
    /// is wrong with the connection.
    fn warning(&self, connection: &Connection) -> Option<SharedString> {
        let problem = self.problems.get(&connection.id);
        let ended = connection.needs_reconnect;
        self.refused(Some(connection.id))
            .or_else(|| problem.map(|problem| problem.text.clone()))
            .or_else(|| ended.then(|| t("errorMinecraftReconnectNeeded")))
    }

    pub(super) fn render_turned_off(
        &self,
        index: usize,
        shown: &Shown,
        cx: &mut Context<Self>,
    ) -> Div {
        let connection = &shown.account.connection;
        let whose = Whose::of(connection, cx);
        let disconnect = button(
            "disconnect",
            index,
            Tone::DestructiveControl,
            "minecraftDisconnect",
            cx,
        );
        let ask = move |_: &mut Self, _, window: &mut Window, cx: &mut Context<Self>| {
            dialogs::disconnect(&whose, window, cx)
        };
        card().child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap_3()
                .child(head(shown.head.as_ref()))
                .child(who(connection, protection(connection), cx))
                .child(op_button(
                    disconnect,
                    Op::Disconnect(connection.id),
                    ask,
                    cx,
                )),
        )
    }

    pub(super) fn render_row(
        &self,
        index: usize,
        shown: &Shown,
        asks_every_time: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let connection = &shown.account.connection;
        let id = connection.id;
        let needs = self.needs(shown);
        let line = match needs {
            Needs::Check if connection.name.is_none() => t("minecraftConnectedUnnamed"),
            _ => protection(connection),
        };
        let default = {
            let is_default = connection.is_default;
            let selector = format!("minecraft-default-{index}");
            let label = Whose::of(connection, cx).text("minecraftMakeDefault");
            widgets::radio(SharedString::from(selector.clone()), is_default, label)
                .debug_selector(move || selector)
                .when(!is_default, |this| {
                    this.on_click(cx.listener(move |_, _, _, cx| {
                        InFlight::start(Op::MakeDefault(id), cx);
                    }))
                })
        };
        let skins = (needs == Needs::Nothing).then(|| {
            let name = connection.name.clone().unwrap_or_default();
            button("skins", index, Tone::Neutral, "minecraftSkins", cx).on_click(cx.listener(
                move |_, _, _, cx| {
                    let name = name.clone();
                    cx.emit(Asks::Skins { id, name });
                },
            ))
        });
        let warning = self.warning(connection);
        let mut remedy = self.remedy_button(index, shown, asks_every_time, cx);
        // Beside what it mends, if that is said.
        let mends = warning.is_some().then(|| remedy.take()).flatten();
        let warning = warning.map(|warning| {
            widgets::note_with(widgets::note(warning), mends)
                .debug_selector(move || format!("minecraft-problem-{index}"))
        });
        card()
            .debug_selector(move || format!("minecraft-account-{index}"))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_3()
                    .child(default)
                    .child(head(shown.head.as_ref()))
                    .child(who(connection, line, cx))
                    .child(
                        h_flex()
                            .gap_2()
                            .children(remedy)
                            .children(skins)
                            .child(self.menu(index, shown, asks_every_time, cx)),
                    ),
            )
            .when(needs == Needs::Password, |this| {
                this.child(
                    div()
                        .px_1()
                        .text_sm()
                        .text_color(theme::palette().text_muted)
                        .child(t("minecraftLocked")),
                )
            })
            .children(widgets::strip_below(
                warning,
                Inside::all(0.75),
                theme::radius_card(),
            ))
    }

    /// The button for what the account needs.
    fn remedy_button(
        &self,
        index: usize,
        shown: &Shown,
        asks_every_time: bool,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let connection = &shown.account.connection;
        let id = connection.id;
        let takes_password = connection.protection == Protection::Password && asks_every_time;
        let whose = Whose::of(connection, cx);
        let ask = move |_: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            dialogs::unlock(&whose, |_, _| {}, window, cx)
        };
        let unlocks = move |op: &Op| matches!(op, Op::Unlock(other, _) if *other == id);
        Some(match self.needs(shown) {
            Needs::Nothing => return None,
            Needs::Reconnect => {
                let reason = Reason::again(connection, cx);
                button(
                    "connect-again",
                    index,
                    Tone::Primary,
                    "minecraftConnectAgain",
                    cx,
                )
                .map(widgets::disabled_when(self.connecting.is_some()))
                .on_click(cx.listener(move |_, _, window, cx| {
                    dialogs::connect(reason.clone(), asks_every_time, window, cx)
                }))
            }
            Needs::Password => {
                let unlock = button("unlock", index, Tone::Primary, "minecraftUnlock", cx);
                opener(unlock, unlocks, ask, cx)
            }
            Needs::Check => {
                let check = button("check", index, Tone::Primary, "tryAgain", cx);
                // Only the password can renew the sign-in here.
                if takes_password {
                    opener(check, unlocks, ask, cx)
                } else {
                    op_button(check, Op::Check(id), ops::start, cx)
                }
            }
        })
    }

    /// The ⋯ menu.
    fn menu(
        &self,
        index: usize,
        shown: &Shown,
        asks_every_time: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let connection = shown.account.connection.clone();
        let id = connection.id;
        let needs = self.needs(shown);
        let has_password = connection.protection == Protection::Password;
        let connecting = self.connecting.is_some();
        // The button for what it needs shows its own.
        let busy = InFlight::<Op>::is_any(cx, |op| {
            op.account() == Some(id) && !matches!(op, Op::Unlock(..) | Op::MakeDefault(_))
        }) && needs != Needs::Check;
        let whose = Whose::of(&connection, cx);
        let selector = format!("minecraft-menu-{index}");
        let button = menu_button(
            SharedString::from(selector.clone()),
            Tone::Neutral,
            Some(title(&connection, cx).as_ref()),
            busy,
            cx,
        )
        .debug_selector(move || selector);
        let again = Reason::again(&connection, cx);
        let section = cx.weak_entity();
        button.with_menu(move |menu, _, _| {
            let connect = |name, label, icon, reason: Reason| {
                let section = section.clone();
                let press = move |window: &mut Window, cx: &mut App| {
                    let reason = reason.clone();
                    let _ = section.update(cx, |_, cx| {
                        dialogs::connect(reason, asks_every_time, window, cx)
                    });
                };
                entry(name, label, icon, press).disabled(connecting)
            };
            let (checked, changed, removed, gone) =
                (whose.clone(), whose.clone(), whose.clone(), whose.clone());
            let usable = needs == Needs::Nothing || needs == Needs::Check;
            menu.when(usable, |menu| {
                menu.item(entry(
                    "minecraft-menu-check",
                    "minecraftCheck",
                    MdIcon::Check,
                    move |window, cx| {
                        if has_password && asks_every_time {
                            dialogs::unlock(&checked, |_, _| {}, window, cx);
                        } else {
                            InFlight::start(Op::Check(id), cx);
                        }
                    },
                ))
            })
            .when(needs != Needs::Reconnect && has_password, |menu| {
                menu.item(entry(
                    "minecraft-menu-change-password",
                    "minecraftChangePassword",
                    MdIcon::Edit,
                    move |window, cx| dialogs::change_password(&changed, window, cx),
                ))
                .item(entry(
                    "minecraft-menu-remove-password",
                    "minecraftRemovePassword",
                    MdIcon::Remove,
                    move |window, cx| dialogs::remove_password(&removed, window, cx),
                ))
            })
            .when(needs != Needs::Reconnect && !has_password, |menu| {
                menu.item(connect(
                    "minecraft-menu-add-password",
                    "minecraftAddPassword",
                    MdIcon::Add,
                    Reason::AddPassword(whose.clone()),
                ))
            })
            .item(connect(
                "minecraft-menu-connect-again",
                "minecraftConnectAgain",
                MdIcon::Refresh,
                again.clone(),
            ))
            .separator()
            .item(danger_entry(
                "minecraft-menu-disconnect",
                "minecraftDisconnect",
                move |window, cx| dialogs::disconnect(&gone, window, cx),
            ))
        })
    }
}

fn protection(connection: &Connection) -> SharedString {
    t(match connection.protection {
        Protection::Password => "minecraftHasPassword",
        Protection::Server => "minecraftNoPassword",
    })
}
