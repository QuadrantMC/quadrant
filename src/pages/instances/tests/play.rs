//! What an entry of the list is played with, and what becomes of its worlds.

use std::time::Duration;

use quadrant_core::models::PackServer;

use super::*;
use crate::pages::mod_install::tests::from_host;

const MS: Duration = Duration::from_millis(1);

impl<V: Render> App<V> {
    /// The instances that `pack` is always played with.
    pub(super) fn bound(&mut self, pack: &str) -> Vec<String> {
        let list = self.host().launcher().list().unwrap();
        let mut ids = Vec::new();
        for info in list.instances {
            if info.instance.is_bound_to(pack) {
                ids.push(info.instance.id().to_string());
            }
        }
        ids
    }

    /// Presses Play of the entry at `place`, which makes what it needs, and
    /// leaves the question whether to play the demo.
    #[track_caller]
    fn try_playing(&mut self, play: &'static str) {
        self.click(play);
        self.wait_shown("play-demo");
        self.click("cancel");
    }

    /// Has the modpack at `place` played with the choice that is `down` below
    /// the present one.
    #[track_caller]
    fn change_worlds(&mut self, more: &'static str, down: usize) {
        self.click(more);
        self.click("menu-worlds");
        self.choose_worlds(down);
    }

    #[track_caller]
    pub(super) fn choose_worlds(&mut self, down: usize) {
        self.pick("choose-worlds", down);
        self.click("confirm");
        self.wait("the dialog to close", |app| !app.dialog_open());
    }
}

impl App {
    /// Has the modpacks "Alpha" and "Beta", which are played with the instance
    /// `Survival`. It has the mods of Beta.
    pub(super) fn shares(&mut self, options: InstanceOptions) -> String {
        let id = self.make("Survival", options);
        for pack in ["Alpha", "Beta"] {
            self.has_pack(pack);
            let bound = self.host().launcher().bind_modpack(pack, Some(&id));
            bound.unwrap();
        }
        self.apply(&id, "Beta", false);
        id
    }

    /// The modpack whose mods the instance has.
    pub(super) fn runs(&mut self, id: &str) -> Option<String> {
        self.host().launcher().get(id).unwrap().modpack
    }

    /// The instance that the modpack is played with.
    fn played_with(&mut self, pack: &str) -> Option<String> {
        self.cx.update(|_, cx| {
            let instances = Instances::global(cx);
            let info = instances.read(cx).played_with(pack);
            info.map(|info| info.instance.id().to_string())
        })
    }

    pub(super) fn wait_idle(&mut self) {
        self.wait("the ops", |app| {
            app.cx.update(|_, cx| {
                let is_known = Instances::global(cx).read(cx).is_known();
                is_known && !InFlight::<Op>::is_any(cx, |_| true)
            })
        });
    }
}

/// Every folder in which a game could have its worlds.
pub(super) fn folders<V>(app: &App<V>) -> Vec<String> {
    let folders = std::fs::read_dir(app.dir.path().join("data/instances")).unwrap();
    let names = folders.map(|folder| folder.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<_> = names.filter(|name| !name.starts_with('.')).collect();
    names.sort();
    names
}

#[gpui::test]
fn minecraft_without_mods_is_made_and_opened(cx: &mut TestAppContext) {
    let mut app = App::with(cx, |window, cx| {
        QuadrantApp::new(Route::Modpacks, window, cx)
    });
    app.wait_shown("no-entries");
    app.click("create-first");
    app.click("new-minecraft");
    app.wait_shown("version");
    assert!(app.shows("loader-hint"), "it is without mods");
    // The versions have to be there first.
    app.wait("the instance to be made", |app| {
        // It can close at any time after the first press.
        if let Some(confirm) = app.cx.debug_bounds("confirm") {
            app.cx.simulate_click(confirm.center(), Default::default());
        }
        app.shows("play-pack-open")
    });
    // The name is the one that was suggested.
    let made = app.shown("Minecraft-1.21.1").unwrap();
    assert_eq!(
        (made.name.as_str(), made.minecraft_version.as_str()),
        ("Minecraft 1.21.1", "1.21.1")
    );
    assert_eq!(made.loader, None);
    app.click("back");
    app.wait_shown("entry-0");
}

#[gpui::test]
fn a_modpack_without_worlds_is_played_with_one_press(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.try_playing("play-pack-0");
    // It got an instance of its own, for its own game.
    let made = app.instance("Pack");
    assert_eq!(made.minecraft_version, "1.20.1");
    assert_eq!(made.loader, Some(fabric(LoaderVersion::Latest)));
    assert!(made.is_bound_to("Pack"));
    app.wait("its worlds", |app| app.shown("Pack").is_some());
    assert!(!app.shows("entry-1"), "they are the modpack's");

    app.try_playing("play-pack-0");
    assert_eq!(folders(&app), ["Pack"]);
    app.report("Pack", InstanceChange::Installing(assets()));
    app.wait_shown("cancel-pack-0");
    assert!(app.shows("filled"), "how far it is");
}

#[gpui::test]
fn a_modpack_that_moved_on_asks_before_it_is_played(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    // For 1.21.1, without a loader.
    let id = app.make("Survival", InstanceOptions::default());
    app.change_worlds("more-0", 1);
    app.wait("the worlds", |app| app.bound("Pack") == [id.clone()]);
    let info = app.host().launcher().get(&id).unwrap();
    assert_eq!(info.modpack, None, "it gets it when it is played");

    app.click("play-pack-0");
    app.wait_shown("keep-game");
    assert!(app.shows("older-version"), "its worlds may not survive it");
    app.click("cancel");
    assert_eq!(app.instance(&id).minecraft_version, "1.21.1");
    app.click("play-pack-0");
    app.wait_shown("keep-game");
    // Enter gives the modpack its own game, though "Keep" stands above that.
    app.press("enter");
    app.wait_shown("play-demo");
    assert_eq!(app.instance(&id).minecraft_version, "1.20.1");
    let info = app.host().launcher().get(&id).unwrap();
    assert_eq!(info.modpack.as_deref(), Some("Pack"));
}

#[gpui::test]
fn modpacks_share_worlds_and_part_again(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Alpha");
    app.has_pack("Beta");
    app.try_playing("play-pack-0");
    app.wait("its worlds", |app| app.shown("Alpha").is_some());

    app.change_worlds("more-1", 1);
    app.wait("the share", |app| app.bound("Beta") == ["Alpha"]);
    assert_eq!(app.bound("Alpha"), ["Alpha"]);
    app.wait("what it says", |app| app.told().is_some());
    let told = app.told().unwrap();
    assert!(told.contains("Alpha") && told.contains("Beta"), "{told}");
    app.report("Alpha", InstanceChange::Installing(assets()));
    app.wait_shown("cancel-pack-0");
    assert!(app.shows("play-pack-1"), "it isn't the one that starts");
    app.report("Alpha", InstanceChange::NotInstalling);

    // The one whose worlds they were can leave as well.
    app.change_worlds("more-0", 0);
    app.wait("its own", |app| app.bound("Alpha") == ["Alpha-2"]);
    assert_eq!(app.bound("Beta"), ["Alpha"]);
    assert_eq!(folders(&app), ["Alpha", "Alpha-2"]);

    // New ones, which leave the old in the list.
    app.wait("both", |app| app.shown("Alpha-2").is_some());
    app.change_worlds("more-0", 1);
    app.wait("new worlds", |app| app.bound("Alpha") == ["Alpha-3"]);
    app.wait_shown("entry-1");
    assert_eq!(folders(&app), ["Alpha", "Alpha-2", "Alpha-3"]);
}

#[gpui::test]
fn worlds_a_modpack_only_runs_stay_with_it_when_another_joins(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Alpha");
    app.has_pack("Beta");
    let id = app.make("Survival", InstanceOptions::default());
    app.apply(&id, "Alpha", true);
    assert!(!app.shows("entry-2"));
    assert!(app.bound("Alpha").is_empty());
    app.change_worlds("more-1", 1);
    app.wait("the share", |app| app.bound("Beta") == [id.clone()]);
    assert_eq!(app.bound("Alpha"), [id]);
}

/// Two instances have the modpack, and it is played with the better one.
#[gpui::test]
fn what_runs_a_modpacks_mods_is_played_without_taking_its_worlds(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    for name in ["First", "Second"] {
        let id = app.make(name, InstanceOptions::default());
        app.apply(&id, "Pack", name == "Second");
    }
    app.wait("both", |app| app.shows("entry-0") && !app.shows("entry-2"));
    app.try_playing("play-pack-1");
    assert_eq!(app.bound("Pack"), ["Second"]);
}

#[gpui::test]
fn a_modpack_is_exported_and_copied_as_itself(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.shares(InstanceOptions::default());
    app.click("more-1");
    app.click("menu-export");
    app.click("format-Prism Launcher");
    app.wait_shown("export-Settings");
    assert_eq!(app.runs(&id).as_deref(), Some("Beta"));
    app.click("cancel");

    app.click("more-0");
    app.click("menu-export");
    app.click("format-Prism Launcher");
    app.wait_shown("export-Settings");
    assert_eq!(app.runs(&id).as_deref(), Some("Alpha"));
    app.click("cancel");

    app.click("more-0");
    app.click("menu-duplicate");
    app.click("confirm");
    let name = t_with("copyOf", &[("name", "Alpha")]);
    app.wait("the copy", |app| {
        let list = app.host().launcher().list().unwrap();
        list.instances
            .iter()
            .any(|info| info.instance.name == *name)
    });
}

/// Whoever exports it decides whether others get the address.
#[gpui::test]
fn an_export_for_prism_offers_the_server_of_the_modpack(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.shares(InstanceOptions::default());
    from_host(&mut app.cx, |host| async move {
        let server = PackServer::new("Friends", "play.example.net")?;
        host.set_modpack_server("Alpha", Some(server)).await
    });
    for is_wanted in [false, true] {
        app.click("more-0");
        app.click("menu-export");
        app.click("format-Prism Launcher");
        app.wait_shown("export-ModpackServer");
        if is_wanted {
            app.click("export-ModpackServer");
        }
        app.click("confirm");
        let to = app.dir.path().join(format!("{is_wanted}.zip"));
        let chosen = to.clone();
        app.cx.simulate_new_path_selection(|_| Some(chosen));
        app.wait("the export", |_| to.exists());
        app.wait_idle();
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&to).unwrap()).unwrap();
        let manifest = archive.by_name(".minecraft/mods/modConfigV2.json").unwrap();
        let manifest = std::io::read_to_string(manifest).unwrap();
        assert_eq!(manifest.contains("play.example.net"), is_wanted);
    }
}

/// It can be the first thing that the app does.
#[gpui::test]
fn a_shortcut_plays_its_modpack_whatever_was_played_last(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.shares(InstanceOptions::default());
    let play = |pack: &'static str, app: &mut App| {
        app.cx.update(|window, cx| {
            LocalPacks::changed(cx);
            Instances::changed(cx);
            crate::instances::play::play_kept(pack.into(), "Survival".into(), window, cx);
        })
    };
    play("Gone", &mut app);
    app.wait("the missing modpack", |app| {
        app.told() == Some(t("errorModpackMissing"))
    });
    app.wait_idle();
    assert_eq!(app.runs(&id).as_deref(), Some("Beta"));

    play("Alpha", &mut app);
    // It is for another game than the instance.
    app.wait_shown("keep-game");
    app.click("keep-game");
    app.wait_shown("play-demo");
    assert_eq!(app.runs(&id).as_deref(), Some("Alpha"));
    assert_eq!(folders(&app), ["Survival"]);
}

/// What the instance has is what goes into the archive.
#[gpui::test]
fn an_export_never_has_the_mods_of_another_modpack(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.shares(InstanceOptions::default());
    let repairs = |repairs: bool, app: &mut App| {
        app.cx.update(|_, cx| {
            let op = repairs.then(|| Op::Repair("Survival".into()));
            InFlight::<Op>::global(cx).update(cx, |ops, cx| ops.preview(op, cx));
        })
    };
    app.click("more-0");
    app.click("menu-export");
    repairs(true, &mut app);
    app.click("format-Prism Launcher");
    app.wait_shown("export-again");
    app.click("export-again");
    app.wait_shown("export-again");
    assert!(!app.shows("export-Settings"));
    repairs(false, &mut app);
    app.click("export-again");
    app.wait_shown("export-Settings");
    assert_eq!(app.runs(&id).as_deref(), Some("Alpha"));

    app.apply(&id, "Beta", false);
    app.click("confirm");
    let to = app.dir.path().join("out.zip");
    let chosen = to.clone();
    app.cx.simulate_new_path_selection(|_| Some(chosen));
    app.wait("the export", |_| to.exists());
    app.wait_idle();
    assert_eq!(app.runs(&id).as_deref(), Some("Alpha"));
}

/// It goes by which one suits it best only until something else is done to one
/// of them.
#[gpui::test]
fn a_modpack_keeps_its_worlds_when_a_copy_has_its_mods(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Zeta");
    let id = app.make("Survival", InstanceOptions::default());
    app.apply(&id, "Zeta", true);
    app.click("more-0");
    app.click("menu-duplicate");
    app.click("same-mods");
    app.click("confirm");
    app.wait_shown("entry-1");
    assert_eq!(app.played_with("Zeta"), Some(id));
}

impl App {
    /// Has "Alpha" and "Beta" share worlds, of which there is a copy with the
    /// mods of Beta.
    fn shares_what_has_a_copy(&mut self) {
        self.shares(InstanceOptions::default());
        self.click("more-1");
        self.click("menu-duplicate");
        self.click("same-mods");
        self.write("copy-name", "Backup");
        self.click("confirm");
        self.wait_shown("entry-1");
        self.wait_idle();
    }
}

#[gpui::test]
fn a_copy_isnt_taken_for_worlds_that_are_deleted(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.shares_what_has_a_copy();
    let fails = Op::Delete {
        id: "gone".into(),
        packs: vec!["Beta".into()],
    };
    app.cx.update(|_, cx| InFlight::start(fails, cx));
    app.wait_idle();
    assert_eq!(folders(&app), ["Backup", "Survival"], "nothing is left");
    assert_eq!(app.bound("Beta"), ["Survival"]);

    app.click("more-0");
    app.click("menu-delete-worlds");
    app.click("confirm");
    app.wait("them to go", |app| app.shown("Survival").is_none());
    app.wait_idle();
    assert_eq!(app.played_with("Alpha"), None);
    assert_eq!(app.played_with("Beta").as_deref(), Some("Beta"));
    assert!(app.shows("entry-1"), "the copy is still in the list");
    assert_eq!(folders(&app), ["Backup", "Beta"]);
}

#[gpui::test]
fn a_copy_isnt_taken_for_worlds_of_its_own(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.shares_what_has_a_copy();
    app.change_worlds("more-2", 0);
    app.wait("its own", |app| app.bound("Beta") == ["Beta"]);
    app.wait_idle();
    assert_eq!(app.played_with("Beta").as_deref(), Some("Beta"));
    assert!(app.shows("entry-1"), "the copy is still in the list");
    assert_eq!(folders(&app), ["Backup", "Beta", "Survival"]);
}

impl App {
    /// Has "Beta" be one that no instance can be made for: with `manifest`, if
    /// that isn't its own with a loader that Quadrant doesn't offer.
    fn beta_cant_have_new_worlds(&mut self, manifest: Option<&str>) {
        let file = self.dir.path().join("mc/modpacks/Beta/modConfigV2.json");
        let own = std::fs::read_to_string(&file).unwrap();
        let old_loader = own.replace("Fabric", "Rift");
        std::fs::write(&file, manifest.unwrap_or(&old_loader)).unwrap();
        self.cx.update(|_, cx| LocalPacks::changed(cx));
        self.wait("the modpack", |app| {
            app.cx.update(|_, cx| {
                let packs = LocalPacks::global(cx);
                let beta = packs.read(cx).named("Beta");
                beta.is_some_and(|pack| pack.mod_loader != ModLoader::Fabric)
            })
        });
        let made = self.host().launcher().new_for_modpack("Beta");
        assert!(made.is_err());
    }
}

/// It isn't asked for new ones, but for these to go.
#[gpui::test]
fn worlds_are_deleted_for_a_modpack_that_cant_have_new_ones(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.shares_what_has_a_copy();
    app.beta_cant_have_new_worlds(None);
    app.click("more-0");
    app.click("menu-delete-worlds");
    app.click("confirm");
    app.wait_idle();
    assert_eq!(folders(&app), ["Backup"], "{:?}", app.told());
}

#[gpui::test]
fn worlds_are_deleted_for_a_modpack_that_cant_be_read(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.shares_what_has_a_copy();
    app.beta_cant_have_new_worlds(Some("{"));
    app.click("more-0");
    app.click("menu-delete-worlds");
    app.click("confirm");
    app.wait_idle();
    assert_eq!(folders(&app), ["Backup"], "{:?}", app.told());
}

#[gpui::test]
fn a_modpack_that_cant_have_new_worlds_can_leave_shared_ones(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.shares(InstanceOptions::default());
    app.beta_cant_have_new_worlds(None);
    app.change_worlds("more-1", 0);
    app.wait_idle();
    assert!(app.bound("Beta").is_empty(), "{:?}", app.told());
    assert_eq!(app.bound("Alpha"), ["Survival"]);
    assert_eq!(app.played_with("Beta"), None);

    // It can still take those of another.
    app.change_worlds("more-1", 1);
    app.wait_idle();
    assert_eq!(app.bound("Beta"), ["Survival"]);
}

/// The end of it gives the modpacks other worlds, over what was chosen since.
#[gpui::test]
fn no_worlds_are_chosen_while_the_present_ones_are_deleted(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.shares_what_has_a_copy();
    app.has_pack("Gamma");
    let deletes = |deletes: bool, app: &mut App| {
        app.cx.update(|_, cx| {
            let op = deletes.then(|| Op::Delete {
                id: "Survival".into(),
                packs: vec!["Alpha".into(), "Beta".into()],
            });
            InFlight::<Op>::global(cx).update(cx, |ops, cx| ops.preview(op, cx));
        })
    };
    // Beta to the copy, and Gamma to what is about to go.
    for (more, down) in [("more-2", 1), ("more-3", 2)] {
        app.cx
            .update(|_, cx| snackbar::show(cx, SnackbarKind::Neutral, "-"));
        app.click(more);
        app.click("menu-worlds");
        deletes(true, &mut app);
        app.pick("choose-worlds", down);
        app.click("confirm");
        app.cx.run_until_parked();
        let busy = describe(ErrorCode::Busy.into());
        assert_eq!(app.told(), Some(busy), "{more}");
        deletes(false, &mut app);
        app.wait("the dialog to close", |app| !app.dialog_open());
    }
    assert_eq!(app.bound("Beta"), ["Survival"]);
    assert!(app.bound("Gamma").is_empty());

    deletes(true, &mut app);
    app.click("more-2");
    app.click("menu-worlds");
    assert!(app.shows("menu-worlds"), "it can't be pressed");
}

#[gpui::test]
fn a_modpack_keeps_its_worlds_when_a_game_changes(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    for name in ["First", "Second"] {
        app.make(name, InstanceOptions::default());
        app.apply(name, "Pack", true);
    }
    assert_eq!(app.played_with("Pack").as_deref(), Some("Second"));
    app.show("Second", Tab::GameSettings);
    app.wait("the loaders", |app| {
        app.shows("loader-version") && !app.shows("loader-status")
    });
    app.pick("loader-version", 1);
    app.wait_shown("save-game");
    app.pick("version", 1);
    app.click("save-game");
    app.wait("the change", |app| {
        app.instance("Second").minecraft_version != "1.20.1"
    });
    app.wait_idle();
    assert_eq!(app.played_with("Pack").as_deref(), Some("Second"));
}

#[gpui::test]
fn a_modpack_keeps_its_worlds_when_others_take_its_game(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    for (name, takes) in [("First", true), ("Second", false)] {
        app.make(name, InstanceOptions::default());
        app.apply(name, "Pack", takes);
    }
    assert_eq!(app.played_with("Pack").as_deref(), Some("First"));
    app.show("Second", Tab::Worlds);
    app.click("take-game");
    app.click("confirm");
    app.wait("the change", |app| {
        app.instance("Second").minecraft_version == "1.20.1"
    });
    app.wait_idle();
    assert_eq!(app.played_with("Pack").as_deref(), Some("First"));
}

#[gpui::test]
fn worlds_that_are_copied_are_left_alone(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.try_playing("play-pack-0");
    app.wait("its worlds", |app| app.shown("Pack").is_some());
    let copies = |copies: bool, app: &mut App| {
        app.cx.update(|_, cx| {
            let op = copies.then(|| Op::Duplicate {
                id: "Pack".into(),
                name: "Copy".into(),
                with_worlds: true,
            });
            InFlight::<Op>::global(cx).update(cx, |ops, cx| ops.preview(op, cx));
        })
    };
    app.click("more-0");
    app.click("menu-delete-worlds");
    app.wait("the question", App::dialog_open);
    copies(true, &mut app);
    app.click("confirm");
    let busy = app.told().unwrap();
    assert!(busy.contains(&*describe(ErrorCode::Busy.into())), "{busy}");

    for entry in ["menu-delete-worlds", "menu-demo", "menu-duplicate"] {
        app.click("more-0");
        app.click(entry);
        assert!(app.shows(entry), "{entry} can't be pressed");
        app.press("escape");
    }
    copies(false, &mut app);
    assert_eq!(folders(&app), ["Pack"]);
}

/// The file says whose worlds they are.
#[gpui::test]
fn no_second_worlds_are_made_for_what_cant_be_read(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.try_playing("play-pack-0");
    app.wait("its worlds", |app| app.shown("Pack").is_some());
    let file = app.dir.path().join("data/instances/Pack/instance.json");
    let kept = std::fs::read(&file).unwrap();
    std::fs::write(&file, "{").unwrap();
    app.cx.update(|_, cx| Instances::changed(cx));
    app.wait_shown("instances-unreadable");
    app.click("play-pack-0");
    app.wait_idle();
    assert_eq!(folders(&app), ["Pack"]);

    std::fs::write(&file, kept).unwrap();
    app.cx.update(|_, cx| Instances::changed(cx));
    app.wait("its worlds", |app| app.shown("Pack").is_some());
    assert_eq!(app.bound("Pack"), ["Pack"]);
    app.try_playing("play-pack-0");
}

/// Another process made them after the list was read.
#[gpui::test]
fn play_takes_the_worlds_that_the_modpack_got_meanwhile(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.wait_shown("play-pack-0");
    let host = app.host();
    let launcher = host.launcher();
    let made = launcher.new_for_modpack("Pack").unwrap();
    launcher.bind_modpack("Pack", Some(made.id())).unwrap();
    assert!(app.played_with("Pack").is_none(), "the list knows already");
    app.try_playing("play-pack-0");
    assert_eq!(folders(&app), ["Pack"]);
    assert_eq!(app.bound("Pack"), ["Pack"]);

    app.change_worlds("more-0", 1);
    app.wait("new worlds", |app| app.bound("Pack") != ["Pack"]);
    app.wait_idle();
    assert_eq!(folders(&app).len(), 2);
}

#[gpui::test]
fn worlds_of_another_game_that_a_modpack_got_meanwhile_can_keep_it(cx: &mut TestAppContext) {
    asks_about_worlds_got_meanwhile(false, cx);
}

#[gpui::test]
fn worlds_of_another_game_that_a_modpack_got_meanwhile_can_take_its(cx: &mut TestAppContext) {
    asks_about_worlds_got_meanwhile(true, cx);
}

/// The list knew of none to ask about.
fn asks_about_worlds_got_meanwhile(takes: bool, cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.wait_shown("play-pack-0");
    let host = app.host();
    let launcher = host.launcher();
    let made = launcher.create(NewInstance {
        name: "Survival".into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    });
    let id = made.unwrap().id().to_string();
    launcher.bind_modpack("Pack", Some(&id)).unwrap();

    app.click("play-pack-0");
    app.wait_shown("keep-game");
    assert!(app.shows("older-version"), "its worlds may not survive it");
    assert_eq!(app.runs(&id), None, "nothing is done yet");
    app.click(if takes { "confirm" } else { "keep-game" });
    app.wait_shown("play-demo");
    assert_eq!(app.runs(&id).as_deref(), Some("Pack"));
    let version = if takes { "1.20.1" } else { "1.21.1" };
    assert_eq!(app.instance(&id).minecraft_version, version);
    assert_eq!(folders(&app), [id]);
}

/// They can be of anything, for as long as the folder is there.
#[gpui::test]
fn worlds_are_made_on_purpose_while_others_cant_be_read(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.make("Broken", InstanceOptions::default());
    let file = app.dir.path().join("data/instances/Broken/instance.json");
    std::fs::write(&file, "{").unwrap();
    app.cx.update(|_, cx| Instances::changed(cx));
    app.wait_shown("instances-unreadable");
    app.click("play-pack-0");
    app.wait_idle();
    assert_eq!(folders(&app), ["Broken"]);

    app.change_worlds("more-0", 1);
    app.wait("new worlds", |app| app.bound("Pack") == ["Pack"]);
    app.wait_idle();
    app.try_playing("play-pack-0");
    assert_eq!(folders(&app), ["Broken", "Pack"]);
}

/// What was under the pointer can have gone elsewhere since.
#[gpui::test]
fn the_second_press_of_a_double_click_starts_nothing(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.wait_shown("play-pack-0");
    let position = app.cx.debug_bounds("play-pack-0").unwrap().center();
    let button = gpui::MouseButton::Left;
    app.cx.simulate_event(gpui::MouseDownEvent {
        position,
        button,
        click_count: 2,
        ..Default::default()
    });
    app.cx.simulate_event(gpui::MouseUpEvent {
        position,
        button,
        click_count: 2,
        ..Default::default()
    });
    app.wait_idle();
    assert!(!app.dialog_open());
    assert!(app.bound("Pack").is_empty());
}

#[gpui::test]
fn what_only_quadrant_plays_has_nowhere_else_to_go_while_it_runs(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    let id = app.make("Survival", InstanceOptions::default());
    assert!(app.shows("where-0"));
    app.report(&id, InstanceChange::Installing(assets()));
    assert!(app.shows("cancel-pack-0") && !app.shows("where-0"));
    app.report(&id, InstanceChange::NotInstalling);

    // An open menu stays until it is closed, and doesn't come back by itself.
    app.click("where-0");
    app.wait_shown("play-recorded");
    app.report(&id, InstanceChange::Installing(assets()));
    assert!(app.shows("place-quadrant"));
    app.press("escape");
    assert!(!app.shows("place-quadrant") && !app.shows("where-0"));
    app.report(&id, InstanceChange::NotInstalling);
    assert!(app.shows("where-0") && !app.shows("play-recorded"));
}

#[gpui::test]
fn a_deleted_modpacks_worlds_stay_in_the_list(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.try_playing("play-pack-0");
    app.wait("its worlds", |app| app.shown("Pack").is_some());
    app.click("more-0");
    app.click("menu-delete");
    app.click("confirm");
    app.wait_shown("entry-0");
    assert!(!app.shows("pack-0"));
    assert_eq!(folders(&app), ["Pack"]);
}

#[gpui::test]
fn a_modpacks_worlds_are_deleted_without_it(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.has_pack("Zeta");
    app.try_playing("play-pack-0");
    app.wait("its worlds", |app| app.shown("Pack").is_some());
    app.change_worlds("more-1", 1);
    app.wait("the share", |app| app.bound("Zeta") == ["Pack"]);
    app.wait("the list", |app| {
        app.cx.update(|_, cx| {
            let instances = Instances::global(cx);
            let info = instances.read(cx).played_with("Zeta");
            info.is_some()
        })
    });
    app.click("more-0");
    app.click("menu-delete-worlds");
    app.wait_shown("lost-for-others");
    app.click("confirm");
    app.wait("them to go", |app| folders(app).is_empty());
    assert!(app.shows("pack-0") && app.shows("pack-1"));
}

#[gpui::test]
fn an_instance_that_goes_takes_its_page_along(cx: &mut TestAppContext) {
    let (mut app, _) = App::details(InstanceOptions::default(), Tab::Worlds, cx);
    app.click("more-open");
    app.click("menu-delete");
    app.click("confirm");
    app.wait_shown("no-entries");
    assert!(!app.shows("play-pack-open"));
}

/// A game may run that only the list can end.
#[gpui::test]
fn what_cant_be_read_is_said_and_keeps_its_buttons(cx: &mut TestAppContext) {
    let mut app = App::open(cx);
    app.has_pack("Pack");
    app.has_pack("Unplayed");
    app.try_playing("play-pack-0");
    app.make("Survival", InstanceOptions::default());
    let folder = app.dir.path().join("data/instances");
    std::fs::write(folder.join("Survival/instance.json"), "{").unwrap();
    app.cx.update(|_, cx| Instances::changed(cx));
    app.wait_shown("instances-unreadable");
    assert!(!app.shows("entry-2"));

    app.report("Pack", InstanceChange::Installing(assets()));
    let away = folder.with_file_name("away");
    std::fs::rename(&folder, &away).unwrap();
    std::fs::write(&folder, "").unwrap();
    app.cx.update(|_, cx| Instances::changed(cx));
    app.wait_shown("instances-failed");
    assert!(app.shows("cancel-pack-0"));
    app.click("play-pack-1");
    app.cx.run_until_parked();
    assert!(!app.dialog_open(), "it could have worlds");

    std::fs::remove_file(&folder).unwrap();
    std::fs::rename(&away, &folder).unwrap();
    app.click("retry");
    app.wait("the instances", |app| !app.shows("instances-failed"));
    assert!(app.shows("play-pack-0"), "nothing is installed any more");
}

#[gpui::test]
fn an_instance_grows_out_of_its_row_and_goes_back_into_it(cx: &mut TestAppContext) {
    use crate::test_app::{at_rest, frame};
    let mut app = App::open(cx);
    app.make("Survival", InstanceOptions::default());
    app.make("Vanilla", InstanceOptions::default());
    app.cx.update(|_, cx| cx.set_reduce_motion(false));
    at_rest(&mut app.cx);
    const ROW: &str = "entry-1";
    let row = app.cx.debug_bounds(ROW).unwrap();
    app.cx.simulate_click(
        gpui::point(row.left() + px(30.), row.top() + px(12.)),
        Default::default(),
    );
    app.cx.run_until_parked();
    assert_eq!(app.cx.debug_bounds(ROW), Some(row), "it starts as the row");
    assert!(frame(&mut app.cx, 40 * MS));
    let midway = app.cx.debug_bounds(ROW).unwrap();
    assert!(midway.size.height > row.size.height, "the row grows");
    at_rest(&mut app.cx);
    assert!(app.cx.debug_bounds(ROW).is_none(), "the list is gone");
    let title = app.page.read_with(&app.cx, |page, cx| page.title(cx));
    assert_eq!(title, Some("Vanilla".into()));
    let page = app.page.clone();
    page.update(&mut app.cx, |page, cx| assert!(page.back(cx)));
    at_rest(&mut app.cx);
    assert_eq!(app.cx.debug_bounds("play-pack-open"), None);
    assert_eq!(app.cx.debug_bounds(ROW), Some(row), "it is the row again");
}

#[gpui::test]
fn a_new_entry_a_tab_and_an_install_come_in(cx: &mut TestAppContext) {
    use crate::test_app::{at_rest, comes_in};
    let mut app = App::open(cx);
    app.make("Survival", InstanceOptions::default());
    app.cx.update(|_, cx| cx.set_reduce_motion(false));
    at_rest(&mut app.cx);
    app.make("Vanilla", InstanceOptions::default());
    assert!(comes_in("entry-1", &mut app.cx) < 0., "from above");

    app.report("Vanilla", InstanceChange::Installing(assets()));
    comes_in("filled", &mut app.cx);
}

#[gpui::test]
fn the_pages_of_two_tabs_slide_past_each_other_under_the_header(cx: &mut TestAppContext) {
    use crate::test_app::{at_rest, frame};
    const MS: std::time::Duration = std::time::Duration::from_millis(1);
    let (mut app, _) = App::details(InstanceOptions::default(), Tab::Screenshots, cx);
    app.cx.update(|_, cx| cx.set_reduce_motion(false));
    at_rest(&mut app.cx);
    let left = |app: &mut App, name| app.cx.debug_bounds(name).map(|it| it.left());
    let header = app.cx.debug_bounds("entry-header");
    let pages = ["screenshots-folder", "game-settings"];
    // Of the first page's button, and then of the second page.
    let mut rest = [left(&mut app, pages[0]), None];
    for (tab, from, to, way) in [("tabGameSettings", 0, 1, 1.), ("tabScreenshots", 1, 0, -1.)] {
        let chip = app.cx.debug_bounds(tab).unwrap();
        app.cx.simulate_click(chip.center(), Default::default());
        app.cx.run_until_parked();
        let start = pages.map(|page| left(&mut app, page).expect("both are drawn"));
        assert_eq!(Some(start[from]), rest[from], "it leaves from its place");
        assert!(frame(&mut app.cx, 60 * MS));
        let midway = pages.map(|page| left(&mut app, page).expect("both are drawn"));
        for page in [from, to] {
            assert!((start[page] - midway[page]) * way > px(0.), "{tab} {page}");
        }
        assert_eq!(app.cx.debug_bounds("entry-header"), header);
        at_rest(&mut app.cx);
        assert_eq!(left(&mut app, pages[from]), None, "it is gone");
        assert_eq!(app.cx.debug_bounds("entry-header"), header);
        rest[to] = rest[to].or(left(&mut app, pages[to]));
        assert_eq!(left(&mut app, pages[to]), rest[to]);
        assert!((start[to] - rest[to].unwrap()) * way > px(0.));
    }
}
