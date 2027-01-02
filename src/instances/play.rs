//! What every Play button does and shows.

mod wrong_java;

use futures::{StreamExt as _, channel::mpsc};
use gpui::{
    AnyElement, App, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Window, div,
};
use gpui_component::{Icon, WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    account::minecraft::MinecraftError,
    error::is_signed_out,
    events::{NotBackedUp, PlayingAs, RunningGame},
    launcher::instance::Instance,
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
    backend::Backend,
    dialog::Ask,
    i18n::{t, t_with},
    loadable::Loadable,
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{
        minecraft::{self, Whose},
        muted,
    },
    prefs::Prefs,
    route::Route,
    sign_in,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Button},
};

/// The game that there was something to ask about before it starts.
#[derive(Clone)]
pub struct Game {
    /// Its instance.
    pub id: String,
    /// Starts it with the answer.
    pub play: fn(String, PlayOptions, &mut Window, &mut App),
    /// Whether the demo will do, too.
    pub has_demo: bool,
}

impl Game {
    pub fn of_instance(id: String) -> Self {
        Self {
            id,
            play: play_with,
            has_demo: true,
        }
    }

    fn again(&self, how: PlayOptions, window: &mut Window, cx: &mut App) {
        (self.play)(self.id.clone(), how, window, cx);
    }
}

/// [`start`] for a game or its demo, as it is.
pub fn play(id: String, demo: bool, window: &mut Window, cx: &mut App) {
    let how = PlayOptions {
        demo,
        ..Default::default()
    };
    play_with(id, how, window, cx);
}

/// Starts the game of the instance `id`, once the modpack that it has is sure to
/// stay with its own worlds. Without a player to start it for, asks the user for
/// the password, or whether to connect an account or play the demo. With a Java
/// that can't run it, asks whether to take the right one.
pub fn play_with(id: String, how: PlayOptions, window: &mut Window, cx: &mut App) {
    if sign_in::asks_first(window, cx) {
        return;
    }
    let handle = window.window_handle();
    let op = Op::Play {
        id: id.clone(),
        how: how.clone(),
    };
    let game = Game::of_instance(id.clone());
    let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
        let _ = handle.update(cx, |_, window, cx| match result {
            Ok(Outcome::Done) if how.record => {
                snackbar::show(cx, SnackbarKind::Neutral, t("recordingRuns"))
            }
            Ok(outcome) => ask_about(outcome, game, how, window, cx),
            Err(_) => {}
        });
    };
    let start = move |cx: &mut App| {
        InFlight::start_then(op, then, cx);
    };
    Instances::settle(&id, start, cx);
}

/// Asks what only the user can say when that kept `game` from starting.
pub fn ask_about(
    outcome: &Outcome,
    game: Game,
    how: PlayOptions,
    window: &mut Window,
    cx: &mut App,
) {
    match outcome {
        Outcome::NoPlayer(nobody) => no_player(nobody, game, how, window, cx),
        Outcome::WrongJava(wrong) => wrong_java::ask(wrong.clone(), game, how, window, cx),
        _ => {}
    }
}

/// Says why there is nobody to play as, and what can be done about it.
pub fn no_player(
    nobody: &NoPlayer,
    game: Game,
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
            let again = move |window: &mut Window, cx: &mut App| game.again(how, window, cx);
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
    // One that was chosen for this start alone says nothing of the others.
    let is_own = how.player.account.is_none();
    let is_gone = is_own
        && matches!(
            error,
            MinecraftError::AccountGone | MinecraftError::NameGone
        );
    let body = move |_: &mut Window, cx: &mut App| {
        let default = is_gone.then(|| {
            let (label, game, how) = (t("playDefaultAccount"), game.clone(), how.clone());
            let default = widgets::dialog_button("play-default", Tone::Control, label, cx)
                .tab_index(1)
                .debug_selector(|| "play-default".into())
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    play_as_default(game.clone(), how.clone(), window, cx);
                });
            h_flex().child(default)
        });
        let demo = game.has_demo.then(|| {
            let (game, label) = (game.clone(), t("playDemo"));
            let how = PlayOptions {
                demo: true,
                ..how.clone()
            };
            // Enter takes the button at the bottom.
            let demo = widgets::dialog_button("play-demo", Tone::Control, label, cx)
                .tab_index(1)
                .debug_selector(|| "play-demo".into())
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    game.again(how.clone(), window, cx);
                });
            v_flex()
                .gap_4()
                .child(t("playDemoHint"))
                .child(h_flex().child(demo))
        });
        v_flex()
            .gap_4()
            .child(text.clone())
            .children(default)
            .children(demo)
    };
    Ask::new(t("playConnectTitle"), t("playOpenAccount"))
        .of_launcher()
        .open(
            body,
            |window, cx| {
                // The one that the game was started from can be under this one.
                window.close_all_dialogs(cx);
                app::go_to(Route::QuadrantId, window, cx)
            },
            window,
            cx,
        );
}

/// Has the default account play the instance from now on, and starts it.
fn play_as_default(game: Game, how: PlayOptions, window: &mut Window, cx: &mut App) {
    let how = PlayOptions {
        player: PlayAs {
            account: None,
            ..how.player
        },
        ..how
    };
    let handle = window.window_handle();
    let change = Op::Edit {
        id: game.id.clone(),
        change: Change::Player(None),
    };
    let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
        if result.is_ok() {
            let _ = handle.update(cx, |_, window, cx| game.again(how, window, cx));
        }
    };
    InFlight::start_then(change, then, cx);
}

/// Plays the modpack `pack` with the instance `to`, or with a new one.
pub fn play_modpack(
    pack: String,
    to: Option<String>,
    how: PlayOptions,
    window: &mut Window,
    cx: &mut App,
) {
    let play = move |id, window: &mut Window, cx: &mut App| play_with(id, how.clone(), window, cx);
    with_modpack(pack, to, play, window, cx);
}

/// Plays the modpack `pack` with what it is played with now, or with the
/// instance `id`, which it was played with once. The app can have just started,
/// so this first waits until both are known. A modpack that is gone isn't
/// played, as the instance may have another one's mods by now.
pub fn play_kept(pack: String, id: String, window: &mut Window, cx: &mut App) {
    let (packs, instances) = (LocalPacks::global(cx), Instances::global(cx));
    let (told, mut news) = mpsc::unbounded();
    let of_packs = told.clone();
    let watching = [
        cx.observe(&packs, move |_, _| drop(of_packs.unbounded_send(()))),
        cx.observe(&instances, move |_, _| drop(told.unbounded_send(()))),
    ];
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        loop {
            match cx.update(|cx| plays_now(&pack, &id, cx)) {
                Some(Ok(to)) => {
                    let _ = handle.update(cx, |_, window, cx| {
                        play_modpack(pack, to, PlayOptions::default(), window, cx);
                    });
                    break;
                }
                Some(Err(why)) => {
                    cx.update(|cx| snackbar::show(cx, SnackbarKind::Error, why));
                    break;
                }
                None if news.next().await.is_none() => break,
                None => {}
            }
        }
        drop(watching);
    })
    .detach();
}

/// The instance for [`play_kept`], none for a new one, or why it can't be
/// played. `None` while that isn't known.
fn plays_now(pack: &str, id: &str, cx: &mut App) -> Option<Result<Option<String>, SharedString>> {
    let packs = LocalPacks::global(cx);
    let packs = packs.read(cx);
    match packs.packs() {
        Loadable::Idle | Loadable::Loading => return None,
        Loadable::Failed(error) => return Some(Err(error.clone())),
        Loadable::Ready(_) if packs.named(pack).is_none() => {
            return Some(Err(t("errorModpackMissing")));
        }
        Loadable::Ready(_) => {}
    }
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    if instances.is_reading() {
        return None;
    }
    let plays = instances.played_with(pack).or_else(|| instances.get(id));
    match (plays, instances.doubt()) {
        (Some(plays), _) => Some(Ok(Some(plays.instance.id().to_string()))),
        (None, Some(doubt)) => Some(Err(doubt)),
        (None, None) => Some(Ok(None)),
    }
}

/// Has the instance `to`, or a new one, ready to play the modpack `pack`, which
/// is bound to it from now on, and does `then` with it. When the modpack is made
/// for another game, asks first whether to change the instance's to it.
pub fn with_modpack(
    pack: String,
    to: Option<String>,
    then: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    if sign_in::asks_first(window, cx) {
        return;
    }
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
        bind: (!is_bound).then_some(true),
    };
    let Some(info) = info else {
        return place_and(place, then, window, cx);
    };
    let packs = LocalPacks::global(cx);
    let needs = packs
        .read(cx)
        .named(&pack)
        .and_then(|pack| PackGame::stated(&pack.version, pack.mod_loader).ok());
    match needs.filter(|needs| !needs.runs_in(&info.instance)) {
        Some(needs) => ask_and_place(place, &info.instance, &needs, then, window, cx),
        None => place_and(place, then, window, cx),
    }
}

/// [`place_and`] with `instance`, once the user said whether that gets what the
/// modpack `needs`.
fn ask_and_place(
    place: Op,
    instance: &Instance,
    needs: &PackGame,
    then: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let Op::PlaceModpack { pack, bind, .. } = place else {
        return;
    };
    let game = mismatch::game(needs.loader, &needs.minecraft_version);
    let text = mismatch::text(&pack, &game, instance);
    let id = instance.id().to_string();
    let chosen = move |take_game, window: &mut Window, cx: &mut App| {
        let place = Op::PlaceModpack {
            pack: pack.clone(),
            to: Some(id.clone()),
            take_game,
            bind,
        };
        place_and(place, then.clone(), window, cx);
    };
    mismatch::ask(text, &needs.minecraft_version, instance, chosen, window, cx);
}

fn place_and(
    place: Op,
    then: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let handle = window.window_handle();
    let placed = place.clone();
    let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
        let _ = handle.update(cx, |_, window, cx| match result {
            Ok(Outcome::Made(id)) => then(id.clone(), window, cx),
            Ok(Outcome::OtherGame { instance, needs }) => {
                ask_and_place(placed, instance, needs, then, window, cx)
            }
            _ => {}
        });
    };
    InFlight::start_then(place, then, cx);
}

/// What the button that starts a game and ends it does now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Face {
    Play,
    Cancel,
    Stop,
}

/// Such a button. Its parts are called after `name`.
pub fn face(name: &str, face: Face, busy: bool, cx: &App) -> Button {
    let (kind, tone, label, icon) = match face {
        Face::Play => ("play", Tone::Positive, "play", MdIcon::PlayArrow),
        Face::Cancel => ("cancel", Tone::Control, "cancelInstall", MdIcon::Close),
        Face::Stop => ("stop", Tone::Danger, "stopGame", MdIcon::Stop),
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

/// What the instance does now.
pub fn activity_line(info: &InstanceInfo, cx: &App) -> Option<AnyElement> {
    state_line(info.instance.id(), &info.state, cx)
}

/// [`activity_line`] of the instance `id` in this `state`.
pub fn state_line(id: &str, state: &InstanceState, cx: &App) -> Option<AnyElement> {
    match state {
        InstanceState::Idle => None,
        InstanceState::Installing { progress } => {
            let percent = progress.map_or(0, |progress| progress.transfer.progress().percent());
            let skip = progress
                .is_some_and(|progress| progress.step == Step::Backup)
                .then(|| skip_button(id, cx));
            let line = h_flex()
                .gap_2()
                .child(muted(progress_line(*progress)).flex_1().min_w_0())
                .children(skip);
            let id = SharedString::from(format!("install:{id}"));
            let bar = v_flex()
                .w_full()
                .gap_1p5()
                .child(line)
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
                .child(div().min_w_0().child(running_line(game, cx)));
            Some(line.into_any_element())
        }
    }
}

/// Has the game start without the backups that it waits for.
fn skip_button(id: &str, cx: &App) -> widgets::Button {
    let selector = format!("skip-backup-{id}");
    let id = id.to_string();
    widgets::filled(SharedString::from(selector.clone()), Tone::Control, cx)
        .debug_selector(move || selector)
        .h_7()
        .px_3()
        .child(div().text_sm().child(t("skipBackup")))
        .tooltip(t("skipBackupHint"))
        .on_click(move |_, _, cx| Backend::global(cx).skip_backups(&id))
}

/// Says which worlds the game starts without having backed up.
pub fn tell_not_backed_up(failed: &NotBackedUp, cx: &mut App) {
    let text = if failed.worlds.is_empty() {
        t("notBackedUpUnknown")
    } else {
        let key = match failed.no_room {
            true => "notBackedUpNoRoom",
            false => "notBackedUp",
        };
        t_with(key, &[("names", &failed.worlds.join(", "))])
    };
    snackbar::present(cx, snackbar::warning(text));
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
        Step::Backup => "installBackup",
    })
}

/// Who plays, and how.
fn running_line(game: &RunningGame, cx: &App) -> SharedString {
    let line = |key, name| t_with(key, &[("name", &Prefs::hide(name, cx))]);
    match &game.player {
        PlayingAs::Player { name } => line("playingAs", name),
        PlayingAs::Offline { name } => line("playingOfflineAs", name),
        PlayingAs::Demo => t("playingDemo"),
    }
}
