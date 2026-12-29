//! An instance whose modpack is made for another Minecraft version or loader.

use std::rc::Rc;

use gpui::{
    App, InteractiveElement as _, IntoElement, ParentElement as _, SharedString, Styled as _,
    Window, div,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    launcher::{instance::Instance, manifest::is_older},
    models::ModLoader,
};
use quadrant_host::launcher::InstanceInfo;

use super::{Op, Target, play::play};
use crate::{
    dialog::Ask,
    i18n::{t, t_with},
    ops::InFlight,
    theme::Tone,
    widgets,
};

fn game(loader: Option<ModLoader>, minecraft: &str) -> SharedString {
    let loader = loader.map_or_else(|| t("vanilla"), |loader| loader.to_string().into());
    format!("{loader} · {minecraft}").into()
}

/// "Fabric · 1.21.1"
pub fn facts(instance: &Instance) -> SharedString {
    let loader = instance.loader.as_ref().map(|loader| loader.kind);
    game(loader, &instance.minecraft_version)
}

/// What the modpack of `info` needs, if that is something else.
pub fn note(info: &InstanceInfo) -> Option<SharedString> {
    let needs = info.made_for.as_ref()?;
    let needs = game(needs.loader, &needs.minecraft_version);
    Some(text(info.modpack.as_deref()?, &needs, &info.instance))
}

/// What the modpack `pack` needs, and what `instance` is.
pub fn text(pack: &str, game: &str, instance: &Instance) -> SharedString {
    let own = facts(instance);
    t_with(
        "modpackOtherGame",
        &[("name", pack), ("game", game), ("own", &own)],
    )
}

/// What an older Minecraft may do to the worlds.
pub fn older_warning() -> impl IntoElement {
    div()
        .debug_selector(|| "older-version".into())
        .child(widgets::warning_note(t("olderVersionWarning")))
}

/// Asks whether `instance` is to become what its modpack needs, `minecraft` and
/// more, as `text` says. `then` hears whether it is, and nothing is done if the
/// user leaves.
pub fn ask(
    text: SharedString,
    minecraft: &str,
    instance: &Instance,
    then: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let older = is_older(minecraft, &instance.minecraft_version);
    let then = Rc::new(then);
    let keep = then.clone();
    let body = move |_: &mut Window, cx: &mut App| {
        let keep = keep.clone();
        let label = t("modpackKeepGame");
        let button = widgets::pill_button("keep-game", Tone::Control, label, None, cx)
            .debug_selector(|| "keep-game".into())
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                keep(false, window, cx);
            });
        v_flex()
            .gap_4()
            .child(text.clone())
            .children(older.then(older_warning))
            .child(h_flex().child(button))
    };
    Ask::new(t("modpackOtherGameTitle"), t("modpackTakeGame")).open(
        body,
        move |window, cx| then(true, window, cx),
        window,
        cx,
    );
}

/// Makes the instance what its modpack needs.
pub fn take_game(info: &InstanceInfo) -> Op {
    Op::ApplyModpack {
        id: info.instance.id().to_string(),
        pack: info.modpack.clone().unwrap_or_default(),
        take_game: true,
    }
}

/// [`ask`] about the modpack of `info`, if it needs something else.
pub fn ask_about(
    info: &InstanceInfo,
    then: impl Fn(bool, &mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    if let (Some(text), Some(game)) = (note(info), &info.made_for) {
        ask(
            text,
            &game.minecraft_version,
            &info.instance,
            then,
            window,
            cx,
        );
    }
}

/// Plays the modpack of `info` once the user said with which of the two games.
pub(super) fn ask_and_play(info: &InstanceInfo, window: &mut Window, cx: &mut App) {
    let id = info.instance.id().to_string();
    let take_game = take_game(info);
    let then = move |take: bool, window: &mut Window, cx: &mut App| {
        let target = Target::Instance(id.clone());
        if !take {
            return play(target, false, window, cx);
        }
        let handle = window.window_handle();
        InFlight::start_then(
            take_game.clone(),
            move |result, cx| {
                if result.is_ok() {
                    let _ = handle.update(cx, |_, window, cx| play(target, false, window, cx));
                }
            },
            cx,
        );
    };
    ask_about(info, then, window, cx);
}
