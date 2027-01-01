//! The server of a modpack on its page and in what is shared.

use std::path::Path;

use gpui::{TestAppContext, VisualTestContext, px, size};
use quadrant_core::models::PackServer;

use super::*;
use crate::{
    ops::Ended,
    test_app::{self, at_rest, click, open_showing, press_keys, wait_for},
};

/// The page of "Pack", which is for `server`.
fn open(
    server: Option<&PackServer>,
    dir: &Path,
    cx: &mut TestAppContext,
) -> (Entity<ModpacksPage>, VisualTestContext) {
    let folder = dir.join("mc/modpacks/Pack");
    std::fs::create_dir_all(&folder).unwrap();
    let mut manifest = serde_json::json!({
        "modConfigVersion": "2", "quadrantVersion": "", "name": "Pack",
        "version": "1.21.1", "modLoader": "Fabric", "mods": [],
    });
    if let Some(server) = server {
        manifest["server"] = serde_json::to_value(server).unwrap();
    }
    std::fs::write(folder.join("modConfigV2.json"), manifest.to_string()).unwrap();
    let (page, mut cx) = open_showing(&["launcher"], dir, cx, ModpacksPage::new);
    cx.simulate_resize(size(px(1082.), px(1000.)));
    cx.update(|window, _| window.activate_window());
    wait_shown("pack-0", &mut cx);
    (page, cx)
}

fn friends() -> PackServer {
    PackServer::new("Friends", "play.example.net:25570").unwrap()
}

fn shows(part: &'static str, cx: &mut VisualTestContext) -> bool {
    at_rest(cx);
    cx.debug_bounds(part).is_some()
}

#[track_caller]
fn wait_shown(part: &'static str, cx: &mut VisualTestContext) {
    wait_for(cx, part, |cx| cx.debug_bounds(part).is_some());
}

/// The server that the modpack has on disk.
fn saved(dir: &Path) -> Option<PackServer> {
    let manifest = std::fs::read(dir.join("mc/modpacks/Pack/modConfigV2.json")).unwrap();
    let manifest: InstalledModpack = serde_json::from_slice(&manifest).unwrap();
    manifest.server
}

fn type_into(field: &'static str, text: &str, cx: &mut VisualTestContext) {
    click(cx, field);
    press_keys("secondary-a", cx);
    cx.simulate_input(text);
}

#[gpui::test]
fn a_modpack_gets_a_server_and_loses_it(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(None, dir.path(), cx);
    click(&mut cx, "more-0");
    click(&mut cx, "menu-server");
    type_into("server-name", "Friends", &mut cx);
    type_into("server-address", "not an address", &mut cx);
    press_keys("enter", &mut cx);
    assert!(
        shows("server-address", &mut cx),
        "it can't be saved like this"
    );
    type_into("server-address", "play.example.net:25570", &mut cx);
    press_keys("enter", &mut cx);
    wait_for(&mut cx, "the server", |_| {
        saved(dir.path()) == Some(friends())
    });

    at_rest(&mut cx);
    press("pack-0", &mut cx);
    at_rest(&mut cx);
    wait_shown("pack-server", &mut cx);

    click(&mut cx, "tabManage");
    click(&mut cx, "manage-server");
    click(&mut cx, "remove-pack-server");
    wait_for(&mut cx, "no server", |_| saved(dir.path()).is_none());
    wait_for(&mut cx, "the page without it", |cx| {
        cx.debug_bounds("pack-server").is_none()
    });
}

/// What the page shared after the dialog, once it has ended.
fn shared(cx: &mut VisualTestContext) -> Option<(String, bool)> {
    let heard = Rc::new(std::cell::RefCell::new(None));
    let hear = heard.clone();
    cx.update(|_, cx| {
        let ops = InFlight::<Op>::global(cx);
        cx.subscribe(&ops, move |_, ended: &Ended<Op>, _| {
            if let Op::Share { name, with_server } = &ended.op {
                *hear.borrow_mut() = Some((name.clone(), *with_server));
            }
        })
        .detach();
    });
    click(cx, "confirm");
    wait_for(cx, "the end of it", |_| heard.borrow().is_some());
    heard.take()
}

#[gpui::test]
fn sharing_asks_whether_the_server_goes_along(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(Some(&friends()), dir.path(), cx);
    let share = |cx: &mut VisualTestContext| {
        click(cx, "more-0");
        click(cx, "menu-share");
        wait_shown("share-server", cx);
    };
    share(&mut cx);
    assert!(running(&mut cx).is_empty(), "nothing is shared yet");
    assert_eq!(shared(&mut cx), Some(("Pack".into(), true)));

    share(&mut cx);
    click(&mut cx, "share-server");
    assert_eq!(shared(&mut cx), Some(("Pack".into(), false)));
}

#[gpui::test]
fn a_shared_modpack_says_which_server_it_is_for(cx: &mut TestAppContext) {
    for is_shown in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let features: &[&str] = if is_shown { &["launcher"] } else { &[] };
        let (_, mut cx) = test_app::open_showing(features, dir.path(), cx, |window, cx| {
            let modpack = InstalledModpack {
                mod_config_version: "2".into(),
                quadrant_version: String::new(),
                name: "Theirs".into(),
                version: "1.21.1".into(),
                mod_loader: ModLoader::Fabric,
                mods: Vec::new(),
                server: Some(friends()),
            };
            let origin = details::Origin::Share("1234567".into());
            let installer = cx.new(Installer::new);
            details::SharedPack::new(modpack, origin, None, installer, window, cx)
        });
        cx.simulate_resize(size(px(1082.), px(900.)));
        assert_eq!(shows("received-server", &mut cx), is_shown);
    }
}
