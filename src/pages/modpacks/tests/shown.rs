//! The list while the launcher is shown.

use std::path::{Path, PathBuf};

use gpui::{TestAppContext, VisualTestContext, px, size};
use quadrant_core::{
    events::LauncherAccess,
    launcher::{
        instance::{InstanceLoader, LoaderVersion, NewInstance},
        options::InstanceOptions,
        places::{self, Place},
    },
};

use quadrant_host::launcher::PackGame;

use super::*;
use crate::{
    app::QuadrantApp,
    instances::Instances,
    launcher,
    test_app::{at_rest, click, open_showing, press_keys, wait_for},
};

/// The page over the modpacks "Pack" and "Zeta", with a Prism Launcher
/// instance.
fn open(dir: &Path, cx: &mut TestAppContext) -> (Entity<ModpacksPage>, VisualTestContext) {
    write_packs(dir);
    again(dir, cx)
}

fn write_packs(dir: &Path) {
    with_an_instance(dir);
    for name in ["Pack", "Zeta"] {
        write_pack(dir, name);
    }
}

fn write_pack(dir: &Path, name: &str) {
    let folder = dir.join("mc/modpacks").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    let manifest = serde_json::json!({
        "modConfigVersion": "2", "quadrantVersion": "", "name": name,
        "version": "1.21.1", "modLoader": "Fabric", "mods": [],
    });
    std::fs::write(folder.join("modConfigV2.json"), manifest.to_string()).unwrap();
}

/// Has the instance "Plain" play `pack`.
fn play_with_plain(pack: &str, cx: &mut VisualTestContext) {
    make("Plain", cx);
    let host = cx.update(|_, cx| Backend::global(cx).host());
    host.launcher().bind_modpack(pack, Some("Plain")).unwrap();
    cx.update(|_, cx| Instances::changed(cx));
}

/// The app started again.
fn again(dir: &Path, cx: &mut TestAppContext) -> (Entity<ModpacksPage>, VisualTestContext) {
    let (page, mut cx) = open_showing(&["launcher"], dir, cx, ModpacksPage::new);
    cx.simulate_resize(size(px(1082.), px(1200.)));
    wait_shown(&mut cx, "where-1");
    (page, cx)
}

fn is_shown(part: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(part).is_some()
}

#[track_caller]
fn wait_shown(cx: &mut VisualTestContext, part: &'static str) {
    wait_for(cx, part, |cx| is_shown(part, cx));
}

fn told(cx: &mut VisualTestContext) -> String {
    let text = cx.update(|_, cx| snackbar::text(cx));
    text.map(String::from).unwrap_or_default()
}

/// Presses `place` in the menu of the button `arrow`.
#[track_caller]
fn go(arrow: &'static str, place: &'static str, cx: &mut VisualTestContext) {
    click(cx, arrow);
    click(cx, place);
}

/// Presses the main button that says where the modpack is applied. The folders
/// can say so before what applied it is over, and until then it takes no press.
#[track_caller]
fn press_applied(cx: &mut VisualTestContext) {
    wait_for(cx, "the end of it", |cx| {
        let applies = cx.update(|_, cx| InFlight::<prism::Op>::is_any(cx, |_| true));
        !applies && running(cx).is_empty()
    });
    press("applied-0", cx);
}

/// Makes a Minecraft without mods.
fn make(name: &str, cx: &mut VisualTestContext) {
    let host = cx.update(|_, cx| Backend::global(cx).host());
    let new = NewInstance {
        name: name.into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    };
    host.launcher().create(new).unwrap();
    cx.update(|_, cx| Instances::changed(cx));
    wait_for(cx, name, |cx| {
        cx.update(|_, cx| {
            let instances = Instances::global(cx);
            let made = instances.read(cx).all();
            made.iter().any(|info| info.instance.name == name)
        })
    });
    cx.run_until_parked();
}

#[gpui::test]
fn the_main_button_goes_where_the_modpack_went_last(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), cx);
    wait_shown(&mut cx, "play-pack-0");
    go("where-0", "place-minecraft", &mut cx);
    wait_shown(&mut cx, "applied-0");
    assert!(is_shown("on-top", &mut cx), "it was used last");
    assert!(dir.path().join("mc/mods").exists());

    press_applied(&mut cx);
    assert!(told(&mut cx).contains("Minecraft Launcher"));
    assert!(running(&mut cx).is_empty() && !asks(&mut cx));
    assert!(is_shown("applied-0", &mut cx), "it stays applied");

    go("where-0", "place-minecraft", &mut cx);
    wait_shown(&mut cx, "apply-0");
    press("apply-0", &mut cx);
    wait_shown(&mut cx, "applied-0");

    go("where-0", "place-prism-survival", &mut cx);
    let linked = dir.path().join("prism/instances/survival/minecraft/mods");
    wait_for(&mut cx, "the link", |_| linked.is_symlink());
    wait_shown(&mut cx, "applied-0");
    press_applied(&mut cx);
    assert!(told(&mut cx).contains("Prism Launcher (survival)"));

    let (_, mut cx) = again(dir.path(), &mut cx);
    wait_shown(&mut cx, "applied-0");
    let host = cx.update(|_, cx| Backend::global(cx).host());
    let kept = places::read(&host.config_values().unwrap());
    assert_eq!(kept["Pack"].place, Place::Prism("survival".into()));

    go("where-0", "place-prism-survival", &mut cx);
    wait_shown(&mut cx, "apply-0");
    assert!(!linked.is_symlink());

    // An instance that is gone is no place to go.
    std::fs::remove_dir_all(dir.path().join("prism/instances/survival")).unwrap();
    let (_, mut cx) = again(dir.path(), &mut cx);
    wait_shown(&mut cx, "play-pack-0");
}

#[gpui::test]
fn the_main_button_says_where_the_modpack_goes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), cx);
    for shown in ["applied-0", "apply-0"] {
        go("where-0", "place-prism-survival", &mut cx);
        wait_shown(&mut cx, shown);
    }
    let older = r#"{"uid":"net.minecraft","version":"1.20.1"}"#;
    crate::test_app::write_instance(&dir.path().join("prism"), "survival", older);
    let (page, mut cx) = again(dir.path(), &mut cx);
    wait_shown(&mut cx, "apply-0");
    let prism = page.read_with(&cx, |page, cx| page.list.read(cx).cards.prism.clone());
    // The button asks for them when it is drawn.
    wait_for(&mut cx, "its plans", |cx| {
        prism.read_with(cx, |menus, _| !menus.plans_for("Pack").is_empty())
    });
    let mut goes_to = |place: Place| {
        let text = |_: &mut Window, cx: &mut App| main_button::goes_to("Pack", &place, &prism, cx);
        cx.update(text).to_string()
    };
    let minecraft = goes_to(Place::Minecraft);
    assert_eq!(minecraft, "Apply to Minecraft Launcher");
    let prism = goes_to(Place::Prism("survival".into()));
    assert!(
        prism.starts_with("Apply to Prism Launcher (survival)"),
        "{prism}"
    );
    assert!(prism.contains("Will be switched to 1.21.1"), "{prism}");
}

/// Of two instances that have it, another suits the new version better.
#[gpui::test]
fn a_modpack_keeps_its_worlds_when_its_version_changes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), cx);
    let host = cx.update(|_, cx| Backend::global(cx).host());
    let fabric = || {
        Some(InstanceLoader {
            kind: ModLoader::Fabric,
            version: LoaderVersion::Latest,
        })
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    for (name, version) in [("First", "1.21.1"), ("Second", "1.20.1")] {
        let launcher = host.launcher();
        let new = NewInstance {
            name: name.into(),
            minecraft_version: version.into(),
            loader: fabric(),
            options: InstanceOptions::default(),
        };
        let id = launcher.create(new).unwrap().id().to_string();
        let applied = launcher.apply_modpack(&id, "Pack", false);
        runtime.block_on(applied).unwrap();
    }
    cx.update(|_, cx| Instances::changed(cx));
    let plays = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let instances = Instances::global(cx);
            let info = instances.read(cx).played_with("Pack");
            info.map(|info| info.instance.id().to_string())
        })
    };
    wait_for(&mut cx, "the better one", |cx| {
        plays(cx).as_deref() == Some("First")
    });
    let op = Op::Update {
        from: "Pack".into(),
        to: form::NewModpack {
            name: "Pack".into(),
            version: "1.20.1".into(),
            loader: ModLoader::Fabric,
        },
    };
    cx.update(|_, cx| form::start(op, |_, _| {}, cx));
    wait_for(&mut cx, "the change", |cx| {
        let is_idle = running(cx).is_empty();
        cx.update(|_, cx| {
            let instances = Instances::global(cx);
            let info = instances.read(cx).get("First").unwrap();
            let is_older = |game: &PackGame| game.minecraft_version == "1.20.1";
            is_idle && info.made_for.as_ref().is_some_and(is_older)
        })
    });
    assert_eq!(plays(&mut cx).as_deref(), Some("First"));
}

#[gpui::test]
fn the_arrow_keys_go_through_the_places(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), cx);
    press("where-1", &mut cx);
    // They come once the instances are read, and Prism's.
    wait_shown(&mut cx, "play-recorded");
    wait_shown(&mut cx, "place-prism-survival");
    // The first one, which comes with the instances.
    wait_shown(&mut cx, "play-recorded");
    // The third one is the last, and then the first comes again.
    press_keys("down down down down down", &mut cx);
    press_keys("enter", &mut cx);
    wait_shown(&mut cx, "applied-0");
    assert!(dir.path().join("mc/mods").exists());

    press("where-1", &mut cx);
    wait_shown(&mut cx, "place-prism-survival");
    press_keys("up", &mut cx);
    press_keys("enter", &mut cx);
    let linked = dir.path().join("prism/instances/survival/minecraft/mods");
    wait_for(&mut cx, "the link", |_| linked.is_symlink());
}

#[gpui::test]
fn the_places_scroll_along_with_the_focus(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_packs(dir.path());
    let game = r#"{"uid":"net.minecraft","version":"1.21.1"}"#;
    for number in 10..20 {
        let name = format!("zz{number}");
        crate::test_app::write_instance(&dir.path().join("prism"), &name, game);
    }
    let (_, mut cx) = again(dir.path(), cx);
    press("where-1", &mut cx);
    wait_shown(&mut cx, "place-prism-zz19");
    let place = |name, cx: &mut VisualTestContext| {
        at_rest(cx);
        cx.debug_bounds(name).expect(name)
    };
    let list = place("places", &mut cx);
    let (first, last) = ("play-recorded", "place-prism-zz19");
    let is_in_view = |name, cx: &mut VisualTestContext| {
        let row = place(name, cx);
        row.top() >= list.top() && row.bottom() <= list.bottom()
    };
    assert!(is_in_view(first, &mut cx) && !is_in_view(last, &mut cx));
    press_keys("up", &mut cx);
    assert!(is_in_view(last, &mut cx) && !is_in_view(first, &mut cx));
    press_keys("down", &mut cx);
    assert!(is_in_view(first, &mut cx), "the first comes after the last");
    for _ in 0..12 {
        press_keys("tab", &mut cx);
    }
    assert!(is_in_view(last, &mut cx));
}

#[gpui::test]
fn without_a_quadrant_id_a_modpack_is_applied_and_minecraft_asks_for_one(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), cx);
    make("Plain", &mut cx);
    assert!(is_shown("play-pack-0", &mut cx) && is_shown("play-pack-1", &mut cx));
    cx.update(|_, cx| launcher::show(LauncherAccess::NeedsQuadrantId, cx));
    wait_shown(&mut cx, "apply-0");
    assert!(is_shown("sign-in-card", &mut cx));
    assert!(is_shown("start-pack-1", &mut cx) && !is_shown("where-1", &mut cx));

    go("where-0", "place-quadrant", &mut cx);
    wait_for(&mut cx, "the question", asks);
    press("cancel", &mut cx);
    wait_for(&mut cx, "it to close", |cx| !asks(cx));
    press("apply-0", &mut cx);
    wait_shown(&mut cx, "applied-0");
    let host = cx.update(|_, cx| Backend::global(cx).host());
    assert_eq!(host.launcher().list().unwrap().instances.len(), 1);

    cx.update(|_, cx| launcher::show(LauncherAccess::Shown, cx));
    wait_shown(&mut cx, "play-pack-0");
    assert!(is_shown("play-pack-1", &mut cx));
}

#[gpui::test]
fn an_unreadable_modpack_is_applied_and_put_away_but_not_played(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), cx);
    let manifest = dir.path().join("mc/modpacks/Pack/modConfigV2.json");
    std::fs::write(manifest, "{").unwrap();
    let packs = cx.update(|_, cx| {
        LocalPacks::changed(cx);
        LocalPacks::global(cx)
    });
    wait_for(&mut cx, "the broken one", |cx| {
        packs.read_with(cx, |packs, _| {
            packs.named("Pack").unwrap().manifest_error.is_some()
        })
    });
    wait_shown(&mut cx, "play-pack-0");
    press("play-pack-0", &mut cx);
    assert!(!asks(&mut cx) && running(&mut cx).is_empty());

    go("where-0", "place-minecraft", &mut cx);
    wait_shown(&mut cx, "applied-0");
    press("where-0", &mut cx);
    wait_shown(&mut cx, "place-minecraft");
    assert!(!is_shown("place-prism-survival", &mut cx));
    press("place-minecraft", &mut cx);
    wait_shown(&mut cx, "apply-0");
}

#[gpui::test]
fn modpacks_that_cant_be_read_again_stay_with_their_buttons(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), cx);
    cx.update(|_, cx| {
        let failed = Err(anyhow::anyhow!("no folder"));
        LocalPacks::global(cx).update(cx, |packs, cx| packs.found(failed, cx));
    });
    wait_shown(&mut cx, "packs-failed");
    assert!(is_shown("play-pack-0", &mut cx) && is_shown("play-pack-1", &mut cx));
    wait_for(&mut cx, "the host", crate::test_app::has_answers);
    let retry = cx.debug_bounds("retry").unwrap().center();
    // At once with the press, as any other read would do it too.
    cx.update(|_, cx| LocalPacks::global(cx).update(cx, |packs, _| packs.stop_making_up()));
    crate::test_app::press_at(retry, &mut cx);
    wait_for(&mut cx, "the modpacks", |cx| !is_shown("packs-failed", cx));
    assert!(is_shown("play-pack-0", &mut cx));
}

#[gpui::test]
fn what_was_used_last_is_on_top_and_a_search_looks_everywhere(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), cx);
    make("Plain", &mut cx);
    assert!(!is_shown("on-top", &mut cx), "nothing was used yet");
    go("where-2", "place-minecraft", &mut cx);
    wait_shown(&mut cx, "on-top");
    let top = |name, cx: &mut VisualTestContext| cx.debug_bounds(name).expect(name).top();
    assert!(top("on-top", &mut cx) < top("pack-1", &mut cx));

    page.update_in(&mut cx, |page, window, cx| {
        window.activate_window();
        page.focus_search(window, cx);
    });
    for (typed, found) in [
        ("zeta", vec!["pack-0"]),
        ("plain", vec!["entry-2"]),
        ("1.21.1", vec!["pack-0", "pack-1", "entry-2"]),
        ("nothing", vec!["no-match"]),
        ("", vec!["on-top", "pack-1", "entry-2"]),
    ] {
        cx.simulate_keystrokes("secondary-a backspace");
        cx.simulate_input(typed);
        cx.run_until_parked();
        let parts = ["on-top", "pack-0", "pack-1", "entry-2", "no-match"];
        let shown = parts.into_iter().filter(|part| is_shown(part, &mut cx));
        assert_eq!(shown.collect::<Vec<_>>(), found, "{typed:?}");
    }
}

#[gpui::test]
fn an_open_page_stays_as_its_modpack_is_renamed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), cx);
    play_with_plain("Pack", &mut cx);
    wait_for(&mut cx, "the worlds", |cx| !is_shown("entry-1", cx));
    press("pack-0", &mut cx);
    at_rest(&mut cx);
    wait_shown(&mut cx, "tabGameSettings");
    press("tabWorlds", &mut cx);
    let title = |cx: &mut VisualTestContext| page.read_with(cx, |page, cx| page.title(cx));
    let rename = Op::Update {
        from: "Pack".into(),
        to: form::NewModpack::parse("Other", "1.21.1", Some(ModLoader::Fabric), false).unwrap(),
    };
    cx.update(|_, cx| InFlight::start(rename, cx));
    wait_for(&mut cx, "the new name", |cx| {
        assert!(title(cx).is_some(), "it stays open");
        title(cx) == Some("Other".into())
    });
    wait_for(&mut cx, "its worlds", |cx| {
        is_shown("tabGameSettings", cx) && is_shown("worlds", cx)
    });
}

#[gpui::test]
fn the_large_card_opens_the_mods_and_its_menu_how_the_game_starts(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), cx);
    go("where-0", "place-minecraft", &mut cx);
    wait_shown(&mut cx, "applied-0");
    play_with_plain("Pack", &mut cx);
    wait_shown(&mut cx, "see-details");
    at_rest(&mut cx);
    press("see-details", &mut cx);
    at_rest(&mut cx);
    wait_shown(&mut cx, "tabMods");
    assert_eq!(
        page.read_with(&cx, |page, cx| page.title(cx)),
        Some("Pack".into())
    );
    assert!(!is_shown("no-worlds", &mut cx) && !is_shown("follow-java", &mut cx));

    press("back", &mut cx);
    at_rest(&mut cx);
    press("more-0", &mut cx);
    at_rest(&mut cx);
    press("menu-game-settings", &mut cx);
    at_rest(&mut cx);
    wait_shown(&mut cx, "follow-java");
}

#[gpui::test]
fn another_tab_closes_the_uploads(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), cx);
    let mut pack = (*local("Pack", None)).clone();
    pack.mods = vec![online("sodium")];
    show_local(vec![pack], &mut cx);
    press("pack-0", &mut cx);
    at_rest(&mut cx);
    assert!(is_shown("mod-sodium", &mut cx));
    page.update(&mut cx, |page, cx| {
        let mods = page.view.mods(cx).unwrap();
        mods.update(cx, |mods, cx| mods.open_uploads(cx));
    });
    at_rest(&mut cx);
    assert!(!is_shown("mod-sodium", &mut cx));
    press("tabWorlds", &mut cx);
    press("tabMods", &mut cx);
    at_rest(&mut cx);
    assert!(is_shown("mod-sodium", &mut cx));
}

#[gpui::test]
fn an_exported_modpack_is_imported_under_a_free_name(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_packs(dir.path());
    std::fs::write(dir.path().join("mc/modpacks/Pack/own.jar"), "own").unwrap();
    let (_, mut cx) = open_showing(&["launcher"], dir.path(), cx, |window, cx| {
        QuadrantApp::new(Route::Modpacks, window, cx)
    });
    wait_shown(&mut cx, "where-1");
    pick("more-0", "menu-export", &mut cx);
    press("format-Quadrant", &mut cx);
    press("confirm", &mut cx);
    let file = dir.path().join("out.zip");
    cx.simulate_new_path_selection(|_| Some(file.clone()));
    wait_for(&mut cx, "the export", |cx| {
        file.exists() && running(cx).is_empty()
    });

    let choose = |file: PathBuf, cx: &mut VisualTestContext| {
        press("create", cx);
        press("new-import", cx);
        cx.simulate_path_prompt_response(|_| Some(vec![file]));
        cx.run_until_parked();
    };
    let other = dir.path().join("other.zip");
    std::fs::write(&other, "no archive").unwrap();
    choose(other, &mut cx);
    let refusal = crate::i18n::t("filesUnknown");
    wait_for(&mut cx, "the refusal", |cx| {
        told(cx).starts_with(refusal.as_ref())
    });
    assert!(!asks(&mut cx));

    choose(file, &mut cx);
    wait_for(&mut cx, "the question", asks);
    assert!(is_shown("import-unlisted", &mut cx));
    press("confirm", &mut cx);
    let imported = dir.path().join("mc/modpacks/Pack 2/own.jar");
    wait_for(&mut cx, "the import", |_| imported.exists());
    wait_for(&mut cx, "its mods", |cx| {
        at_rest(cx);
        is_shown("entry-header", cx)
    });
    assert!(!asks(&mut cx));
}

#[cfg(target_os = "linux")]
#[test]
fn the_buttons_of_an_entry_stay_on_its_card() {
    crate::test_app::at_every_size(|locale, width| {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = crate::test_app::with_real_text();
        let (_, mut cx) = open(dir.path(), &mut cx);
        cx.simulate_resize(size(width, px(1500.)));
        make("Minecraft with a name that is rather long", &mut cx);
        let long = "Better Minecraft Plus Extended";
        write_pack(dir.path(), long);
        play_with_plain(long, &mut cx);
        let long = applied(long);
        show_local(vec![long, (*local("Other", None)).clone()], &mut cx);
        wait_shown(&mut cx, "see-details");
        for (card, buttons) in [
            (
                "on-top",
                vec!["play-pack-0", "where-0", "see-details", "more-0"],
            ),
            ("entry-1", vec!["play-pack-1", "where-1", "more-1"]),
            ("pack-2", vec!["play-pack-2", "where-2", "more-2"]),
        ] {
            let card = cx.debug_bounds(card).expect(card);
            assert!(card.right() <= width, "{locale:?}: {card:?}");
            for button in buttons {
                let at = cx.debug_bounds(button).expect(button);
                assert!(
                    card.left() <= at.left() && at.right() <= card.right(),
                    "{locale:?} {width}: {button} {at:?} leaves {card:?}"
                );
            }
        }
    });
}
