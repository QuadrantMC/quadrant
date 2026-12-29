//! What every Play button does and shows.

use gpui::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Window, div,
};
use gpui_component::{Icon, WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    account::minecraft::MinecraftError,
    error::is_signed_out,
    events::{PlayingAs, RunningGame},
    models::{InstallProgress, Step},
};
use quadrant_host::launcher::{InstanceInfo, InstanceState};

use super::{Instances, Op, Outcome, Target, mismatch};
use crate::{
    app,
    assets::MdIcon,
    dialog::Ask,
    i18n::{t, t_with},
    ops::InFlight,
    pages::{minecraft, muted},
    route::Route,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Button},
};

/// Starts the game. Without a player to start it for, asks the user for the
/// password, or whether to connect an account or play the demo.
pub fn play(target: Target, demo: bool, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let op = Op::Play {
        target: target.clone(),
        demo,
    };
    let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
        if let Ok(Outcome::NoPlayer(error)) = result {
            let _ = handle.update(cx, |_, window, cx| no_player(error, target, window, cx));
        }
    };
    InFlight::start_then(op, then, cx);
}

/// Says why there is nobody to play as, and what can be done about it.
pub fn no_player(error: &MinecraftError, target: Target, window: &mut Window, cx: &mut App) {
    let said = minecraft::known_words(error);
    let text = match error {
        MinecraftError::PasswordRequired => {
            let again = move |window: &mut Window, cx: &mut App| play(target, false, window, cx);
            return minecraft::unlock(again, window, cx);
        }
        MinecraftError::Failed(error) if is_signed_out(error) => t("playSignInText"),
        // Nothing the user could do on the account page.
        MinecraftError::Unavailable
        | MinecraftError::Changed
        | MinecraftError::WrongPassword
        | MinecraftError::Failed(_) => {
            return snackbar::show(cx, SnackbarKind::Error, said);
        }
        MinecraftError::NotConnected => t("playConnectText"),
        _ => said,
    };
    let body = move |_: &mut Window, cx: &mut App| {
        let target = target.clone();
        let demo = widgets::pill_button("play-demo", Tone::Control, t("playDemo"), None, cx)
            .debug_selector(|| "play-demo".into())
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                play(target.clone(), true, window, cx);
            });
        v_flex()
            .gap_4()
            .child(text.clone())
            .child(t("playDemoHint"))
            .child(h_flex().child(demo))
    };
    Ask::new(t("playConnectTitle"), t("playOpenAccount")).open(
        body,
        |window, cx| app::go_to(Route::Account, window, cx),
        window,
        cx,
    );
}

/// The instance that `target` starts, if there is one already.
fn find(target: &Target, cx: &mut App) -> Option<InstanceInfo> {
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let info = match target {
        Target::Instance(id) => instances.get(id),
        Target::Modpack(pack) => instances.of_modpack(pack),
    };
    info.cloned()
}

/// The button that starts the game of `target`, and is how to end that or its
/// install while there is one. Its parts are called after `name`.
pub fn button(name: &str, target: Target, cx: &mut App) -> Button {
    let info = find(&target, cx);
    let id = info.as_ref().map(|info| info.instance.id().to_string());
    let state = info.as_ref().map(|info| info.state.clone());
    let state = state.unwrap_or_default();
    // Who plays the modpack expects its game. The instance's page says itself
    // that it has another.
    let mismatched = info.filter(|_| matches!(target, Target::Modpack(_)));
    let mismatched = mismatched.and_then(|info| Some((info.made_for.clone()?, info)));
    // Two things may start the same instance: it, and its modpack.
    let target = id.clone().map_or(target, Target::Instance);
    let (kind, tone, label, icon) = match &state {
        InstanceState::Idle => ("play", Tone::Positive, "play", MdIcon::PlayArrow),
        InstanceState::Installing { .. } => {
            ("cancel", Tone::Control, "cancelInstall", MdIcon::Close)
        }
        InstanceState::Running { .. } => ("stop", Tone::Danger, "stopGame", MdIcon::Stop),
    };
    let op = match (&state, id) {
        (InstanceState::Installing { .. } | InstanceState::Running { .. }, Some(id)) => {
            Op::Stop(id)
        }
        _ => Op::Play {
            target: target.clone(),
            demo: false,
        },
    };
    let busy = InFlight::<Op>::global(cx).read(cx).waits(&op);
    let selector = format!("{kind}-{name}");
    widgets::filled(SharedString::from(selector.clone()), tone, cx)
        .debug_selector(move || selector)
        .h_10()
        .px_4()
        .font_weight(FontWeight::EXTRA_BOLD)
        .loading(busy)
        .child(
            h_flex()
                .gap_1p5()
                .children((!busy).then(|| Icon::new(icon).size_5()))
                .child(div().child(t(label))),
        )
        .on_click(move |_, window, cx| match (&op, &mismatched) {
            (Op::Play { .. }, Some((game, info))) => mismatch::ask_and_play(info, game, window, cx),
            (Op::Play { target, demo }, None) => play(target.clone(), *demo, window, cx),
            (op, _) => {
                InFlight::start(op.clone(), cx);
            }
        })
}

/// What the instance does now, if anything: under its facts and over the
/// button.
pub fn activity(info: &InstanceInfo) -> Option<AnyElement> {
    match &info.state {
        InstanceState::Idle => None,
        InstanceState::Installing { progress } => {
            let percent = progress.map_or(0, |progress| progress.transfer.progress().percent());
            let id = SharedString::from(format!("install:{}", info.instance.id()));
            let bar = v_flex()
                .w_full()
                .gap_1p5()
                .child(muted(progress_line(*progress)))
                .child(widgets::progress_bar(id, i32::from(percent)));
            Some(bar.into_any_element())
        }
        InstanceState::Running { game } => {
            let line = h_flex()
                .gap_2()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .child(
                    div()
                        .flex_none()
                        .size_2()
                        .rounded_full()
                        .bg(theme::palette().positive),
                )
                .child(div().min_w_0().child(running_line(game)));
            Some(line.into_any_element())
        }
    }
}

/// What the instance of the modpack `pack` does now, if anything.
pub fn modpack_activity(pack: &str, cx: &mut App) -> Option<AnyElement> {
    let instances = Instances::global(cx);
    activity(instances.read(cx).of_modpack(pack)?)
}

/// What an install does now.
fn progress_line(progress: Option<InstallProgress>) -> SharedString {
    let Some(InstallProgress { step, .. }) = progress else {
        return t("installPreparing");
    };
    t(match step {
        Step::Version => "installVersion",
        Step::Loader => "installLoader",
        Step::Game => "installGame",
        Step::Assets => "installAssets",
        Step::Java => "installJava",
        Step::Graphics => "installGraphics",
    })
}

/// Who plays, and how.
fn running_line(game: &RunningGame) -> SharedString {
    match &game.player {
        PlayingAs::Player { name } => t_with("playingAs", &[("name", name)]),
        PlayingAs::Offline { name } => t_with("playingOfflineAs", &[("name", name)]),
        PlayingAs::Demo => t("playingDemo"),
    }
}
