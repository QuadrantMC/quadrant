//! A test window over a host on throwaway folders, for tests that press the
//! real pages. Nobody is signed in, no credentials are set, and no request
//! leaves this machine.

use std::{
    path::{Path, PathBuf},
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, IntoElement, Pixels, Point, Render,
    TestAppContext, VisualTestContext, Window,
};
use gpui_component::Root;
use httpmock::{Method::GET, MockServer};
use quadrant_core::models::LocalModpack;
use quadrant_host::{QuadrantHost, QuadrantHostOptions, test_support};

use crate::{
    backend::Backend,
    local_packs::LocalPacks,
    startup::{Services, host_options},
};

/// What every test asks in place of the mod providers, Prism's metadata, the
/// Quadrant API, Xbox Live and Minecraft's services. It lists two Minecraft
/// versions and has nothing else.
static STAND_IN: LazyLock<MockServer> = LazyLock::new(|| {
    test_support::use_memory_keyring();
    let server = MockServer::start();
    server.mock(|when, then| {
        when.method(GET).path("/v2/tag/game_version");
        then.header("content-type", "application/json").body(
            r#"[{"version":"1.21.1","version_type":"release"},
                {"version":"1.20.1","version_type":"release"}]"#,
        );
    });
    for base in [
        "QUADRANT_TEST_MODRINTH_API_BASE",
        "QUADRANT_TEST_CURSEFORGE_API_BASE",
        "QUADRANT_TEST_PRISM_META_BASE",
        "QUADRANT_TEST_MINECRAFT_API_BASE",
        "QUADRANT_TEST_LAUNCHER_BASE",
        "QUADRANT_TEST_MCLOGS_API_BASE",
        "QUADRANT_API_BASE_URL",
    ] {
        unsafe { std::env::set_var(base, server.base_url()) };
    }
    // What a test downloads isn't kept with what the user did.
    let cache = std::env::temp_dir().join("quadrant-app-tests");
    unsafe { std::env::set_var("QUADRANT_TEST_CACHE_DIR", cache) };
    server
});

thread_local! {
    /// The theme [`open`] starts in when it isn't the default one.
    static THEME: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// The stand-in, for a test that has it answer more. Every test shares it, so
/// a mock should match something only its own test sends, such as the token of
/// [`test_support::sign_in`].
pub fn stand_in() -> &'static MockServer {
    &STAND_IN
}

/// Signs in to an account with these features, whatever it had before, until
/// the mock is deleted. The token is the test's own.
#[cfg(feature = "launcher")]
pub fn sign_in(
    token: &str,
    features: &[&str],
    cx: &mut VisualTestContext,
) -> httpmock::Mock<'static> {
    use crate::session::Session;

    let mock = stand_in().mock(|when, then| {
        when.method(GET)
            .path("/account/info/get")
            .header("authorization", format!("Bearer {token}"));
        then.status(200).json_body(serde_json::json!({
            "id": "1", "name": "Alex", "email": "", "login": "alex",
            "quadrant_sync_limit": 1, "quadrant_share_limit": 1, "features": features,
        }));
    });
    cx.update(|_, cx| {
        test_support::sign_in(&Backend::global(cx).host(), token).unwrap();
        Session::global(cx).update(cx, |session, cx| session.refresh(cx));
    });
    mock
}

/// Makes the instance "Survival" and leaves out Prism Launcher's, which this
/// computer may have.
#[cfg(feature = "launcher")]
pub fn make_survival(host: &QuadrantHost) {
    use quadrant_core::launcher::{instance::NewInstance, options::InstanceOptions};

    host.set_config_value("prismLauncher", false.into())
        .unwrap();
    let survival = NewInstance {
        name: "Survival".into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    };
    host.launcher().create_kept(survival).unwrap();
}

/// Leaves what the last game of the instance `id` printed, and the report
/// `crash-1.txt` if it crashed with one. Returns the game's folder.
#[cfg(feature = "launcher")]
pub fn leave_game(host: &QuadrantHost, id: &str, log: &str, report: Option<&str>) -> PathBuf {
    let game = host.launcher().game_folder(id).unwrap();
    let write = |path: PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(game.with_file_name("run").join("output.log"), log);
    if let Some(report) = report {
        write(game.join("crash-reports/crash-1.txt"), report);
    }
    game
}

/// To hold in a test that waits for a browser's answer: the ports an answer
/// may come to are few.
pub fn browser_ports() -> MutexGuard<'static, ()> {
    static PORTS: Mutex<()> = Mutex::new(());
    PORTS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Opens `build`'s view in a window, with `dir/data` and `dir/mc` as the
/// data and Minecraft folders. It shows what a release does before the server
/// says anything.
pub fn open<V: Render>(
    dir: &Path,
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> (Entity<V>, VisualTestContext) {
    open_showing(&[], dir, cx, build)
}

/// [`open`] with these features shown.
pub fn open_showing<V: Render>(
    features: &[&str],
    dir: &Path,
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> (Entity<V>, VisualTestContext) {
    let features = features.iter().map(ToString::to_string).collect();
    open_with(|options| options.features = features, dir, cx, build)
}

/// [`open`] once the server said that everybody has the launcher, so that it
/// waits for somebody to sign in. `who` is the test's own; what it says to them
/// lasts until the mock is deleted.
#[cfg(feature = "launcher")]
pub fn open_to_everybody<V: Render>(
    who: &str,
    dir: &Path,
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> (Entity<V>, VisualTestContext, httpmock::Mock<'static>) {
    let of_all = serve_features_of_all(who, &["launcher"]);
    let who = who.to_string();
    let (view, mut cx) = open_with(|options| options.user_agent = who, dir, cx, build);
    cx.update(|_, cx| crate::session::Session::global(cx));
    wait_for(&mut cx, "the launcher", |cx| {
        cx.update(|_, cx| crate::launcher::needs_sign_in(cx))
    });
    (view, cx, of_all)
}

/// Says to the app of `who` that everybody has these features.
#[cfg(feature = "launcher")]
pub fn serve_features_of_all(who: &str, features: &[&str]) -> httpmock::Mock<'static> {
    stand_in().mock(|when, then| {
        when.method(GET).path("/features").header("user-agent", who);
        then.status(200)
            .json_body(serde_json::json!({ "features": features }));
    })
}

/// The context of another app, if `cx` has one already. That one keeps its
/// host, and what it still reads or shows doesn't get into the next.
fn start_again(cx: &mut TestAppContext) -> Option<TestAppContext> {
    if !cx.update(|cx| cx.has_global::<Backend>()) {
        return None;
    }
    let second = cx.new_app();
    let reduce_motion = cx.update(|cx| cx.reduce_motion());
    second.update(|cx| cx.set_reduce_motion(reduce_motion));
    let ends = second.clone();
    cx.on_quit(move || ends.quit());
    Some(second)
}

/// [`open`] with a host that `choose` changes.
pub fn open_with<V: Render>(
    choose: impl FnOnce(&mut QuadrantHostOptions),
    dir: &Path,
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
) -> (Entity<V>, VisualTestContext) {
    LazyLock::force(&STAND_IN);
    let mut second = start_again(cx);
    let cx = second.as_mut().unwrap_or(cx);
    // The host answers from its own runtime's threads.
    cx.executor().allow_parking();
    std::fs::create_dir_all(dir.join("mc/modpacks")).unwrap();
    let (data, mc) = (dir.join("data"), dir.join("mc"));
    let mut options = host_options(Some(data), Some(mc), None, ["", "", ""]).unwrap();
    choose(&mut options);
    let host = QuadrantHost::new(options).unwrap();
    if let Some(theme) = THEME.get() {
        host.set_config_value("colorTheme", theme.into()).unwrap();
    }
    let services = Services::new(host).unwrap();
    leave_the_last(cx);
    cx.update(|cx| services.install(cx));
    let mut view = None;
    let window = cx.add_window(|window, cx| {
        let built = cx.new(|cx| build(window, cx));
        view = Some(built.clone());
        Root::new(built, window, cx)
    });
    let cx = VisualTestContext::from_window(window.into(), cx);
    (view.unwrap(), cx)
}

/// Ends the app this test opened before, whose stores could give the next one
/// answers of its own folders.
fn leave_the_last(cx: &mut TestAppContext) {
    let windows = cx.windows();
    if windows.is_empty() {
        return;
    }
    for window in windows {
        let _ = window.update(cx, |_, window, _| window.remove_window());
    }
    cx.update(|cx| {
        cx.clear_globals();
        gpui::SystemWindowTabController::init(cx);
    });
}

/// A test app whose text is as wide as the real app draws it, for tests of
/// what fits a window. A `#[gpui::test]`'s own gives every letter one width.
/// Linux only: macOS starts its platform on the main thread, which a test
/// doesn't have.
#[cfg(target_os = "linux")]
pub fn with_real_text() -> TestAppContext {
    let text = gpui_platform::current_platform(true).text_system();
    TestAppContext::build_with_text_system(gpui::TestDispatcher::new(0), None, text)
}

/// Runs `check` in every language at the width a page has in the smallest
/// window (800 px) and in a window of the default size, in the default theme
/// and in Launcher, which has other fonts.
#[cfg(target_os = "linux")]
pub fn at_every_size(check: impl Fn(crate::i18n::Locale, gpui::Pixels)) {
    for theme in [None, Some("launcher")] {
        THEME.set(theme);
        for &locale in crate::i18n::Locale::all() {
            for width in [732., 1082.] {
                crate::i18n::tests::in_locale(locale, || check(locale, gpui::px(width)));
            }
        }
    }
    THEME.set(None);
}

/// Makes the instance `id` in the Prism Launcher folder `prism`, with these
/// `components` of an `mmc-pack.json`, and returns its folder.
pub fn write_instance(prism: &Path, id: &str, components: &str) -> PathBuf {
    let dir = prism.join("instances").join(id);
    std::fs::create_dir_all(dir.join("minecraft")).unwrap();
    std::fs::write(dir.join("instance.cfg"), format!("name={id}\n")).unwrap();
    let pack = format!(r#"{{"formatVersion":1,"components":[{components}]}}"#);
    std::fs::write(dir.join("mmc-pack.json"), pack).unwrap();
    dir
}

/// Writes an archive with these files.
pub fn write_zip(path: &Path, files: &[(&str, &str)]) {
    use std::io::Write as _;

    let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, text) in files {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(*name, options).unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap();
}

/// Waits for `done`, giving the host's threads time to answer.
#[track_caller]
pub fn wait_for(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    for _ in 0..400 {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {what}");
}

/// Whether the app has all that it asked the host for, and nothing is done to
/// what it shows. Until then a part can be about what is gone, or be off.
pub fn has_answers(cx: &mut VisualTestContext) -> bool {
    cx.update(|_, cx| {
        let backend = cx.try_global::<Backend>();
        backend.is_none_or(Backend::has_answered)
    })
}

/// Shows `packs` in place of the modpacks on this computer from now on.
#[track_caller]
pub fn show_local(packs: Vec<LocalModpack>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        LocalPacks::global(cx).update(cx, |local, cx| local.found(Ok(packs), cx));
    });
    wait_for(cx, "what is shown with them", has_answers);
}

/// Clicks `part` once it is there, at rest and about what the host knows.
#[track_caller]
pub fn click(cx: &mut VisualTestContext, part: &'static str) {
    click_once(has_answers, cx, part);
}

/// [`click`] while something still runs.
#[cfg(feature = "launcher")]
#[track_caller]
pub fn click_meanwhile(cx: &mut VisualTestContext, part: &'static str) {
    click_once(|_| true, cx, part);
}

#[track_caller]
fn click_once(
    is_ready: fn(&mut VisualTestContext) -> bool,
    cx: &mut VisualTestContext,
    part: &'static str,
) {
    let mut bounds = None;
    wait_for(cx, part, |cx| {
        // Before time passes, in which a snackbar would go.
        if !is_ready(cx) {
            return false;
        }
        cx.executor().advance_clock(crate::motion::longest());
        cx.update(|window, cx| window.simulate_next_frame(cx));
        let before = std::mem::replace(&mut bounds, cx.debug_bounds(part));
        before.is_some() && before == bounds && is_ready(cx)
    });
    press_at(bounds.expect(part).center(), cx);
}

/// Presses `part` where it is now, once it is about what the host knows.
#[track_caller]
pub fn press(cx: &mut VisualTestContext, part: &'static str) {
    wait_for(cx, "the host", has_answers);
    press_at(cx.debug_bounds(part).expect(part).center(), cx);
}

pub fn press_at(position: Point<Pixels>, cx: &mut VisualTestContext) {
    // Both at once: an answer of the host in between can move the part away
    // from under the click.
    cx.update(|window, cx| press_now(position, window, cx));
    cx.run_until_parked();
}

/// [`press_at`] for a test that looks at what it starts before that can end.
pub fn press_now(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let down = gpui::MouseDownEvent {
        position,
        button: gpui::MouseButton::Left,
        click_count: 1,
        ..Default::default()
    };
    let up = gpui::MouseUpEvent {
        position,
        button: gpui::MouseButton::Left,
        click_count: 1,
        ..Default::default()
    };
    window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
    window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
}

/// Gives the window its frames until it asks for none, so that all that moves
/// is at rest.
#[track_caller]
pub fn at_rest(cx: &mut VisualTestContext) {
    const FRAME: Duration = Duration::from_millis(16);
    for frame in 0..1000 {
        cx.run_until_parked();
        if cx.update(|window, cx| window.simulate_next_frame(cx)) == 0 {
            return;
        }
        // Only a spinner lasts so long, and what it stands for takes real time.
        if FRAME * frame > crate::motion::longest() && !has_answers(cx) {
            std::thread::sleep(FRAME);
        }
        cx.executor().advance_clock(FRAME);
    }
    panic!("something moves without end");
}

/// Checks that `name`, which this frame draws for the first time, is on its way
/// to a place where it then rests, and returns how far below that it starts.
#[track_caller]
pub fn comes_in(name: &'static str, cx: &mut VisualTestContext) -> f32 {
    let top =
        |cx: &mut VisualTestContext| -> f32 { cx.debug_bounds(name).expect(name).top().into() };
    let start = top(cx);
    assert!(frame(cx, Duration::from_millis(40)), "{name} moves");
    let midway = top(cx);
    at_rest(cx);
    let rest = top(cx);
    assert!(!frame(cx, Duration::from_millis(40)), "{name} rests");
    let (before, after) = ((start - rest).abs(), (midway - rest).abs());
    assert!(after > 0. && after < before, "{start}, {midway}, {rest}");
    start - rest
}

/// A view that draws what a test tells it to, and counts how often.
pub struct Stage<S> {
    pub state: S,
    draw: fn(&mut S, &mut Window, &mut App) -> AnyElement,
    pub draws: usize,
}

impl<S: 'static> Render for Stage<S> {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.draws += 1;
        (self.draw)(&mut self.state, window, cx)
    }
}

pub type View<S> = Entity<Stage<S>>;

/// Opens a window that draws only `draw`.
pub fn stage<S: 'static>(
    cx: &mut TestAppContext,
    state: S,
    draw: fn(&mut S, &mut Window, &mut App) -> AnyElement,
) -> (View<S>, &mut VisualTestContext) {
    let (view, cx) = cx.add_window_view(|_, _| Stage {
        state,
        draw,
        draws: 0,
    });
    cx.run_until_parked();
    (view, cx)
}

/// Changes the view's state and draws it.
pub fn change<S: 'static>(view: &View<S>, cx: &mut VisualTestContext, change: impl FnOnce(&mut S)) {
    view.update(cx, |view, cx| {
        change(&mut view.state);
        cx.notify();
    });
    cx.run_until_parked();
}

/// Draws the frame `after` this one and answers whether one was asked for.
pub fn frame(cx: &mut VisualTestContext, after: Duration) -> bool {
    cx.executor().advance_clock(after);
    let asked = cx.update(|window, cx| window.simulate_next_frame(cx)) > 0;
    cx.run_until_parked();
    asked
}

/// Presses `keys` as a keyboard does, which lets each go too.
pub fn press_keys(keys: &'static str, cx: &mut VisualTestContext) {
    let os = cx.read(|cx| cx.platform_info().os);
    for key in keys.split(' ') {
        let keystroke = gpui::Keystroke::parse_with_os(key, os).unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        });
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        cx.run_until_parked();
    }
}

mod tests {
    use super::*;
    use crate::pages::ModpacksPage;

    /// What the first still reads as the second starts is not the second's.
    #[gpui::test]
    fn an_app_shows_nothing_of_the_one_before_it(cx: &mut TestAppContext) {
        let [first, second] = [(), ()].map(|()| tempfile::tempdir().unwrap());
        for (dir, name) in [(&first, "Old"), (&second, "New")] {
            let folder = dir.path().join("mc/modpacks").join(name);
            std::fs::create_dir_all(folder).unwrap();
        }
        let names = |cx: &mut VisualTestContext| {
            let packs = cx.update(|_, cx| LocalPacks::global(cx));
            packs.read_with(cx, |packs, _| {
                let names = packs.listed().map(|pack| pack.name.clone());
                names.collect::<Vec<_>>()
            })
        };
        let (_old, mut old) = open(first.path(), cx, ModpacksPage::new);
        wait_for(&mut old, "the first list", |cx| names(cx) == ["Old"]);
        old.update(|_, cx| LocalPacks::changed(cx));
        let (_new, mut new) = open(second.path(), cx, ModpacksPage::new);
        assert!(names(&mut new).is_empty());
        wait_for(&mut new, "the second list", |cx| names(cx) == ["New"]);
        wait_for(&mut new, "its row", |cx| {
            cx.debug_bounds("pack-0").is_some()
        });
    }
}
