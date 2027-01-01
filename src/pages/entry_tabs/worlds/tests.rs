use std::{path::Path, time::Duration};

use chrono::{TimeDelta, Utc};
use gpui::TestAppContext;
use httpmock::Method::{GET, POST};
use quadrant_core::{
    events::{HostEvent, InstanceChange, InstanceEvent, PlayingAs, RunningGame},
    launcher::{instance::NewInstance, options::InstanceOptions, worlds::fit::WorldFit},
};
use serde_json::json;
use sha1::{Digest as _, Sha1};

use super::*;
use crate::{
    i18n::{Locale, tests::in_locale},
    pages::{
        add_files,
        entry_tabs::{
            samples::{self, Level, make_world},
            tests,
        },
        target::Target,
    },
    test_app::{self, at_rest, press_keys, wait_for},
};

type Tab = tests::Tab<Worlds>;

fn level(name: &str, days: i64) -> Level<'_> {
    Level {
        name,
        mode: 0,
        difficulty: 3,
        hardcore: false,
        played: Utc::now() - TimeDelta::days(days),
        version: "1.21.1",
    }
}

/// The tab over a game folder that `fill` puts worlds into.
fn open(cx: &mut TestAppContext, fill: impl FnOnce(&Path)) -> Tab {
    let mut tab = Tab::open(cx, fill, Worlds::new);
    tab.wait_until_shown("import-world");
    tab
}

impl Tab {
    fn worlds(&mut self) -> Vec<String> {
        self.view.update(&mut self.cx, |view, _| match &view.game {
            Loadable::Ready(game) => game.worlds.iter().map(|world| world.name.clone()).collect(),
            _ => Vec::new(),
        })
    }

    fn servers(&mut self) -> Vec<(String, String)> {
        self.view.update(&mut self.cx, |view, _| match &view.game {
            Loadable::Ready(Game {
                servers: Ok(servers),
                ..
            }) => {
                let servers = servers.iter();
                let named = servers.map(|server| (server.name.clone(), server.address.clone()));
                named.collect()
            }
            _ => Vec::new(),
        })
    }

    #[track_caller]
    fn wait_for_worlds(&mut self, names: &[&str]) {
        for _ in 0..400 {
            if self.worlds() == names {
                return at_rest(&mut self.cx);
            }
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("{:?} instead of {names:?}", self.worlds());
    }

    #[track_caller]
    fn wait_for_servers(&mut self, names: &[&str]) {
        for _ in 0..400 {
            let servers = self.servers();
            if servers.iter().map(|(name, _)| name).eq(names) {
                return at_rest(&mut self.cx);
            }
            self.cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("{:?} instead of {names:?}", self.servers());
    }

    /// Types `text` in place of what the focused field has.
    fn type_over(&mut self, text: &str) {
        press_keys("secondary-a", &mut self.cx);
        self.cx.simulate_input(text);
        self.cx.run_until_parked();
    }
}

#[test]
fn a_world_is_described_in_a_line() {
    let world = World {
        folder: "a".into(),
        name: "A".into(),
        icon: None,
        mode: Some(quadrant_core::launcher::worlds::GameMode::Survival),
        difficulty: Some(quadrant_core::launcher::worlds::Difficulty::Hard),
        hardcore: false,
        version: Some("1.21.1".into()),
        last_played: Some(Utc::now()),
        size: 1 << 20,
        is_readable: true,
    };
    in_locale(Locale::ENGLISH, || {
        let facts = |world: &World| world::facts(world, "1.21.1");
        let line = facts(&world);
        assert!(
            line.starts_with("Survival · Hard · Played today · "),
            "{line}"
        );
        let hardcore = World {
            hardcore: true,
            version: Some("1.20.1".into()),
            ..world.clone()
        };
        let line = facts(&hardcore);
        assert!(
            line.starts_with("Hardcore · Minecraft 1.20.1 · Played today · "),
            "{line}"
        );
        let creative = World {
            mode: Some(quadrant_core::launcher::worlds::GameMode::Creative),
            last_played: None,
            ..world
        };
        assert!(facts(&creative).starts_with("Creative · 1"));
    });
}

#[test]
fn a_copy_warns_of_what_it_would_lose() {
    in_locale(Locale::ENGLISH, || {
        let mods = |count: usize| WorldFit {
            newer_world: None,
            older_world: None,
            missing_mods: (0..count).map(|ix| format!("Mod {ix}")).collect(),
        };
        assert!(dialogs::warnings(&mods(0), "Skyblock").is_empty());
        let few = &dialogs::warnings(&mods(2), "Skyblock")[0];
        assert!(
            few.contains("Skyblock") && few.contains(": Mod 0, Mod 1."),
            "{few}"
        );
        let many = &dialogs::warnings(&mods(40), "Skyblock")[0];
        assert!(many.contains("Mod 4") && !many.contains("Mod 5"), "{many}");
        assert!(many.contains("35"), "{many}");
        let newer = WorldFit {
            newer_world: Some("26.1".into()),
            ..mods(1)
        };
        let told = dialogs::warnings(&newer, "Skyblock");
        assert!(told.len() == 2 && told[0].contains("26.1"), "{told:?}");
    });
}

#[gpui::test]
fn a_game_without_worlds_says_so(cx: &mut TestAppContext) {
    let mut tab = open(cx, |_| {});
    assert_eq!(tab.worlds(), [""; 0]);
    let rows = tab.view.update(&mut tab.cx, |view, _| view.rows.clone());
    assert_eq!(
        rows,
        [Row::Worlds, Row::NoWorlds, Row::Servers, Row::NoServers]
    );
    assert!(tab.shows("import-world") && tab.shows("add-server"));
}

#[gpui::test]
fn a_world_is_renamed_copied_backed_up_and_deleted(cx: &mut TestAppContext) {
    let mut tab = open(cx, |game| {
        make_world(game, "hill", &level("Hilltop", 0)).unwrap();
        make_world(game, "test", &level("Test world", 19)).unwrap();
    });
    assert_eq!(tab.worlds(), ["Hilltop", "Test world"]);

    tab.click("more-world-hill");
    tab.click("world-rename");
    tab.type_over("Valley");
    press_keys("enter", &mut tab.cx);
    tab.wait_for_worlds(&["Valley", "Test world"]);

    tab.click("more-world-hill");
    tab.click("world-copy");
    tab.click("confirm");
    tab.wait_until_told("Valley (copy)");
    wait_for(&mut tab.cx, "the copy", |cx| {
        tab.view.update(cx, |view, _| view.rows.len() == 6)
    });
    assert!(tab.worlds().contains(&"Valley (copy)".to_string()));

    tab.click("more-world-hill");
    tab.click("world-back-up");
    tab.wait_until_told("Valley");
    let backups = std::fs::read_dir(tab.game.join("backups")).unwrap();
    assert_eq!(backups.count(), 1);

    tab.click("more-world-test");
    tab.click("world-delete");
    tab.click("cancel");
    assert!(tab.game.join("saves/test").is_dir());
    tab.click("more-world-test");
    tab.click("world-delete");
    tab.click("confirm");
    tab.wait_until_told("Test world");
    assert!(!tab.game.join("saves/test").exists());
    tab.wait_until_gone("world-test");
    tab.click("snackbar-undo");
    tab.wait_until_shown("world-test");
    assert!(tab.game.join("saves/test/level.dat").is_file());
}

#[gpui::test]
fn a_world_goes_into_another_game(cx: &mut TestAppContext) {
    let mut tab = open(cx, |game| {
        make_world(game, "hill", &level("Hilltop", 0)).unwrap();
    });
    let host = tab.cx.update(|_, cx| Backend::global(cx).host());
    let other = NewInstance {
        name: "Skyblock".into(),
        minecraft_version: "1.20.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    };
    let other = host.launcher().create(other).unwrap().id().to_string();
    tab.cx.update(|_, cx| Instances::changed(cx));
    wait_for(&mut tab.cx, "the other game", |cx| {
        tab.view
            .update(cx, |view, cx| view.instances.read(cx).all().len() == 2)
    });
    let world = tab.view.update(&mut tab.cx, |view, _| match &view.game {
        Loadable::Ready(game) => game.worlds[0].clone(),
        _ => unreachable!(),
    });
    let of = tab.id.clone();
    let form = tab.cx.update(|window, cx| {
        let form = dialogs::copy_world(of, &world, window, cx);
        form.update(cx, |form, cx| form.choose(other.clone(), window, cx));
        form
    });
    wait_for(&mut tab.cx, "what it would lose", |cx| {
        form.update(
            cx,
            |form, _| matches!(&form.fit, Loadable::Ready(fit) if fit.newer_world.is_some()),
        )
    });
    tab.click("confirm");
    tab.wait_until_told("Skyblock");
    let there = host.launcher().game_folder(&other).unwrap();
    let copies: Vec<_> = std::fs::read_dir(there.join("saves")).unwrap().collect();
    assert_eq!(copies.len(), 1);
    assert!(tab.game.join("saves/hill/level.dat").is_file());
}

#[gpui::test]
fn worlds_come_in_from_a_folder(cx: &mut TestAppContext) {
    let mut tab = open(cx, |_| {});
    let from = make_world(&tab.dir.path().join("old"), "folder", &level("Mine", 0)).unwrap();
    let op = Op {
        of: tab.id.clone(),
        act: op::Act::Import(from),
    };
    tab.cx.update(|_, cx| InFlight::start(op, cx));
    tab.wait_until_told("Mine");
    tab.wait_for_worlds(&["Mine"]);
}

/// They come in through the window, whatever tab is open.
#[gpui::test]
fn files_added_to_the_game_show_at_once(cx: &mut TestAppContext) {
    let mut tab = open(cx, |_| {});
    let target = Target::Instance {
        id: tab.id.clone(),
        name: "Survival".into(),
    };
    let add = |name: &str, files: &[(&str, &str)], tab: &mut Tab| {
        let file = tab.dir.path().join(name);
        test_app::write_zip(&file, files);
        tab.cx.update(|window, cx| {
            window.activate_window();
            add_files::add(vec![file], Some(target.clone()), window, cx);
        });
        tab.wait_until_shown("confirm");
        tab.click("confirm");
    };
    let level = "\u{a}\0\0\u{a}\0\u{4}Data\0\0";
    add("castle.zip", &[("Castle/level.dat", level)], &mut tab);
    tab.wait_until_shown("world-Castle");
    tab.click("more-world-Castle");
    tab.click("world-packs");
    let pack = [("pack.mcmeta", "{}"), ("data/a/b.json", "{}")];
    add("loot.zip", &pack, &mut tab);
    tab.wait_until_shown("data-pack-loot.zip");
}

#[gpui::test]
fn servers_are_added_changed_moved_and_removed(cx: &mut TestAppContext) {
    let mut tab = open(cx, |_| {});
    // Nothing listens there, so nobody answers.
    for (name, address) in [("Friends", "127.0.0.1:1"), ("Minigames", "127.0.0.1:2")] {
        tab.click("add-server");
        tab.click("server-name");
        tab.type_over(name);
        tab.click("server-address");
        tab.type_over("not an address");
        press_keys("enter", &mut tab.cx);
        assert!(tab.shows("server-address"), "it can't be added like this");
        tab.type_over(address);
        press_keys("enter", &mut tab.cx);
        wait_for(&mut tab.cx, name, |cx| {
            tab.view.update(cx, |view, _| match &view.game {
                Loadable::Ready(Game {
                    servers: Ok(servers),
                    ..
                }) => servers.iter().any(|server| server.name == name),
                _ => false,
            })
        });
    }
    tab.wait_for_servers(&["Friends", "Minigames"]);
    wait_for(&mut tab.cx, "both to be asked", |cx| {
        tab.view.update(cx, |view, _| view.pings.len() == 2)
    });
    let silent = tab.view.update(&mut tab.cx, |view, _| {
        view.pings.values().all(|ping| matches!(ping, Ping::Silent))
    });
    assert!(silent);

    tab.click("more-server-1");
    tab.click("server-up");
    tab.wait_for_servers(&["Minigames", "Friends"]);

    tab.click("more-server-0");
    tab.click("server-edit");
    tab.click("server-name");
    tab.type_over("Bedwars");
    press_keys("enter", &mut tab.cx);
    tab.wait_for_servers(&["Bedwars", "Friends"]);

    tab.click("more-server-0");
    tab.click("server-address-copy");
    let copied = tab.cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("127.0.0.1:2"));

    tab.click("more-server-0");
    tab.click("server-remove");
    tab.click("confirm");
    tab.wait_for_servers(&["Friends"]);
}

#[gpui::test]
fn nothing_changes_under_a_running_game(cx: &mut TestAppContext) {
    let mut tab = open(cx, |game| {
        make_world(game, "hill", &level("Hilltop", 0)).unwrap();
    });
    let report = |id: &str, change, cx: &mut gpui::VisualTestContext| {
        let instance = id.to_string();
        let event = InstanceEvent { instance, change };
        crate::events::report(HostEvent::Instance(event), cx);
    };
    let game = RunningGame {
        started: Utc::now(),
        player: PlayingAs::Demo,
        minecraft_version: "1.21.1".into(),
        loader: None,
        java: 21,
    };
    let id = tab.id.clone();
    // The host knows of no game, and says so whenever it is asked meanwhile.
    wait_for(&mut tab.cx, "it to say why", |cx| {
        report(&id, InstanceChange::Started(game.clone()), cx);
        cx.debug_bounds("worlds-running").is_some()
    });

    // It ends by itself, having made another world.
    make_world(&tab.game, "new", &level("New", 0)).unwrap();
    let end = quadrant_core::events::GameEnd {
        exit_code: Some(0),
        stopped: false,
        seconds_played: 60,
        crash_report: None,
    };
    report(&id, InstanceChange::Ended(end), &mut tab.cx);
    tab.wait_until_shown("world-new");
    assert!(!tab.shows("worlds-running"));

    let play = instances::Op::Play {
        id,
        how: Default::default(),
    };
    tab.cx.update(|_, cx| {
        InFlight::<instances::Op>::global(cx).update(cx, |ops, cx| ops.preview([play], cx));
    });
    tab.click("more-world-hill");
    tab.click("world-delete");
    assert!(!tab.shows("confirm"), "not while it starts");
}

#[gpui::test]
fn play_starts_the_game_in_the_world(cx: &mut TestAppContext) {
    let mut tab = open(cx, |game| {
        make_world(game, "hill", &level("Hilltop", 0)).unwrap();
    });
    // Nobody is connected, so it asks who plays before anything starts.
    tab.click("play-world-hill");
    assert!(tab.cx.update(|window, cx| {
        use gpui_component::WindowExt as _;
        window.has_active_dialog(cx)
    }));
}

#[gpui::test]
fn only_the_worlds_on_screen_are_drawn(cx: &mut TestAppContext) {
    let mut tab = open(cx, |game| {
        for ix in 0..500 {
            let world = make_world(game, &format!("w{ix}"), &level("World", ix)).unwrap();
            samples::draw(&world.join("icon.png"), (64, 64), 1).unwrap();
        }
    });
    assert_eq!(tab.worlds().len(), 500);
    assert!(tab.shows("world-w0") && !tab.shows("world-w100"));
    let read = tab
        .view
        .update(&mut tab.cx, |view, cx| view.pictures.read(cx).count());
    assert!(read < 30, "{read} pictures");
}

#[gpui::test]
fn the_data_packs_of_a_world_are_switched_deleted_and_known(cx: &mut TestAppContext) {
    let mut tab = open(cx, |game| {
        let world = make_world(game, "hill", &level("Hilltop", 0)).unwrap();
        let packs = world.join("datapacks");
        std::fs::create_dir(&packs).unwrap();
        std::fs::write(packs.join("terra.zip"), "terra of this test").unwrap();
        std::fs::write(packs.join("own.zip"), "own of this test").unwrap();
    });
    let sha1 = |text: &str| -> String {
        let hash = Sha1::digest(text);
        hash.iter().map(|byte| format!("{byte:02x}")).collect()
    };
    let server = test_app::stand_in();
    let version = |id: &str, day: u32, contents: &str| {
        json!({
            "id": id, "project_id": "TERRATEST", "name": id, "version_type": "release",
            "date_published": format!("2026-01-{day:02}T00:00:00Z"),
            "files": [{
                "hashes": { "sha1": sha1(contents), "sha512": "0".repeat(128) },
                "url": "https://cdn.modrinth.com/data/x/terra-2.zip",
                "filename": "terra-2.zip", "primary": true, "size": 3,
            }],
        })
    };
    let old = sha1("terra of this test");
    server.mock(|when, then| {
        when.method(POST)
            .path("/v2/version_files")
            .body_includes(&old);
        then.json_body(json!({ &old: version("old", 1, "terra of this test") }));
    });
    let project = json!({
        "id": "TERRATEST", "project_type": "mod", "slug": "terra",
        "title": "Terralith", "status": "approved",
    });
    server.mock(|when, then| {
        when.method(GET)
            .path("/v2/projects")
            .query_param_includes("ids", "TERRATEST");
        then.json_body(json!([project.clone()]));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v2/project/TERRATEST");
        then.json_body(project.clone());
    });
    server.mock(|when, then| {
        when.method(GET).path("/v2/project/TERRATEST/version");
        then.json_body(json!([version("new", 5, "newer")]));
    });

    tab.click("more-world-hill");
    tab.click("world-packs");
    tab.click("switch-own.zip");
    let packs = tab.game.join("saves/hill/datapacks");
    wait_for(&mut tab.cx, "it to be off", |_| {
        !packs.join("own.zip").exists()
    });
    tab.wait_until_shown("update-terra.zip");
    assert!(!tab.shows("update-own.zip"));

    tab.click("more-data-pack-terra.zip");
    tab.click("data-pack-lock");
    tab.wait_until_gone("update-terra.zip");

    tab.click("more-data-pack-terra.zip");
    tab.click("data-pack-delete");
    tab.wait_until_told("Terralith");
    tab.wait_until_gone("data-pack-terra.zip");
    assert!(!packs.join("terra.zip").exists());
    tab.click("snackbar-undo");
    tab.wait_until_shown("data-pack-terra.zip");
    tab.click("worlds-back");
    assert!(tab.shows("world-hill"));
}

#[test]
#[cfg(target_os = "linux")]
fn every_row_keeps_its_buttons_and_a_name_in_every_language() {
    test_app::at_every_size(|locale, width| {
        let mut cx = test_app::with_real_text();
        let mut tab = open(&mut cx, |game| {
            let name = "A world with a name that somebody made very long on purpose, as people do";
            let world = make_world(game, "hill", &level(name, 200)).unwrap();
            std::fs::create_dir_all(world.join("datapacks/own")).unwrap();
        });
        tab.cx.simulate_resize(gpui::size(width, gpui::px(600.)));
        at_rest(&mut tab.cx);
        let row = tab.cx.debug_bounds("world-hill").unwrap();
        let (play, more) = (
            tab.cx.debug_bounds("play-world-hill").unwrap(),
            tab.cx.debug_bounds("more-world-hill").unwrap(),
        );
        assert!(more.right() <= row.right(), "{locale:?} at {width}");
        let name = play.left() - row.left();
        assert!(name > width * 0.4, "{locale:?} at {width}: {name}");
        let head = tab.cx.debug_bounds("import-world").unwrap();
        assert!(head.right() <= width, "{locale:?} at {width}");
    });
}

#[gpui::test]
fn a_backup_comes_back_next_to_the_world_or_in_its_place(cx: &mut TestAppContext) {
    let mut tab = open(cx, |game| {
        make_world(game, "hill", &level("Hilltop", 0)).unwrap();
    });
    tab.click("more-world-hill");
    tab.click("world-backups");
    tab.wait_until_shown("no-backups");
    tab.click("backups-back");

    tab.click("more-world-hill");
    tab.click("world-back-up");
    tab.wait_until_told("Hilltop");
    let backups = std::fs::read_dir(tab.game.join("backups")).unwrap();
    let file = backups.map(|entry| entry.unwrap().file_name()).next();
    let restore = format!("restore-{}", file.unwrap().to_str().unwrap());
    let restore: &'static str = restore.leak();
    let built = tab.game.join("saves/hill/house");
    std::fs::write(&built, "").unwrap();

    tab.click("more-world-hill");
    tab.click("world-backups");
    tab.wait_until_shown(restore);
    tab.click(restore);
    tab.click("restore-as-new");
    tab.type_over("Before");
    press_keys("enter", &mut tab.cx);
    tab.wait_until_told("Before restored");
    assert!(built.exists());

    tab.click(restore);
    tab.click("restore-in-place");
    tab.click("cancel");
    assert!(built.exists());
    tab.click(restore);
    tab.click("restore-in-place");
    tab.click("confirm");
    tab.wait_until_told("Hilltop restored");
    assert!(!built.exists());
    tab.click("backups-back");
    wait_for(&mut tab.cx, "both worlds", |cx| {
        tab.view.update(cx, |view, _| view.rows.len() == 5)
    });

    // A world that is gone comes back without a question.
    std::fs::remove_dir_all(tab.game.join("saves/hill")).unwrap();
    tab.click("import-world");
    tab.click("import-backup");
    tab.wait_until_shown(restore);
    tab.click(restore);
    tab.wait_until_shown("backups");
    wait_for(&mut tab.cx, "the world", |_| {
        tab.game.join("saves/hill/level.dat").is_file()
    });
}
