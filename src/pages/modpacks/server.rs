//! The server of a modpack on its page: who has the modpack joins it with one
//! press. Sharing a modpack that has one says so first, since its address can be
//! that of somebody's home.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::models::{LocalModpack, PackServer, QuickPlay};
use quadrant_host::launcher::PlayOptions;

use super::{
    main_button::{Subject, does},
    op::Op,
    prism::PrismMenus,
};
use crate::{
    assets::MdIcon,
    dialog::{Ask, Ready},
    i18n::{t, t_with},
    instances::{entries::Main, play},
    launcher,
    ops::InFlight,
    pages::{entry_tabs::ServerFields, export::switch, pack_server},
    theme::Tone,
    widgets,
};

/// How much of a server's name fits on a button.
const ON_A_BUTTON: usize = 32;

/// The server of the modpack with the button that starts the game and joins it.
/// That is there where the modpack is played in Quadrant.
pub fn line(
    modpack: &Arc<LocalModpack>,
    prism: &Entity<PrismMenus>,
    cx: &mut App,
) -> Option<AnyElement> {
    let server = pack_server::of(modpack, cx)?.clone();
    let subject = Subject::Pack(modpack.clone());
    let (main, off) = prism.update(cx, |menus, cx| does(&subject, None, menus, cx));
    let play = match main {
        Main::Play { to } if !launcher::needs_sign_in(cx) => {
            Some(play_button(&modpack.name, &server, to, off.is_some(), cx))
        }
        _ => None,
    };
    let line = h_flex()
        .debug_selector(|| "pack-server".into())
        .w_full()
        .flex_wrap()
        .gap_x_4()
        .gap_y_2()
        .child(pack_server::about(&server).flex_1().flex_basis(rems(14.)))
        .children(play);
    Some(line.into_any_element())
}

fn play_button(
    modpack: &str,
    server: &PackServer,
    to: Option<String>,
    off: bool,
    cx: &App,
) -> impl IntoElement + use<> {
    let label = t_with("playOnServer", &[("name", &shortened(server.name()))]);
    let how = PlayOptions {
        straight_into: Some(QuickPlay::Server {
            address: server.address().to_string(),
        }),
        ..PlayOptions::default()
    };
    let modpack = modpack.to_string();
    widgets::pill_button(
        "play-on-server",
        Tone::Positive,
        label,
        Some(MdIcon::PlayArrow),
        cx,
    )
    .debug_selector(|| "play-on-server".into())
    .map(widgets::disabled_when(off))
    .when(!off, |button| {
        button.on_click(move |event, window, cx| {
            if event.click_count() < 2 {
                play::play_modpack(modpack.clone(), to.clone(), how.clone(), window, cx);
            }
        })
    })
}

fn shortened(name: &str) -> String {
    if name.chars().count() <= ON_A_BUTTON {
        return name.to_string();
    }
    let start: String = name.chars().take(ON_A_BUTTON - 1).collect();
    format!("{}…", start.trim_end())
}

/// Asks which server the modpack is for.
pub fn choose(modpack: &LocalModpack, window: &mut Window, cx: &mut App) {
    let name = modpack.name.clone();
    let now = modpack.server.clone();
    let (called, address) = now
        .as_ref()
        .map(|server| (server.name().to_string(), server.address().to_string()))
        .unwrap_or_default();
    let fields = ServerFields::new(called, address, window, cx);
    let (shown, asked) = (fields.clone(), fields.clone());
    let removes = now.is_some().then(|| name.clone());
    Ask::new(t("packServerTitle"), t("save"))
        .of_launcher()
        .open_form(
            move |_, cx| {
                v_flex()
                    .gap_4()
                    .child(shown.draw(cx))
                    .child(widgets::hint(t("packServerHint")))
                    .children(removes.clone().map(|modpack| remove_button(modpack, cx)))
            },
            move |cx| match asked.server(cx) {
                Some(_) => Ready::Yes,
                None => Ready::No,
            },
            move |dialog, window, cx| {
                if let Some(server) = fields.server(cx) {
                    window.close_dialog_by_id(dialog, cx);
                    set(name.clone(), Some(server), cx);
                }
            },
            window,
            cx,
        );
}

fn remove_button(modpack: String, cx: &App) -> Div {
    let button = widgets::pill_button(
        "remove-pack-server",
        Tone::Control,
        t("packServerRemove"),
        Some(MdIcon::Delete),
        cx,
    )
    .debug_selector(|| "remove-pack-server".into())
    .on_click(move |_, window, cx| {
        window.close_dialog(cx);
        set(modpack.clone(), None, cx);
    });
    h_flex().child(button)
}

fn set(modpack: String, server: Option<PackServer>, cx: &mut App) {
    InFlight::start(Op::SetServer { modpack, server }, cx);
}

/// Asks whether the address of `server` goes along before `modpack` is shared.
pub fn ask_to_share(modpack: String, server: PackServer, window: &mut Window, cx: &mut App) {
    let form = cx.new(|_| ShareForm {
        server,
        with_server: true,
    });
    let chosen = form.clone();
    let title: SharedString = t_with("shareNamed", &[("name", &modpack)]);
    Ask::new(title, t("share")).of_launcher().open_form(
        move |_, _| form.clone(),
        |_| Ready::Yes,
        move |dialog, window, cx| {
            window.close_dialog_by_id(dialog, cx);
            let op = Op::Share {
                name: modpack.clone(),
                with_server: chosen.read(cx).with_server,
            };
            InFlight::start(op, cx);
        },
        window,
        cx,
    );
}

struct ShareForm {
    server: PackServer,
    with_server: bool,
}

impl Render for ShareForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let press = cx.listener(|this: &mut Self, _: &gpui::ClickEvent, _, cx| {
            this.with_server = !this.with_server;
            cx.notify();
        });
        let server = switch(
            "share-server",
            t("includeServer"),
            Some(pack_server::in_words(&self.server)),
            self.with_server,
            press,
        );
        v_flex()
            .gap_3()
            .child(div().mx(rems(-0.5)).child(server))
            .child(widgets::hint(t("includeServerHint")))
    }
}
