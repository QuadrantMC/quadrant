//! Whole searches in the dialog, over rounds that are only said to be played.

use std::path::Path;

use gpui::{Context, Empty, IntoElement, Render, TestAppContext, VisualTestContext, Window};
use gpui_component::WindowExt as _;
use quadrant_core::launcher::broken_mod::Verdict;
use quadrant_host::QuadrantHost;
use tempfile::TempDir;

use super::*;
use crate::{
    events, game_crash,
    game_crash::{CrashId, CrashNote, Place},
    test_app::{self, click, leave_game, wait_for},
};

const LOOKS: &str = "Better Looks";

/// Alpha, with one mod that needs another.
const MODS: [(&str, &str, &str); 4] = [
    ("iris", "Iris Shaders", "minecraft"),
    ("looks", LOOKS, "iris"),
    ("lithium", "Lithium", "minecraft"),
    ("sodium", "Sodium", "minecraft"),
];

struct Page;

impl Render for Page {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

struct App {
    dir: TempDir,
    id: String,
    cx: VisualTestContext,
}

impl App {
    fn open(cx: &mut TestAppContext) -> Self {
        Self::showing(cx, |_, _| Page)
    }

    /// With `page`, which is made for the instance that plays Alpha.
    fn showing<V: Render>(
        cx: &mut TestAppContext,
        page: impl FnOnce(&str, &mut gpui::App) -> V,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut id = String::new();
        let (_, mut cx) = test_app::open_showing(&["launcher"], dir.path(), cx, |_, cx| {
            samples::make_pack(&dir.path().join("mc/modpacks/Alpha"), &MODS).unwrap();
            let host = Backend::global(cx).host();
            let made = host.launcher().new_for_modpack("Alpha").unwrap();
            id = made.id().to_string();
            page(&id, cx)
        });
        cx.update(|_, cx| Instances::changed(cx));
        let of = id.clone();
        wait_for(&mut cx, "the instance", |cx| {
            cx.update(|_, cx| Instances::global(cx).read(cx).get(&of).is_some())
        });
        Self { dir, id, cx }
    }

    fn host(&mut self) -> QuadrantHost {
        self.cx.update(|_, cx| Backend::global(cx).host())
    }

    fn open_search(&mut self) {
        let id = self.id.clone();
        self.cx.update(|window, cx| super::open(id, window, cx));
    }

    #[track_caller]
    fn begin(&mut self) {
        self.wait_for("start-form");
        click(&mut self.cx, "confirm");
    }

    fn search(&mut self) -> Option<SearchInfo> {
        let id = self.id.clone();
        self.cx
            .update(|_, cx| Instances::global(cx).read(cx).search_of(&id).cloned())
    }

    #[track_caller]
    fn start(&mut self) {
        self.open_search();
        self.begin();
        self.wait_for("play-round");
    }

    #[track_caller]
    fn wait_for(&mut self, part: &'static str) {
        wait_for(&mut self.cx, part, |cx| cx.debug_bounds(part).is_some());
    }

    /// Plays a round without a game.
    fn play(&mut self, crash: Option<&str>) {
        let (host, search) = (self.host(), self.search().unwrap());
        let event = samples::end_round(&host, &search, crash).unwrap();
        events::report(event, &mut self.cx);
    }

    /// The names of the mods of the next round.
    fn on(&mut self) -> Vec<String> {
        let info = self.search().unwrap();
        let search = info.search.rounds.search();
        let on = search.round().unwrap().on;
        on.iter()
            .map(|place| search.suspects()[*place].name.clone())
            .collect()
    }

    fn told(&mut self) -> usize {
        let info = self.search().unwrap();
        info.search.rounds.search().told().len()
    }

    /// Waits until so many rounds were answered.
    #[track_caller]
    fn wait_told(&mut self, count: usize) {
        for _ in 0..400 {
            self.cx.run_until_parked();
            if self.told() == count {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("{} rounds were answered, not {count}", self.told());
    }

    fn is_over(&mut self) -> bool {
        let info = self.search().unwrap();
        info.search.rounds.search().verdict().is_some()
    }

    /// Answers every round as if Better Looks was to blame.
    #[track_caller]
    fn blame_looks(&mut self) {
        for _ in 0..12 {
            if self.is_over() {
                return self.wait_for("search-verdict");
            }
            let answer = match self.on().iter().any(|name| name == LOOKS) {
                true => "still-there",
                false => "gone",
            };
            let before = self.told();
            self.play(None);
            self.wait_for(answer);
            click(&mut self.cx, answer);
            self.wait_told(before + 1);
        }
        panic!("nothing was found");
    }

    fn has_dialog(&mut self) -> bool {
        self.cx.update(|window, cx| window.has_active_dialog(cx))
    }

    fn is_on(&self, jar: &str) -> bool {
        self.dir
            .path()
            .join("mc/modpacks/Alpha")
            .join(jar)
            .is_file()
    }

    fn stand_ins(&self) -> usize {
        let instances = std::fs::read_dir(self.dir.path().join("data/instances")).unwrap();
        let names = instances.map(|it| it.unwrap().file_name().into_string().unwrap());
        names.filter(|name| name.starts_with("mod-search")).count()
    }
}

#[gpui::test]
fn the_broken_mod_is_found_and_turned_off(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.start();
    assert_eq!(app.stand_ins(), 1);
    app.blame_looks();
    for jar in ["iris.jar", "looks.jar", "lithium.jar", "sodium.jar"] {
        assert!(app.is_on(jar), "{jar} is changed before the end");
    }
    let info = app.search().unwrap();
    let suspects = info.search.rounds.search().suspects().iter();
    let place = suspects.clone().position(|it| it.name == LOOKS).unwrap();
    assert!(app.cx.debug_bounds("turn-off-0").is_some() == (place == 0));
    let button = ["turn-off-0", "turn-off-1", "turn-off-2", "turn-off-3"][place];
    click(&mut app.cx, button);
    wait_for(&mut app.cx, "the message", |cx| {
        let told = cx.update(|_, cx| snackbar::text(cx));
        told.is_some_and(|told| told == "Better Looks is off now")
    });
    assert!(!app.is_on("looks.jar") && app.is_on("iris.jar"));
    assert!(!app.has_dialog() && app.search().is_none());
    assert_eq!(app.stand_ins(), 0);
}

#[gpui::test]
fn one_of_several_is_turned_off_and_the_others_stay(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.start();
    let mut answers = vec!["gone", "still-there"];
    while !app.is_over() {
        let (answer, before) = (answers.pop().unwrap_or("unclear"), app.told());
        app.play(None);
        app.wait_for(answer);
        click(&mut app.cx, answer);
        app.wait_told(before + 1);
    }
    app.wait_for("search-verdict");
    let info = app.search().unwrap();
    let search = info.search.rounds.search();
    let Some(Verdict::OneOf { mods, .. }) = search.verdict() else {
        panic!("{search:?}");
    };
    // The first in the list, which can be longer than the dialog.
    let first = ["turn-off-0", "turn-off-1", "turn-off-2", "turn-off-3"][mods[0]];
    click(&mut app.cx, first);
    wait_for(&mut app.cx, "the mod to be off", |cx| {
        cx.debug_bounds(first).is_none()
    });
    assert!(!app.is_on(&search.suspects()[mods[0]].file));
    assert!(app.has_dialog() && app.search().is_some());
}

#[gpui::test]
fn the_same_crash_answers_and_can_be_taken_back(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.start();
    app.play(Some("java.lang.IllegalStateException: no looks"));
    app.wait_told(1);
    // Without any mod it is another one, which says nothing by itself.
    app.play(Some("java.net.BindException: in use"));
    app.wait_for("search-crash");
    click(&mut app.cx, "gone");
    app.wait_told(2);
    let before = app.on();
    app.play(Some("java.lang.IllegalStateException: no looks"));
    app.wait_told(3);
    click(&mut app.cx, "undo-answer");
    app.wait_for("still-there");
    assert_eq!(app.on(), before);
}

#[gpui::test]
fn a_round_that_ends_out_of_sight_leads_back(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.start();
    click(&mut app.cx, "confirm");
    wait_for(&mut app.cx, "the dialog to close", |cx| {
        cx.update(|window, cx| !window.has_active_dialog(cx))
    });
    app.play(None);
    wait_for(&mut app.cx, "the message", |cx| {
        let told = cx.update(|_, cx| snackbar::text(cx));
        told.is_some_and(|told| told == "Alpha: is the problem still there?")
    });
    app.open_search();
    app.wait_for("still-there");
    click(&mut app.cx, "end-search");
    wait_for(&mut app.cx, "the end", |cx| {
        cx.update(|window, cx| !window.has_active_dialog(cx))
    });
    assert!(app.search().is_none());
    assert_eq!(app.stand_ins(), 0);
}

#[gpui::test]
fn a_chosen_world_is_copied(cx: &mut TestAppContext) {
    use crate::pages::entry_tabs::samples::{Level, make_world};

    let mut app = App::open(cx);
    let game = app.host().launcher().game_folder(&app.id).unwrap();
    let level = Level {
        name: "Home",
        mode: 0,
        difficulty: 2,
        hardcore: false,
        played: chrono::Utc::now(),
        version: "1.21.1",
    };
    let world = make_world(&game, "home", &level).unwrap();
    app.open_search();
    app.wait_for("search-size");
    click(&mut app.cx, "search-world-1");
    app.begin();
    app.wait_for("play-round");
    let search = app.search().unwrap();
    assert_eq!(search.search.world.as_deref(), Some("home"));
    assert!(Path::new(&world).join("level.dat").is_file());
}

#[gpui::test]
fn a_crash_without_a_reason_offers_the_search(cx: &mut TestAppContext) {
    struct Note(gpui::Entity<CrashNote>);

    impl Render for Note {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().child(self.0.clone())
        }
    }

    let mut app = App::showing(cx, |id, cx| {
        let host = Backend::global(cx).host();
        leave_game(&host, id, "[12:00:00] [main/INFO]: Loading Minecraft", None);
        let crash: game_crash::CrashId = CrashId::last(id);
        Note(CrashNote::new(crash, Place::List, cx))
    });
    click(&mut app.cx, "find-broken-mod");
    app.wait_for("start-form");
}
