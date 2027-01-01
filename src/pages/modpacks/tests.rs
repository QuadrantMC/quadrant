//! The page as a user has it: what its buttons, dialogs and keys do.

use std::rc::Rc;

use gpui_component::WindowExt as _;
use quadrant_core::{
    account::{
        id::AccountInfo,
        quadrant_sync::{ModpackOwner, SyncedModpack},
    },
    models::{InstalledMod, InstalledModpack, ModLoader, ModSource, SyncInfo},
};

use super::{review::Review, *};
use crate::{
    minecraft_versions::MinecraftVersions, mod_catalog::ModCatalog, session::Session,
    test_app::show_local,
};

mod arranged;
#[cfg(feature = "launcher")]
mod server;
#[cfg(feature = "launcher")]
mod shown;

pub fn cloud(name: &str, id: &str, last_synced: i64) -> SyncedModpack {
    SyncedModpack {
        name: name.into(),
        minecraft_version: "1.20.1".into(),
        mod_loader: ModLoader::Forge,
        mods: r#"[{"id":"jei","source":"ModSource.modRinth","downloadUrl":"https://x/jei.jar"}]"#
            .into(),
        owners: vec![
            ModpackOwner {
                username: "alex".into(),
                admin: true,
            },
            ModpackOwner {
                username: "sam".into(),
                admin: false,
            },
        ],
        last_synced,
        modpack_id: id.into(),
    }
}

/// The account that may kick from [`cloud`]'s packs.
pub fn account() -> AccountInfo {
    AccountInfo {
        id: String::new(),
        name: String::new(),
        email: String::new(),
        quadrant_sync_limit: 1,
        quadrant_share_limit: 1,
        login: "alex".into(),
        notifications: Vec::new(),
        can_upload_mods: false,
        features: Vec::new(),
    }
}

/// The op that deletes the modpack `name`.
pub fn delete(name: &str) -> Op {
    Op::Delete(name.into())
}

fn local(name: &str, id: Option<&str>) -> Arc<LocalModpack> {
    Arc::new(LocalModpack {
        name: name.into(),
        version: "1.21.1".into(),
        mod_loader: ModLoader::Fabric,
        mods: Vec::new(),
        unknown_mods: false,
        unlisted: Vec::new(),
        is_applied: false,
        last_synced: 0,
        modpack_id: id.map(Into::into),
        manifest_error: None,
        mod_states: Vec::new(),
        server: None,
        notes: Default::default(),
    })
}

/// Presses Download on a pack `name` with `mods`, which is the cloud
/// pack `sync` or a share, with a local "Pack" that tracks `mine.jar`
/// and is synced as `linked` says.
fn press_download(
    name: &str,
    mods: Vec<InstalledMod>,
    linked: Option<SyncInfo>,
    sync: Option<&str>,
    dir: &std::path::Path,
    cx: &mut gpui::TestAppContext,
) -> (Entity<ModpacksPage>, gpui::VisualTestContext) {
    let folder = dir.join("mc/modpacks/Pack");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("mine.jar"), b"mine").unwrap();
    let shared = |name: &str, mods| InstalledModpack {
        mod_config_version: "2".into(),
        quadrant_version: String::new(),
        name: name.into(),
        version: "1.21.1".into(),
        mod_loader: ModLoader::Fabric,
        mods,
        server: None,
    };
    let mine = InstalledMod {
        // An unnamed mod is looked up at its provider.
        name: "Mine".into(),
        ..InstalledMod::minimal(
            "mine".into(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/data/mine/versions/1/mine.jar".into(),
        )
    };
    let manifest = serde_json::to_string(&shared("Pack", vec![mine])).unwrap();
    std::fs::write(folder.join("modConfigV2.json"), manifest).unwrap();
    if let Some(linked) = linked {
        let sync = serde_json::to_string(&linked).unwrap();
        std::fs::write(folder.join("quadrantSync.json"), sync).unwrap();
    }
    let (page, mut cx) = crate::test_app::open(dir, cx, ModpacksPage::new);
    let modpack = shared(name, mods);
    let link = sync.map(|id| cloud(name, id, 1).link());
    cx.update(|window, cx| {
        page.update(cx, |page, cx| {
            page.installer.update(cx, |installer, cx| {
                installer.install(Rc::new(modpack), name.into(), link, window, cx)
            })
        })
    });
    (page, cx)
}

/// Synced with the cloud pack "cloud", when it held `contents`.
fn linked(contents: Option<&str>) -> Option<SyncInfo> {
    Some(SyncInfo {
        last_synced: 1,
        modpack_id: Some("cloud".into()),
        contents: contents.map(Into::into),
    })
}

fn running_in(cx: &mut App) -> Vec<String> {
    let ops = InFlight::<Op>::global(cx);
    ops.read(cx).iter().map(|op| format!("{op:?}")).collect()
}

fn running(cx: &mut gpui::VisualTestContext) -> Vec<String> {
    cx.update(|_, cx| running_in(cx))
}

fn asks(cx: &mut gpui::VisualTestContext) -> bool {
    cx.update(|window, cx| window.has_active_dialog(cx))
}

#[gpui::test]
fn a_share_never_replaces_a_local_pack_unasked(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mine = dir.path().join("mc/modpacks/Pack/mine.jar");
    let (_, mut cx) = press_download("Pack", Vec::new(), None, None, dir.path(), cx);
    crate::test_app::wait_for(&mut cx, "an answer", |cx| asks(cx) || !mine.exists());
    assert!(mine.exists(), "the local pack lost its mod unasked");
    assert!(running(&mut cx).is_empty());
}

#[gpui::test]
fn a_pack_with_a_free_name_installs_at_once(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = press_download("Other", Vec::new(), None, None, dir.path(), cx);
    let installed = dir.path().join("mc/modpacks/Other/modConfigV2.json");
    crate::test_app::wait_for(&mut cx, "the install", |_| installed.exists());
    assert!(!asks(&mut cx));
}

#[gpui::test]
fn the_accounts_own_cloud_copy_installs_at_once(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = press_download(
        "Pack",
        Vec::new(),
        linked(None),
        Some("cloud"),
        dir.path(),
        cx,
    );
    let mine = dir.path().join("mc/modpacks/Pack/mine.jar");
    crate::test_app::wait_for(&mut cx, "the install", |_| !mine.exists());
    assert!(!asks(&mut cx));
}

#[gpui::test]
fn a_cloud_copy_never_replaces_unsynced_changes_unasked(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mine = dir.path().join("mc/modpacks/Pack/mine.jar");
    let changed = linked(Some("what it held before"));
    let (_, mut cx) = press_download("Pack", Vec::new(), changed, Some("cloud"), dir.path(), cx);
    crate::test_app::wait_for(&mut cx, "an answer", |cx| asks(cx) || !mine.exists());
    assert!(mine.exists(), "the local pack lost its mod unasked");
}

/// An open page that shows the local modpack "Pack", with the cloud pack
/// `synced` beside it when there is one.
fn open_list(
    synced: Option<SyncedModpack>,
    dir: &std::path::Path,
    cx: &mut gpui::TestAppContext,
) -> (Entity<ModpacksPage>, gpui::VisualTestContext) {
    let folder = dir.join("mc/modpacks/Pack");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("modConfigV2.json"),
        r#"{"modConfigVersion":"2","name":"Pack","version":"1.21.1","modLoader":"Fabric","mods":[]}"#,
    )
    .unwrap();
    let (page, mut cx) = crate::test_app::open(dir, cx, ModpacksPage::new);
    cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(900.)));
    crate::test_app::wait_for(&mut cx, "the list", |cx| {
        cx.debug_bounds("pack-0").is_some()
    });
    if let Some(synced) = synced {
        cx.update(|_, cx| {
            Session::global(cx).update(cx, |session, cx| session.preview_signed_in(account(), cx));
        });
        cx.run_until_parked();
        show_cloud(&page, synced, &mut cx);
    }
    (page, cx)
}

/// Answers the listing of the account's cloud packs with `synced`.
fn show_cloud(
    page: &Entity<ModpacksPage>,
    synced: SyncedModpack,
    cx: &mut gpui::VisualTestContext,
) {
    let list = page.read_with(cx, |page, cx| page.list.read(cx).cloud.clone());
    list.update(cx, |list, cx| list.preview(vec![synced], cx));
    cx.run_until_parked();
}

#[track_caller]
fn press(button: &'static str, cx: &mut gpui::VisualTestContext) {
    crate::test_app::press(cx, button);
}

/// Presses `entry` in the ⋯ menu of the pack `more` belongs to.
#[track_caller]
fn pick(more: &'static str, entry: &'static str, cx: &mut gpui::VisualTestContext) {
    press(more, cx);
    press(entry, cx);
    crate::test_app::at_rest(cx);
    assert!(cx.debug_bounds(entry).is_none(), "the menu stayed open");
}

#[gpui::test]
fn a_row_and_its_menu_open_the_mods_of_the_modpack(cx: &mut gpui::TestAppContext) {
    for (row, more, name) in [
        ("pack-0", "more-0", "Pack"),
        ("pack-1", "more-1", "Elsewhere"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
        let title = |cx: &gpui::VisualTestContext| page.read_with(cx, |page, cx| page.title(cx));
        press(row, &mut cx);
        assert_eq!(title(&cx), Some(name.into()));
        page.update(&mut cx, |page, cx| page.back(cx));
        crate::test_app::at_rest(&mut cx);
        press(more, &mut cx);
        assert_eq!(title(&cx), None, "a press on a button is none on the row");
        press("menu-details", &mut cx);
        assert_eq!(title(&cx), Some(name.into()));
    }
}

#[gpui::test]
fn a_double_click_presses_nothing_in_the_mods_it_opens(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(None, dir.path(), cx);
    show_local(
        vec![applied("Pack"), (*local("Other", None)).clone()],
        &mut cx,
    );
    crate::test_app::at_rest(&mut cx);
    let title = |cx: &gpui::VisualTestContext| page.read_with(cx, |page, cx| page.title(cx));
    let click = |at: gpui::Point<gpui::Pixels>, count, cx: &mut gpui::VisualTestContext| {
        cx.simulate_event(gpui::MouseDownEvent {
            position: at,
            button: gpui::MouseButton::Left,
            click_count: count,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: at,
            button: gpui::MouseButton::Left,
            click_count: count,
            ..Default::default()
        });
        cx.run_until_parked();
    };
    let card = cx.debug_bounds("applied-pack").unwrap();
    let on_card = card.origin + gpui::point(gpui::px(30.), gpui::px(30.));
    click(on_card, 1, &mut cx);
    assert_eq!(title(&cx), Some("Pack".into()), "the large card is one too");

    // The second press is at what came there.
    page.update(&mut cx, |page, cx| page.back(cx));
    crate::test_app::at_rest(&mut cx);
    let row = cx.debug_bounds("pack-1").unwrap().center();
    click(row, 1, &mut cx);
    assert_eq!(title(&cx), Some("Other".into()));
    crate::test_app::at_rest(&mut cx);
    let back = cx.debug_bounds("back").expect("back").center();
    click(back, 2, &mut cx);
    assert_eq!(
        title(&cx),
        Some("Other".into()),
        "the rest of the double click"
    );
    click(back, 1, &mut cx);
    assert_eq!(title(&cx), None);
}

#[gpui::test]
fn a_modpacks_mods_grow_out_of_its_card_and_turn_back_midway(cx: &mut gpui::TestAppContext) {
    use crate::test_app::{at_rest, frame};
    const MS: std::time::Duration = std::time::Duration::from_millis(1);
    for (row, header) in [("pack-0", "pack-header"), ("pack-1", "shared-header")] {
        cx.update(|cx| cx.set_reduce_motion(false));
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
        let cx = &mut cx;
        at_rest(cx);
        let place = |name, cx: &mut gpui::VisualTestContext| cx.debug_bounds(name).expect(name);
        let title = |cx: &gpui::VisualTestContext| page.read_with(cx, |page, cx| page.title(cx));
        let back = |cx: &mut gpui::VisualTestContext| {
            page.update(cx, |page, cx| assert!(page.back(cx)));
            cx.run_until_parked();
        };

        let card = place(row, cx);
        press(row, cx);
        assert_eq!(place(row, cx), card, "it starts as the card");
        assert!(frame(cx, 40 * MS));
        let midway = place(row, cx);
        assert!(midway.size.height > card.size.height, "the card grows");

        // Back at once: it shrinks from where it is, and can be pressed again.
        back(cx);
        assert_eq!(place(row, cx), midway);
        assert!(frame(cx, 20 * MS));
        press(row, cx);
        assert!(title(cx).is_some());
        at_rest(cx);
        assert!(cx.debug_bounds(row).is_none(), "the list is gone");
        assert!(!frame(cx, 40 * MS), "nothing asks for frames");
        back(cx);
        at_rest(cx);
        assert_eq!(cx.debug_bounds(header), None);
        assert_eq!(place(row, cx), card, "it is the card again");

        // It finds its card where that is by now.
        press(row, cx);
        at_rest(cx);
        cx.simulate_resize(gpui::size(gpui::px(700.), gpui::px(900.)));
        at_rest(cx);
        back(cx);
        assert!(frame(cx, 320 * MS));
        let last = place(row, cx);
        at_rest(cx);
        let card = place(row, cx);
        assert!(last != card && (last.origin - card.origin).magnitude() < 20.);

        press(row, cx);
        at_rest(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        back(cx);
        assert_eq!(cx.debug_bounds(header), None);
        assert!(cx.debug_bounds(row).is_some());
    }
}

#[gpui::test]
fn mods_shrink_only_into_a_card_that_is_still_on_screen(cx: &mut gpui::TestAppContext) {
    use crate::test_app::{at_rest, frame};
    const MS: std::time::Duration = std::time::Duration::from_millis(1);
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(None, dir.path(), cx);
    let cx = &mut cx;
    let packs = |names: &[&str]| -> Vec<LocalModpack> {
        let pack = |name: &&str| (*local(name, None)).clone();
        names.iter().map(pack).collect()
    };
    show_local(packs(&["Pack"]), cx);
    at_rest(cx);
    press("pack-0", cx);
    at_rest(cx);
    let rest = cx.debug_bounds("pack-header").unwrap().top();
    // It is far down in the list now.
    let others: Vec<_> = (0..60).map(|n| format!("Other {n}")).collect();
    let mut names: Vec<_> = others.iter().map(String::as_str).collect();
    names.push("Pack");
    show_local(packs(&names), cx);
    page.update(cx, |page, cx| assert!(page.back(cx)));
    cx.run_until_parked();
    assert!(frame(cx, 100 * MS));
    let sunk = cx.debug_bounds("pack-header").unwrap().top() - rest;
    assert!(sunk < gpui::px(9.), "it sinks where it is: {sunk}");
}

#[gpui::test]
fn mods_without_a_card_on_screen_come_up_over_the_list(cx: &mut gpui::TestAppContext) {
    use crate::test_app::{at_rest, frame};
    const MS: std::time::Duration = std::time::Duration::from_millis(1);
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(None, dir.path(), cx);
    at_rest(&mut cx);
    let bar = |cx: &mut gpui::VisualTestContext| cx.debug_bounds("pack-header").unwrap().top();
    page.update_in(&mut cx, |page, window, cx| {
        page.open_details(local("Unlisted", None), window, cx)
    });
    cx.run_until_parked();
    let start = bar(&mut cx);
    assert!(frame(&mut cx, 40 * MS));
    assert!(bar(&mut cx) < start);
    at_rest(&mut cx);
    assert!((start - bar(&mut cx) - gpui::px(8.)).abs() < gpui::px(1.));
}

#[gpui::test]
fn the_applied_modpack_stands_over_the_others(cx: &mut gpui::TestAppContext) {
    const PARTS: [&str; 4] = ["applied-pack", "stop-using", "pack-0", "apply-1"];
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(None, dir.path(), cx);
    assert_eq!(drawn(&PARTS, &mut cx), ["pack-0"]);
    let applied = LocalModpack {
        is_applied: true,
        ..(*local("Applied", None)).clone()
    };
    show_local(vec![(*local("Pack", None)).clone(), applied], &mut cx);
    assert_eq!(
        drawn(&PARTS, &mut cx),
        ["applied-pack", "stop-using", "apply-1"]
    );
    press("see-details", &mut cx);
    let title = page.read_with(&cx, |page, cx| page.title(cx));
    assert_eq!(title, Some("Applied".into()));
}

/// Gives the app on `dir` a Prism Launcher folder with one instance.
fn with_an_instance(dir: &std::path::Path) {
    let prism = dir.join("prism");
    let fabric = r#"{"uid":"net.minecraft","version":"1.21.1"},{"uid":"net.fabricmc.fabric-loader","version":"0.16.5"}"#;
    crate::test_app::write_instance(&prism, "survival", fabric);
    let config = serde_json::json!({ "prismLauncherFolder": prism });
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(dir.join("data/config.json"), config.to_string()).unwrap();
}

#[gpui::test]
fn a_press_that_closes_a_menu_opens_no_modpack(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
    press("more-0", &mut cx);
    assert!(cx.debug_bounds("menu-details").is_some());
    // Beside the name, where the menu isn't over the row.
    let row = cx.debug_bounds("pack-1").unwrap();
    let at = gpui::point(row.left() + gpui::px(30.), row.bottom() - gpui::px(8.));
    let title = |cx: &gpui::VisualTestContext| page.read_with(cx, |page, cx| page.title(cx));
    cx.simulate_click(at, Default::default());
    crate::test_app::at_rest(&mut cx);
    assert!(cx.debug_bounds("menu-details").is_none(), "the menu closed");
    assert_eq!(title(&cx), None);
    cx.simulate_click(at, Default::default());
    cx.run_until_parked();
    assert_eq!(title(&cx), Some("Elsewhere".into()));
}

#[gpui::test]
fn enter_opens_the_row_that_has_the_focus(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(None, dir.path(), cx);
    page.update_in(&mut cx, |page, window, cx| {
        window.activate_window();
        page.focus_search(window, cx);
    });
    // Past the order, New modpack and the ⋯ menu.
    cx.simulate_keystrokes("tab tab tab tab");
    cx.update(press_enter);
    cx.run_until_parked();
    let title = page.read_with(&cx, |page, cx| page.title(cx));
    assert_eq!(title, Some("Pack".into()));
}

/// Presses `button` and returns what runs, before any of it can end.
fn starts(button: &'static str, cx: &mut gpui::VisualTestContext) -> Vec<String> {
    crate::test_app::wait_for(cx, "the host", crate::test_app::has_answers);
    let at = cx.debug_bounds(button).expect(button).center();
    cx.update(|window, cx| {
        click(at, window, cx);
        running_in(cx)
    })
}

/// A press and its release, without anything else happening between them and
/// what is asked next.
fn click(position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut App) {
    let button = gpui::MouseButton::Left;
    let down = gpui::MouseDownEvent {
        position,
        button,
        modifiers: Default::default(),
        click_count: 1,
        first_mouse: false,
    };
    let up = gpui::MouseUpEvent {
        position,
        button,
        modifiers: Default::default(),
        click_count: 1,
    };
    window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
    window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
}

/// Enter, held down and let go of: some elements answer the one, some the other.
fn press_enter(window: &mut Window, cx: &mut App) {
    let keystroke = gpui::Keystroke::parse("enter").unwrap();
    window.dispatch_event(
        gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        }),
        cx,
    );
    window.dispatch_event(
        gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
        cx,
    );
}

fn applied(name: &str) -> LocalModpack {
    LocalModpack {
        is_applied: true,
        ..(*local(name, None)).clone()
    }
}

#[gpui::test]
fn the_applied_modpack_can_be_put_away(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_list(None, dir.path(), cx);
    press("list-menu", &mut cx);
    assert!(cx.debug_bounds("menu-clear").is_some());
    assert_eq!(starts("menu-clear", &mut cx), ["Clear"]);

    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_list(None, dir.path(), &mut cx);
    show_local(vec![applied("Applied")], &mut cx);
    press("list-menu", &mut cx);
    assert!(cx.debug_bounds("menu-reload").is_some());
    assert!(cx.debug_bounds("menu-clear").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(starts("stop-using", &mut cx), ["Clear"]);
}

#[gpui::test]
fn the_minecraft_folder_is_among_the_places_a_modpack_runs(cx: &mut gpui::TestAppContext) {
    for (pack, button, op) in [
        (
            (*local("Pack", None)).clone(),
            "apply-to-0",
            "Apply(\"Pack\")",
        ),
        (applied("Pack"), "change-where", "Clear"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        with_an_instance(dir.path());
        let (_, mut cx) = open_list(None, dir.path(), cx);
        show_local(vec![pack], &mut cx);
        crate::test_app::wait_for(&mut cx, button, |cx| cx.debug_bounds(button).is_some());
        press(button, &mut cx);
        assert_eq!(starts("minecraft-folder", &mut cx), [op]);
    }
}

#[gpui::test]
fn a_menu_changes_the_modpack_as_it_is_now(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_list(Some(cloud("Pack", "one", 1)), dir.path(), cx);
    press("more-0", &mut cx);
    let newer = LocalModpack {
        version: "26.4".into(),
        ..(*local("Pack", Some("one"))).clone()
    };
    show_local(vec![newer], &mut cx);
    let sync = starts("menu-sync", &mut cx);
    assert!(sync[0].starts_with("Sync {"), "{sync:?}");
    assert!(sync[0].contains("version: \"26.4\""), "{sync:?}");
}

#[gpui::test]
fn the_menu_edits_and_exports_a_modpack(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_list(None, dir.path(), cx);
    pick("more-0", "menu-edit", &mut cx);
    assert!(asks(&mut cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    pick("more-0", "menu-history", &mut cx);
    crate::test_app::wait_for(&mut cx, "the history", |cx| {
        cx.debug_bounds("no-history").is_some()
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    pick("more-0", "menu-export", &mut cx);
    assert!(asks(&mut cx));
    press("format-Quadrant", &mut cx);
    press("confirm", &mut cx);
    let to = dir.path().join("out.zip");
    assert!(cx.did_prompt_for_new_path());
    cx.simulate_new_path_selection(|_| Some(to.clone()));
    crate::test_app::wait_for(&mut cx, "the export", |_| to.exists());
}

#[gpui::test]
fn deleting_the_open_sync_pack_goes_back_to_the_list(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
    press("pack-1", &mut cx);
    for (id, title) in [("two", Some("Elsewhere".into())), ("one", None)] {
        cx.update(|_, cx| {
            InFlight::<Op>::global(cx).update(cx, |_, cx| {
                let op = Op::DeleteSynced(id.into());
                cx.emit(Ended {
                    op,
                    result: Ok(Outcome::Done),
                });
            });
        });
        cx.run_until_parked();
        assert_eq!(page.read_with(&cx, |page, cx| page.title(cx)), title);
    }
}

#[cfg(target_os = "linux")]
#[test]
fn the_buttons_stay_on_their_cards() {
    crate::test_app::at_every_size(|locale, width| {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = crate::test_app::with_real_text();
        let name = "Better Minecraft Plus Extended";
        let (_, mut cx) = open_list(Some(cloud("Pack", "one", 100)), dir.path(), &mut cx);
        cx.simulate_resize(gpui::size(width, gpui::px(900.)));
        let synced = LocalModpack {
            last_synced: 1,
            ..(*local("Pack", Some("one"))).clone()
        };
        let unsynced = (*local("Unsynced", None)).clone();
        show_local(vec![applied(name), synced, unsynced], &mut cx);
        for (card, buttons) in [
            (
                "applied-pack",
                vec!["see-details", "first-sync-0", "stop-using", "more-0"],
            ),
            ("pack-1", vec!["newer-copy-1", "apply-1", "more-1"]),
            ("pack-2", vec!["first-sync-2", "apply-2", "more-2"]),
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

#[gpui::test]
fn a_newer_copy_in_quadrant_sync_is_offered(cx: &mut gpui::TestAppContext) {
    const PARTS: [&str; 2] = ["newer-copy-0", "badge-newer"];
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_list(Some(cloud("Pack", "one", 100)), dir.path(), cx);
    for (last_synced, offered) in [
        // It was never synced: the two only share a name.
        (0, false),
        (99_000, true),
        (100_000, false),
        (101_000, false),
    ] {
        let pack = LocalModpack {
            last_synced,
            ..(*local("Pack", Some("one"))).clone()
        };
        show_local(vec![pack], &mut cx);
        let shown = drawn(&PARTS, &mut cx);
        assert_eq!(shown.len(), if offered { 2 } else { 0 }, "{last_synced}");
    }
}

#[gpui::test]
fn a_modpack_shows_how_far_its_download_is(cx: &mut gpui::TestAppContext) {
    use quadrant_core::{
        events::{HostEvent, Progress},
        models::NO_VERSION,
    };
    const PARTS: [&str; 3] = ["downloading", "apply-0", "more-0"];
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(Some(cloud("Pack", "one", 1)), dir.path(), cx);
    let title = |cx: &gpui::VisualTestContext| page.read_with(cx, |page, cx| page.title(cx));
    let whole = LocalModpack {
        last_synced: 1000,
        ..(*local("Pack", Some("one"))).clone()
    };
    let at = |share, cx: &mut gpui::VisualTestContext| {
        let event = HostEvent::ModpackDownloadProgress {
            modpack: "Pack".into(),
            progress: Progress::new(share),
        };
        crate::events::report(event, cx);
        cx.run_until_parked();
    };

    // A pack that is here already keeps its buttons while it is updated.
    show_local(vec![whole.clone()], &mut cx);
    at(0.5, &mut cx);
    assert_eq!(drawn(&PARTS, &mut cx), PARTS);

    // Of a new one there is only the folder yet.
    let folder = LocalModpack {
        version: NO_VERSION.into(),
        mod_loader: ModLoader::Unknown,
        ..(*local("Pack", None)).clone()
    };
    show_local(vec![folder], &mut cx);
    assert_eq!(drawn(&PARTS, &mut cx), ["downloading"]);
    crate::test_app::at_rest(&mut cx);
    let filled = |cx: &mut gpui::VisualTestContext| cx.debug_bounds("filled").unwrap().size.width;
    let half = filled(&mut cx);
    at(0.75, &mut cx);
    crate::test_app::at_rest(&mut cx);
    assert!((filled(&mut cx) / half - 1.5).abs() < 0.01);
    press("pack-0", &mut cx);
    assert_eq!(title(&cx), Some("Pack".into()), "its mods are known");
    page.update(&mut cx, |page, cx| page.back(cx));
    crate::test_app::at_rest(&mut cx);

    show_local(vec![whole], &mut cx);
    at(1., &mut cx);
    assert_eq!(drawn(&PARTS, &mut cx), PARTS[1..]);
}

#[gpui::test]
fn a_modpack_that_isnt_in_quadrant_sync_has_a_sync_button(cx: &mut gpui::TestAppContext) {
    const PARTS: [&str; 2] = ["first-sync-0", "first-sync-1"];
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(None, dir.path(), cx);
    let packs = vec![applied("Applied"), (*local("Pack", None)).clone()];
    show_local(packs.clone(), &mut cx);
    assert!(drawn(&PARTS, &mut cx).is_empty(), "nobody is signed in");

    cx.update(|_, cx| {
        Session::global(cx).update(cx, |session, cx| session.preview_signed_in(account(), cx));
    });
    crate::test_app::wait_for(&mut cx, "the failed listing", |cx| {
        cx.debug_bounds("sync-failed").is_some()
    });
    assert!(drawn(&PARTS, &mut cx).is_empty(), "they may be in Sync");

    show_cloud(&page, cloud("Elsewhere", "one", 1), &mut cx);
    assert_eq!(drawn(&PARTS, &mut cx), PARTS);
    press("more-1", &mut cx);
    assert!(cx.debug_bounds("menu-share").is_some());
    assert!(cx.debug_bounds("menu-sync").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    show_cloud(&page, cloud("Pack", "one", 1), &mut cx);
    assert_eq!(drawn(&PARTS, &mut cx), ["first-sync-0"]);
    let unreadable = LocalModpack {
        manifest_error: Some("expected value".into()),
        ..packs[0].clone()
    };
    show_local(vec![unreadable, packs[1].clone()], &mut cx);
    assert!(drawn(&PARTS, &mut cx).is_empty());
    show_local(packs, &mut cx);
    let sync = starts("first-sync-0", &mut cx);
    assert!(sync[0].starts_with("Sync {"), "{sync:?}");
    assert!(sync[0].ends_with("overwrite: false }"), "{sync:?}");
}

#[gpui::test]
fn a_damaged_pack_says_so_wherever_it_is_shown(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_list(None, dir.path(), cx);
    assert!(cx.debug_bounds("pack-unreadable").is_none());
    for (is_applied, card) in [(false, "pack-0"), (true, "applied-pack")] {
        let damaged = LocalModpack {
            is_applied,
            manifest_error: Some("expected value and more ".repeat(20)),
            ..(*local("Pack", None)).clone()
        };
        show_local(vec![damaged], &mut cx);
        let card = cx.debug_bounds(card).unwrap();
        let note = cx.debug_bounds("pack-unreadable").unwrap();
        assert!(card.contains(&note.bottom_right()), "{note:?} in {card:?}");
        let window = cx.update(|window, _| window.viewport_size());
        assert!(card.right() < window.width, "the words wrap");
    }
}

#[gpui::test]
fn details_say_where_else_their_pack_is(cx: &mut gpui::TestAppContext) {
    const BADGES: [&str; 4] = [
        "badge-applied",
        "badge-local",
        "badge-cloud",
        "badge-synced",
    ];
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
    press("pack-0", &mut cx);
    crate::test_app::at_rest(&mut cx);
    assert_eq!(drawn(&BADGES, &mut cx), ["badge-local"]);
    // They follow the account's packs while they are open.
    show_cloud(&page, cloud("Pack", "two", 1), &mut cx);
    assert_eq!(drawn(&BADGES, &mut cx), ["badge-local", "badge-synced"]);
    show_cloud(&page, cloud("Elsewhere", "one", 1), &mut cx);
    assert_eq!(drawn(&BADGES, &mut cx), ["badge-local"]);
}

#[gpui::test]
fn a_sync_packs_details_say_so(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
    press("pack-1", &mut cx);
    crate::test_app::at_rest(&mut cx);
    let badges = ["badge-local", "badge-cloud", "badge-synced"];
    assert_eq!(drawn(&badges, &mut cx), ["badge-cloud", "badge-synced"]);
}

#[gpui::test]
fn the_search_filters_the_cards_and_knows_a_share_code(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
    page.update_in(&mut cx, |page, window, cx| {
        window.activate_window();
        page.focus_search(window, cx);
    });
    let shown = |cx: &mut gpui::VisualTestContext| {
        [
            "pack-0",
            "pack-1",
            "list-status",
            "no-match",
            "share-banner",
        ]
        .into_iter()
        .filter(|each| cx.debug_bounds(each).is_some())
        .collect::<Vec<_>>()
    };
    for (typed, found) in [
        ("pack", vec!["pack-0"]),
        ("forge", vec!["pack-1"]),
        ("nothing", vec!["list-status", "no-match"]),
        ("1234567", vec!["list-status", "no-match", "share-banner"]),
        ("", vec!["pack-0", "pack-1"]),
    ] {
        cx.simulate_keystrokes("secondary-a backspace");
        cx.simulate_input(typed);
        cx.run_until_parked();
        assert_eq!(shown(&mut cx), found, "{typed:?}");
        assert_eq!(
            cx.debug_bounds("clear-list-search").is_some(),
            !typed.is_empty()
        );
    }

    // Emptied with one press, and ready for the next.
    cx.simulate_input("https://usequadrant.dev/modpack/1234567");
    cx.run_until_parked();
    assert!(shown(&mut cx).contains(&"share-banner"));
    let clear = cx.debug_bounds("clear-list-search").unwrap().center();
    cx.simulate_click(clear, gpui::Modifiers::default());
    cx.run_until_parked();
    assert_eq!(shown(&mut cx), ["pack-0", "pack-1"]);
    cx.simulate_input("forge");
    cx.run_until_parked();
    assert_eq!(shown(&mut cx), ["pack-1"]);
}

#[gpui::test]
fn a_search_finds_no_match_only_among_modpacks(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = crate::test_app::open(dir.path(), cx, ModpacksPage::new);
    page.update_in(&mut cx, |page, window, cx| {
        window.activate_window();
        page.focus_search(window, cx);
    });
    cx.simulate_input("nothing");
    crate::test_app::wait_for(&mut cx, "the list", |cx| {
        cx.debug_bounds("no-modpacks").is_some()
    });
    assert!(cx.debug_bounds("no-match").is_none());
}

#[gpui::test]
fn signing_out_folds_the_sync_panel(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
    press("pack-1", &mut cx);
    assert!(cx.debug_bounds("delete-synced").is_none());
    crate::test_app::at_rest(&mut cx);
    press("sync-panel", &mut cx);
    let from = crate::test_app::comes_in("delete-synced", &mut cx);
    assert!((from - 8.).abs() < 1., "{from}");
    let session = cx.update(|_, cx| Session::global(cx));
    // The test account has no token, so a check finds nobody signed in.
    session.update(&mut cx, |session, cx| session.refresh(cx));
    crate::test_app::wait_for(&mut cx, "the sign-out", |cx| {
        cx.debug_bounds("sync-panel").is_none()
    });
    session.update(&mut cx, |session, cx| {
        session.preview_signed_in(account(), cx)
    });
    cx.run_until_parked();
    show_cloud(&page, cloud("Elsewhere", "one", 1), &mut cx);
    assert!(cx.debug_bounds("sync-panel").is_some());
    assert!(cx.debug_bounds("delete-synced").is_none());
}

#[gpui::test]
fn deleting_a_modpack_asks_first(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let pack = dir.path().join("mc/modpacks/Pack");
    let (_, mut cx) = open_list(None, dir.path(), cx);
    pick("more-0", "menu-delete", &mut cx);
    assert!(asks(&mut cx));
    assert!(running(&mut cx).is_empty());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!asks(&mut cx));
    assert!(running(&mut cx).is_empty());
    assert!(pack.exists());

    pick("more-0", "menu-delete", &mut cx);
    press("confirm", &mut cx);
    crate::test_app::wait_for(&mut cx, "the deletion", |_| !pack.exists());
}

#[gpui::test]
fn deleting_a_synced_pack_and_kicking_a_member_ask_first(cx: &mut gpui::TestAppContext) {
    for (button, op) in [
        ("menu-delete-synced", "DeleteSynced(\"one\")"),
        ("delete-synced", "DeleteSynced(\"one\")"),
        (
            "kick-sam",
            "Kick { modpack_id: \"one\", username: \"sam\" }",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        if button == "menu-delete-synced" {
            let (_, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
            pick("more-1", button, &mut cx);
            assert!(asks(&mut cx), "{button}");
            assert!(running(&mut cx).is_empty());
            continue;
        }
        let (_, mut cx) = open_list(Some(cloud("Pack", "one", 1)), dir.path(), cx);
        press("pack-0", &mut cx);
        crate::test_app::at_rest(&mut cx);
        press("sync-panel", &mut cx);
        press(button, &mut cx);
        assert!(asks(&mut cx), "{button}");
        assert!(running(&mut cx).is_empty());
        assert_eq!(starts("confirm", &mut cx), [op]);
    }
}

#[gpui::test]
fn a_cloud_pack_that_cant_be_read_says_so_and_isnt_offered(cx: &mut gpui::TestAppContext) {
    let unreadable = |name: &str| SyncedModpack {
        mods: r#"[
            {"id":"jei","source":"ModSource.modRinth","downloadUrl":"https://x/jei.jar"},
            {"id":"new","source":"ModSource.future","downloadUrl":"https://x/new.jar"}
        ]"#
        .into(),
        ..cloud(name, "one", 1)
    };
    const OFFERS: [&str; 2] = ["cloud-download", "menu-share"];
    for (synced, more, offered) in [
        (cloud("Pack", "one", 1), "more-0", vec!["menu-share"]),
        (
            cloud("Elsewhere", "one", 1),
            "more-1",
            vec!["cloud-download", "menu-share"],
        ),
        // The local pack can still be shared.
        (unreadable("Pack"), "more-0", vec!["menu-share"]),
        (unreadable("Elsewhere"), "more-1", vec![]),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let name = synced.name.clone();
        let broken = synced.to_installed(&name).is_err();
        let (_, mut cx) = open_list(Some(synced), dir.path(), cx);
        press(more, &mut cx);
        assert_eq!(drawn(&OFFERS, &mut cx), offered, "{name}");
        assert_eq!(cx.debug_bounds("cloud-unreadable").is_some(), broken);
        // Its members can still invite others and delete it.
        let invites = cx.debug_bounds("menu-invite").is_some();
        assert_eq!(invites, name == "Elsewhere");
        let deletes = cx.debug_bounds("menu-delete-synced").is_some();
        assert_eq!(deletes, name == "Elsewhere");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        if name == "Pack" {
            press("pack-0", &mut cx);
            crate::test_app::at_rest(&mut cx);
            press("sync-panel", &mut cx);
            assert_eq!(cx.debug_bounds("cloud-unreadable").is_some(), broken);
            assert_eq!(cx.debug_bounds("force-pull").is_some(), !broken);
            assert!(cx.debug_bounds("delete-synced").is_some());
        }
    }
}

#[gpui::test]
fn a_failed_listing_keeps_the_cloud_packs_and_says_so(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
    assert!(cx.debug_bounds("sync-failed").is_none());
    // The test account has no token, so the host refuses the listing.
    let list = page.read_with(&cx, |page, cx| page.list.read(cx).cloud.clone());
    list.update(&mut cx, |list, cx| list.load(cx));
    crate::test_app::wait_for(&mut cx, "the notice", |cx| {
        cx.debug_bounds("sync-failed").is_some()
    });
    assert!(cx.debug_bounds("cloud-download").is_some());

    list.update(&mut cx, |list, cx| list.preview(Vec::new(), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("cloud-download").is_none());
    assert!(cx.debug_bounds("sync-failed").is_none());
}

#[gpui::test]
fn an_account_that_cant_be_read_keeps_its_cloud_packs(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
    let session = cx.update(|_, cx| Session::global(cx));
    session.update(&mut cx, |session, cx| session.preview_failed(cx));
    crate::test_app::wait_for(&mut cx, "the notice", |cx| {
        cx.debug_bounds("sync-failed").is_some()
    });
    assert!(cx.debug_bounds("cloud-download").is_some());

    // The test account has no token, so a check finds nobody signed in.
    session.update(&mut cx, |session, cx| session.refresh(cx));
    crate::test_app::wait_for(&mut cx, "the sign-out", |cx| {
        cx.debug_bounds("cloud-download").is_none()
    });
    assert!(cx.debug_bounds("sync-failed").is_none());
}

#[gpui::test]
fn pressing_download_twice_asks_once(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = press_download("Pack", Vec::new(), None, None, dir.path(), cx);
    cx.update(|window, cx| {
        page.update(cx, |page, cx| {
            let modpack = InstalledModpack {
                mod_config_version: "2".into(),
                quadrant_version: String::new(),
                name: "Pack".into(),
                version: "1.21.1".into(),
                mod_loader: ModLoader::Fabric,
                mods: Vec::new(),
                server: None,
            };
            page.installer.update(cx, |installer, cx| {
                installer.install(Rc::new(modpack), "Pack".into(), None, window, cx)
            });
        })
    });
    crate::test_app::wait_for(&mut cx, "the question", asks);
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!asks(&mut cx), "a second question was behind the first");
}

/// The page with the shared pack "Alpha" of `mods` open and its search box
/// focused.
fn open_shared(
    mods: Vec<InstalledMod>,
    dir: &std::path::Path,
    cx: &mut gpui::TestAppContext,
) -> (Entity<ModpacksPage>, gpui::VisualTestContext) {
    let (page, mut cx) = crate::test_app::open(dir, cx, ModpacksPage::new);
    cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(900.)));
    let modpack = InstalledModpack {
        mod_config_version: "2".into(),
        quadrant_version: String::new(),
        name: "Alpha".into(),
        version: "1.21.1".into(),
        mod_loader: ModLoader::Fabric,
        mods,
        server: None,
    };
    page.update_in(&mut cx, |page, window, cx| {
        ModCatalog::global(cx).update(cx, |catalog, _| catalog.preview_pending(&modpack));
        page.open_shared(modpack, Origin::Share("1234567".into()), window, cx);
        window.activate_window();
        page.focus_search(window, cx);
    });
    cx.run_until_parked();
    (page, cx)
}

fn drawn(names: &[&'static str], cx: &mut gpui::VisualTestContext) -> Vec<&'static str> {
    let mut names = names.to_vec();
    names.retain(|each| cx.debug_bounds(each).is_some());
    names
}

fn online(id: &str) -> InstalledMod {
    let link = format!("https://example.com/{id}.jar");
    InstalledMod::minimal(id.into(), ModSource::Online, link)
}

#[gpui::test]
fn a_shared_packs_search_box_picks_the_cards(cx: &mut gpui::TestAppContext) {
    const PARTS: [&str; 3] = ["mod-sodium", "mod-iris", "no-matching-mods"];
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open_shared(vec![online("sodium"), online("iris")], dir.path(), cx);
    assert_eq!(drawn(&PARTS, &mut cx), ["mod-sodium", "mod-iris"]);
    for (typed, found) in [("iri", "mod-iris"), ("create", "no-matching-mods")] {
        cx.simulate_keystrokes("secondary-a backspace");
        cx.simulate_input(typed);
        cx.run_until_parked();
        assert_eq!(drawn(&PARTS, &mut cx), [found], "{typed}");
    }
}

/// Until its provider answers, a mod may still turn out to match.
#[gpui::test]
fn a_shared_pack_finds_nothing_only_once_its_providers_answered(cx: &mut gpui::TestAppContext) {
    const PARTS: [&str; 3] = ["loading-mods", "mod-AANobbMI", "no-matching-mods"];
    let dir = tempfile::tempdir().unwrap();
    let link = "https://cdn.modrinth.com/data/AANobbMI/sodium.jar";
    let sodium = InstalledMod::minimal("AANobbMI".into(), ModSource::Modrinth, link.into());
    let (_, mut cx) = open_shared(vec![sodium.clone()], dir.path(), cx);
    assert_eq!(drawn(&PARTS, &mut cx), ["loading-mods", "mod-AANobbMI"]);
    cx.simulate_input("rendering");
    cx.run_until_parked();
    assert_eq!(drawn(&PARTS, &mut cx), ["loading-mods"]);
    for (description, found) in [
        ("A rendering engine", "mod-AANobbMI"),
        ("Something else", "no-matching-mods"),
    ] {
        let mut record = quadrant_core::providers::Project::from(&sodium);
        record.description = description.into();
        cx.update(|_, cx| {
            ModCatalog::global(cx).update(cx, |catalog, cx| catalog.answer(record, cx));
        });
        cx.run_until_parked();
        assert_eq!(drawn(&PARTS, &mut cx), [found], "{description}");
    }
}

fn press_replace(cx: &mut gpui::VisualTestContext) {
    crate::test_app::wait_for(cx, "the question", asks);
    press("confirm", cx);
}

#[gpui::test]
fn a_confirmed_replacement_installs(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mine = dir.path().join("mc/modpacks/Pack/mine.jar");
    let (_, mut cx) = press_download("Pack", Vec::new(), None, None, dir.path(), cx);
    press_replace(&mut cx);
    crate::test_app::wait_for(&mut cx, "the install", |_| !mine.exists());
    assert!(!asks(&mut cx));
}

#[gpui::test]
fn a_confirmed_replacement_still_asks_about_its_mods(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let linked = InstalledMod::minimal(
        "x".into(),
        ModSource::Online,
        "https://example.com/x.jar".into(),
    );
    let (_, mut cx) = press_download("Pack", vec![linked], None, None, dir.path(), cx);
    press_replace(&mut cx);
    assert!(asks(&mut cx), "the review didn't open");
    assert!(running(&mut cx).is_empty());
}

#[gpui::test]
fn leaving_the_view_drops_the_question(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = press_download("Pack", Vec::new(), None, None, dir.path(), cx);
    page.update(&mut cx, |page, cx| page.show(View::List, cx));
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!asks(&mut cx));
}

#[gpui::test]
fn leaving_the_view_keeps_an_install_without_questions(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = press_download("Other", Vec::new(), None, None, dir.path(), cx);
    page.update(&mut cx, |page, cx| page.hidden(cx));
    let installed = dir.path().join("mc/modpacks/Other/modConfigV2.json");
    crate::test_app::wait_for(&mut cx, "the install", |_| installed.exists());
}

#[gpui::test]
fn pressing_again_during_an_install_asks_nothing(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = press_download("Other", Vec::new(), None, None, dir.path(), cx);
    // The running install has made its folder already.
    std::fs::create_dir_all(dir.path().join("mc/modpacks/Other")).unwrap();
    cx.update(|window, cx| {
        page.update(cx, |page, cx| {
            let modpack = InstalledModpack {
                mod_config_version: "2".into(),
                quadrant_version: String::new(),
                name: "Other".into(),
                version: "1.21.1".into(),
                mod_loader: ModLoader::Fabric,
                mods: Vec::new(),
                server: None,
            };
            let op = Op::Install {
                modpack: Box::new(modpack.clone()),
                link: None,
            };
            InFlight::global(cx).update(cx, |ops, cx| ops.preview([op], cx));
            page.installer.update(cx, |installer, cx| {
                installer.install(Rc::new(modpack), "Other".into(), None, window, cx)
            });
        })
    });
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(!asks(&mut cx));
}

type OpenDialog = fn(&mut ModpacksPage, &mut Window, &mut Context<ModpacksPage>);

/// Types `keys` into the dialog `open` shows, presses Enter, and returns
/// what then runs.
fn enter_runs(open: OpenDialog, keys: &str, cx: &mut gpui::TestAppContext) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open_list(None, dir.path(), cx);
    cx.update(|window, cx| {
        window.activate_window();
        page.update(cx, |page, cx| {
            // Once they are read the version is a dropdown, which takes the
            // first Enter.
            MinecraftVersions::refresh(cx).update(cx, |versions, cx| versions.fail(cx));
            open(page, window, cx)
        });
    });
    cx.run_until_parked();
    assert!(asks(&mut cx));
    for key in keys.split_whitespace() {
        if key == "tab" {
            cx.simulate_keystrokes(key);
        } else {
            cx.simulate_input(key);
        }
        cx.run_until_parked();
    }
    // Pressed without parking, so the op is still running.
    cx.update(|window, cx| {
        press_enter(window, cx);
        window.draw(cx).clear(cx);
    });
    let running = running(&mut cx);
    if running
        .first()
        .is_none_or(|op| !op.starts_with("Update {") && !op.starts_with("Create("))
    {
        assert!(!asks(&mut cx), "the dialog stayed open");
    }
    running
}

const INSTALL: OpenDialog = |_, window, cx| {
    let op = Op::Delete("the install".into());
    install::confirm(op, "Pack", Review::default(), window, cx)
};
const SYNC: OpenDialog =
    |page, window, cx| page.confirm_sync_anyway(local("Pack", Some("one")), window, cx);
const INVITE: OpenDialog =
    |_, window, cx| sync_panel::ask_invite(&cloud("Pack", "one", 0), window, cx);
const CREATE: OpenDialog = |_, window, cx| form::create(window, cx);
const EDIT: OpenDialog = |_, window, cx| form::edit(local("Pack", None), window, cx);

#[gpui::test]
fn enter_answers_a_dialog_like_its_first_button(cx: &mut gpui::TestAppContext) {
    assert_eq!(enter_runs(INSTALL, "", cx), ["Delete(\"the install\")"]);
    let sync = enter_runs(SYNC, "", cx);
    assert!(sync[0].starts_with("Sync {"), "{sync:?}");
    assert!(sync[0].ends_with("overwrite: true }"), "{sync:?}");
    assert_eq!(
        enter_runs(INVITE, "bob", cx),
        ["Invite { modpack_id: \"one\", username: \"bob\", admin: false }"]
    );
    let edit = enter_runs(EDIT, "", cx);
    assert!(edit[0].starts_with("Update { from: \"Pack\""), "{edit:?}");
}

#[gpui::test]
fn a_friend_can_be_picked_to_invite(cx: &mut gpui::TestAppContext) {
    use crate::social::{friends::FriendList, samples};

    let dir = tempfile::tempdir().unwrap();
    for features in [&["social"][..], &[]] {
        let (_, mut cx) =
            crate::test_app::open_showing(features, dir.path(), cx, |_, _| gpui::Empty);
        let mut pack = cloud("Pack", "one", 0);
        pack.owners = vec![ModpackOwner {
            username: "sam".into(),
            admin: true,
        }];
        cx.update(|window, cx| {
            FriendList::global(cx).update(cx, |list, cx| list.preview(samples::friends(), cx));
            sync_panel::ask_invite(&pack, window, cx);
        });
        crate::test_app::at_rest(&mut cx);
        if features.is_empty() {
            assert!(cx.debug_bounds("pick-f-dana").is_none());
            continue;
        }
        assert!(
            cx.debug_bounds("pick-f-sam").is_none(),
            "Sam has it already"
        );
        crate::test_app::click(&mut cx, "pick-f-dana");
        cx.update(|window, cx| {
            press_enter(window, cx);
            window.draw(cx).clear(cx);
        });
        assert_eq!(
            running(&mut cx),
            ["Invite { modpack_id: \"one\", username: \"dana\", admin: false }"]
        );
    }
}

#[gpui::test]
fn every_sync_the_cloud_refused_is_asked_about(cx: &mut gpui::TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = crate::test_app::open(dir.path(), cx, ModpacksPage::new);
    cx.update(|_, cx| {
        InFlight::<Op>::global(cx).update(cx, |_, cx| {
            for name in ["Alpha", "Beta"] {
                let op = Op::Sync {
                    modpack: local(name, Some(name)),
                    overwrite: false,
                };
                let result = Ok(super::op::Outcome::OlderThanCloud);
                cx.emit(crate::ops::Ended { op, result });
            }
        });
    });
    for left in [true, false] {
        cx.run_until_parked();
        assert!(asks(&mut cx));
        cx.update(|window, cx| {
            window.close_dialog(cx);
            assert_eq!(window.has_active_dialog(cx), left);
        });
    }
}

#[gpui::test]
fn enter_on_cancel_only_closes_the_dialog(cx: &mut gpui::TestAppContext) {
    for (name, open, stops) in [
        ("install", INSTALL, 1),
        ("sync", SYNC, 1),
        ("invite", INVITE, 2),
        ("create", CREATE, 3),
        ("edit", EDIT, 3),
    ] {
        let keys = vec!["tab"; stops].join(" ");
        let running = enter_runs(open, &keys, cx);
        assert!(running.is_empty(), "{name}: {running:?}");
    }
}
