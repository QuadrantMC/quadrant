//! What every Play button does and shows.

mod wrong_java;

use gpui::{
    AnyElement, App, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{Icon, WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    account::minecraft::MinecraftError,
    error::is_signed_out,
    events::{PlayingAs, RunningGame},
    models::{InstallProgress, Step},
};
use quadrant_host::{
    launcher::{InstanceInfo, InstanceState, PackGame, PlayOptions},
    minecraft::{NoPlayer, PlayAs},
};

use super::{Change, Instances, Op, Outcome, mismatch};
use crate::{
    app,
    assets::MdIcon,
    dialog::Ask,
    i18n::{t, t_with},
    loadable::Loadable,
    local_packs::LocalPacks,
    motion,
    ops::InFlight,
    pages::{
        ChooseFor, choose_instance,
        minecraft::{self, Whose},
        muted,
    },
    route::Route,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Button},
};

/// [`start`] for a game or its demo, as it is.
pub fn play(id: String, demo: bool, window: &mut Window, cx: &mut App) {
    let how = PlayOptions {
        demo,
        ..Default::default()
    };
    start(id, how, window, cx);
}

/// Starts the game of the instance `id`. Without a player to start it for, asks the user for the
/// password, or whether to connect an account or play the demo. With a Java that can't run it, asks
/// whether to take the right one.
pub fn start(id: String, how: PlayOptions, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let op = Op::Play {
        id: id.clone(),
        how: how.clone(),
    };
    let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
        let _ = handle.update(cx, |_, window, cx| match result {
            Ok(Outcome::NoPlayer(nobody)) => no_player(nobody, id, how, window, cx),
            Ok(Outcome::WrongJava(wrong)) => wrong_java::ask(wrong.clone(), id, how, window, cx),
            _ => {}
        });
    };
    InFlight::start_then(op, then, cx);
}

/// Says why there is nobody to play as, and what can be done about it.
pub fn no_player(
    nobody: &NoPlayer,
    id: String,
    how: PlayOptions,
    window: &mut Window,
    cx: &mut App,
) {
    let error = &nobody.error;
    let said = minecraft::known_words(error);
    let text = match error {
        MinecraftError::PasswordRequired => {
            let Some(whose) = Whose::of_player(nobody, cx) else {
                return snackbar::show(cx, SnackbarKind::Error, said);
            };
            let again = move |window: &mut Window, cx: &mut App| start(id, how, window, cx);
            return minecraft::unlock(&whose, again, window, cx);
        }
        MinecraftError::Failed(error) if is_signed_out(error) => t("playSignInText"),
        // Nothing the user could do on the account page.
        MinecraftError::Unavailable
        | MinecraftError::Changed
        | MinecraftError::WrongPassword
        | MinecraftError::NeverOnline
        | MinecraftError::Failed(_) => {
            return snackbar::show(cx, SnackbarKind::Error, said);
        }
        MinecraftError::NotConnected => t("playConnectText"),
        _ => said,
    };
    let is_gone = matches!(error, MinecraftError::AccountGone);
    let body = move |_: &mut Window, cx: &mut App| {
        let default = is_gone.then(|| {
            let (label, id, how) = (t("playDefaultAccount"), id.clone(), how.clone());
            let default = widgets::pill_button("play-default", Tone::Control, label, None, cx)
                .debug_selector(|| "play-default".into())
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    play_as_default(id.clone(), how.clone(), window, cx);
                });
            h_flex().child(default)
        });
        let id = id.clone();
        let how = PlayOptions {
            demo: true,
            ..how.clone()
        };
        let demo = widgets::pill_button("play-demo", Tone::Control, t("playDemo"), None, cx)
            .debug_selector(|| "play-demo".into())
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                start(id.clone(), how.clone(), window, cx);
            });
        v_flex()
            .gap_4()
            .child(text.clone())
            .children(default)
            .child(t("playDemoHint"))
            .child(h_flex().child(demo))
    };
    Ask::new(t("playConnectTitle"), t("playOpenAccount"))
        .of_launcher()
        .open(
            body,
            |window, cx| app::go_to(Route::Account, window, cx),
            window,
            cx,
        );
}

/// Has the default account play the instance from now on, and starts it.
fn play_as_default(id: String, how: PlayOptions, window: &mut Window, cx: &mut App) {
    let how = PlayOptions {
        player: PlayAs {
            account: None,
            ..how.player
        },
        ..how
    };
    let handle = window.window_handle();
    let change = Op::Edit {
        id: id.clone(),
        change: Change::DefaultAccount,
    };
    let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
        if result.is_ok() {
            let _ = handle.update(cx, |_, window, cx| start(id, how, window, cx));
        }
    };
    InFlight::start_then(change, then, cx);
}

/// Plays the modpack `pack` with the instance `to`, or with a new one. `always`
/// has it bound to that instance from now on, or no longer. When the modpack is
/// made for another game, asks first whether to change the instance's to it.
pub fn play_modpack(
    pack: String,
    to: Option<String>,
    always: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let instances = Instances::global(cx);
    let info = to.as_ref().and_then(|id| instances.read(cx).get(id));
    let info = info.cloned();
    let is_bound = info
        .as_ref()
        .is_some_and(|info| info.instance.is_bound_to(&pack));
    let place = Op::PlaceModpack {
        pack: pack.clone(),
        to,
        take_game: false,
        bind: (always != is_bound).then_some(always),
    };
    let packs = LocalPacks::global(cx);
    let needs = packs
        .read(cx)
        .named(&pack)
        .and_then(|pack| PackGame::stated(&pack.version, pack.mod_loader).ok());
    let other = info.zip(needs);
    let Some((info, needs)) = other.filter(|(info, needs)| !needs.runs_in(&info.instance)) else {
        return place_and_play(place, window, cx);
    };
    let game = mismatch::game(needs.loader, &needs.minecraft_version);
    let text = mismatch::text(&pack, &game, &info.instance);
    let then = move |takes, window: &mut Window, cx: &mut App| {
        let mut place = place.clone();
        if let Op::PlaceModpack { take_game, .. } = &mut place {
            *take_game = takes;
        }
        place_and_play(place, window, cx);
    };
    mismatch::ask(
        text,
        &needs.minecraft_version,
        &info.instance,
        then,
        window,
        cx,
    );
}

fn place_and_play(place: Op, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
        if let Ok(Outcome::Made(id)) = result {
            let id = id.clone();
            let _ = handle.update(cx, |_, window, cx| play(id, false, window, cx));
        }
    };
    InFlight::start_then(place, then, cx);
}

/// The button that starts the game of the instance `id`, and is how to end that
/// or its install while there is one. Its parts are called after `name`.
pub fn button(name: &str, id: String, cx: &mut App) -> Button {
    let instances = Instances::global(cx);
    let state = instances
        .read(cx)
        .get(&id)
        .map(|info| info.state.clone())
        .unwrap_or_default();
    let op = match state {
        InstanceState::Idle => Op::Play {
            id: id.clone(),
            how: PlayOptions::default(),
        },
        _ => Op::Stop(id.clone()),
    };
    let busy = InFlight::<Op>::global(cx).read(cx).waits(&op);
    face(name, &state, busy, cx).on_click(move |_, window, cx| match &op {
        Op::Play { id, how } => start(id.clone(), how.clone(), window, cx),
        op => {
            InFlight::start(op.clone(), cx);
        }
    })
}

/// [`button`] for the modpack `pack`, which is played with the instance it is
/// bound to. For one that has none, a dialog asks for it.
pub fn modpack_button(name: &str, pack: &str, cx: &mut App) -> Button {
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    if let Some(info) = instances.playing(pack) {
        let id = info.instance.id().to_string();
        return button(name, id, cx);
    }
    let reads = matches!(instances.list(), Loadable::Idle | Loadable::Loading);
    let bound = instances
        .bound_to(pack)
        .map(|info| info.instance.id().to_string());
    let starts = InFlight::<Op>::is_any(cx, |op| match op {
        Op::PlaceModpack { pack: placed, .. } => placed == pack,
        Op::Play { id, .. } => bound.as_ref() == Some(id),
        _ => false,
    });
    let pack = pack.to_string();
    face(name, &InstanceState::Idle, reads || starts, cx).on_click(move |_, window, cx| {
        let pack = pack.clone();
        match &bound {
            Some(id) => play_modpack(pack, Some(id.clone()), true, window, cx),
            None => choose_instance(pack, ChooseFor::Play, window, cx),
        }
    })
}

/// What a Play button looks like for an instance in this `state`.
fn face(name: &str, state: &InstanceState, busy: bool, cx: &App) -> Button {
    let (kind, tone, label, icon) = match state {
        InstanceState::Idle => ("play", Tone::Positive, "play", MdIcon::PlayArrow),
        InstanceState::Installing { .. } => {
            ("cancel", Tone::Control, "cancelInstall", MdIcon::Close)
        }
        InstanceState::Running { .. } => ("stop", Tone::Danger, "stopGame", MdIcon::Stop),
    };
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
}

/// What the instance does now, under its facts and over the button. It comes in
/// as that begins, with the room that `spaced` gives it.
pub fn activity(info: &InstanceInfo, spaced: fn(Div) -> Div) -> impl IntoElement + use<> {
    let line = activity_line(info);
    let is_busy = line.is_some();
    let place = div().when(is_busy, spaced).children(line);
    motion::arriving(place, "activity", is_busy, motion::PART)
}

fn activity_line(info: &InstanceInfo) -> Option<AnyElement> {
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

/// What the instance that plays the modpack `pack` does now, if anything.
pub fn modpack_activity(pack: &str, cx: &mut App) -> Option<AnyElement> {
    let instances = Instances::global(cx);
    activity_line(instances.read(cx).playing(pack)?)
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
