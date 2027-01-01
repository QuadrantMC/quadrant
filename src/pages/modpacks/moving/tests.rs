use gpui::{TestAppContext, VisualTestContext};
use serde_json::{Value, json};

use super::*;
use crate::{
    pages::ModpacksPage,
    snackbar,
    test_app::{self, click, wait_for},
};

/// The modpack "Alpha 1.21.1" with these entries and a file for each.
fn open_list(
    version: &str,
    mods: Value,
    dir: &std::path::Path,
    cx: &mut TestAppContext,
) -> (Arc<LocalModpack>, VisualTestContext) {
    let folder = dir.join("mc/modpacks/Alpha 1.21.1");
    std::fs::create_dir_all(&folder).unwrap();
    for entry in mods.as_array().unwrap() {
        let url = entry["downloadUrl"].as_str().unwrap();
        std::fs::write(folder.join(url.rsplit('/').next().unwrap()), "jar").unwrap();
    }
    let manifest = json!({
        "modConfigVersion": "2", "name": "Alpha 1.21.1", "version": version,
        "modLoader": "Fabric", "mods": mods,
    });
    std::fs::write(folder.join("modConfigV2.json"), manifest.to_string()).unwrap();
    let (_, mut cx) = test_app::open(dir, cx, ModpacksPage::new);
    cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(900.)));
    cx.update(|_, cx| crate::minecraft_versions::MinecraftVersions::refresh(cx));
    wait_for(&mut cx, "the list", |cx| {
        cx.debug_bounds("pack-0").is_some() && test_app::has_answers(cx)
    });
    let pack = cx.update(|_, cx| {
        let packs = LocalPacks::global(cx);
        packs.read(cx).named("Alpha 1.21.1").cloned()
    });
    (pack.unwrap(), cx)
}

fn entry(name: &str, source: &str) -> Value {
    json!({
        "id": name, "name": name, "source": source, "modType": "ModType.mod",
        "downloadUrl": format!("https://files.example.com/{name}.jar"),
    })
}

fn fabric(minecraft: &str) -> MoveTarget {
    MoveTarget {
        minecraft: minecraft.to_string(),
        loader: ModLoader::Fabric,
    }
}

fn is_open(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| window.has_active_dialog(cx))
}

#[gpui::test]
fn a_modpack_is_moved_from_its_menu(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mods = json!([entry("link", "ModSource.online")]);
    let (pack, mut cx) = open_list("1.21.1", mods, dir.path(), cx);
    click(&mut cx, "more-0");
    click(&mut cx, "menu-move");
    test_app::at_rest(&mut cx);
    assert!(cx.debug_bounds("move-form").is_some());
    assert!(cx.debug_bounds("pack-name").is_none(), "nothing is picked");
    click(&mut cx, "cancel");

    let form = cx.update(|window, cx| open(pack, Some(fabric("1.20.1")), window, cx));
    wait_for(&mut cx, "what there is", |cx| {
        cx.debug_bounds("move-Unknown").is_some()
    });
    let name = form.read_with(&cx, |form, cx| form.name.read(cx).value());
    assert_eq!(name, "Alpha 1.20.1");
    click(&mut cx, "confirm");
    let copy = dir.path().join("mc/modpacks/Alpha 1.20.1");
    wait_for(&mut cx, "the end", |cx| !is_open(cx));
    assert!(copy.join("link.jar.disabled").exists());
    assert!(
        dir.path()
            .join("mc/modpacks/Alpha 1.21.1/link.jar")
            .exists()
    );
    let said = cx.update(|_, cx| snackbar::text(cx)).unwrap();
    assert_eq!(said, "Alpha 1.20.1 was created. 1 without a file is off");
}

#[gpui::test]
fn what_has_no_file_can_be_left_out_and_a_name_stays(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mods = json!([entry("link", "ModSource.online")]);
    let (pack, mut cx) = open_list("1.21.1", mods, dir.path(), cx);
    let form = cx.update(|window, cx| open(pack, None, window, cx));
    let set = |cx: &mut VisualTestContext, version: &'static str| {
        form.update_in(cx, |form, window, cx| {
            let VersionField::Pick(select) = &form.version else {
                panic!("the versions are known");
            };
            select.update(cx, |select, cx| {
                select.set_selected_value(&SharedString::from(version), window, cx);
                cx.notify();
            });
        });
    };
    form.update_in(&mut cx, |form, window, cx| {
        let name = form.name.clone();
        name.update(cx, |name, cx| name.set_value("Mine", window, cx));
    });
    set(&mut cx, "1.20.1");
    click(&mut cx, "move-leave-out");
    let name = form.read_with(&cx, |form, cx| form.name.read(cx).value());
    assert_eq!(name, "Mine");

    set(&mut cx, "1.21.1");
    cx.run_until_parked();
    let ready = form.read_with(&cx, |form, cx| form.ready(cx));
    assert_eq!(ready, Ready::No, "it is for that already");
    set(&mut cx, "1.20.1");
    wait_for(&mut cx, "what there is", |cx| {
        form.read_with(cx, |form, cx| form.ready(cx)) == Ready::Yes
    });
    click(&mut cx, "confirm");
    wait_for(&mut cx, "the end", |cx| !is_open(cx));
    let copy = dir.path().join("mc/modpacks/Mine");
    assert!(copy.join("modConfigV2.json").exists());
    assert!(!copy.join("link.jar").exists() && !copy.join("link.jar.disabled").exists());
}

#[gpui::test]
fn who_didnt_answer_is_asked_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mods = json!([entry("move-later", "ModSource.modRinth")]);
    let (pack, mut cx) = open_list("1.21.1", mods, dir.path(), cx);
    cx.update(|_, cx| {
        let host = Backend::global(cx).host();
        host.set_config_value("curseforge", false.into()).unwrap();
    });
    let server = test_app::stand_in();
    let mut down = server.mock(|when, then| {
        when.path("/v2/project/move-later/version");
        then.status(400);
    });
    cx.update(|window, cx| open(pack, Some(fabric("1.20.1")), window, cx));
    wait_for(&mut cx, "the failure", |cx| {
        cx.debug_bounds("move-again").is_some()
    });
    assert!(cx.debug_bounds("move-Unknown").is_some());
    assert!(cx.debug_bounds("move-NotYet").is_none());
    down.delete();
    let mut none = server.mock(|when, then| {
        when.path("/v2/project/move-later/version");
        then.status(200).json_body(json!([]));
    });
    click(&mut cx, "move-again");
    wait_for(&mut cx, "the answer", |cx| {
        cx.debug_bounds("move-NotYet").is_some()
    });
    assert!(cx.debug_bounds("move-again").is_none());
    none.delete();
}

/// One without a version: whatever the field shows is another one.
#[gpui::test]
fn the_edit_dialog_leads_to_a_copy_with_new_files(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mods = json!([entry("link", "ModSource.online")]);
    let (pack, mut cx) = open_list("-", mods, dir.path(), cx);
    let empty = LocalModpack {
        mods: Vec::new(),
        ..(*pack).clone()
    };
    cx.update(|window, cx| form::edit(Arc::new(empty), window, cx));
    test_app::at_rest(&mut cx);
    assert!(
        cx.debug_bounds("edit-move").is_none(),
        "nothing would break"
    );
    click(&mut cx, "cancel");
    cx.update(|window, cx| form::edit(pack, window, cx));
    click(&mut cx, "edit-move");
    wait_for(&mut cx, "what there is", |cx| {
        cx.debug_bounds("move-Unknown").is_some()
    });
}

/// The window is the smallest one, and there is more than is laid out at once.
#[gpui::test]
fn what_is_to_be_decided_is_in_sight_above_a_long_list(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut mods: Vec<_> = (0..60)
        .map(|row| entry(&format!("link-{row}"), "ModSource.online"))
        .collect();
    mods.push(entry("move-silent", "ModSource.modRinth"));
    let (pack, mut cx) = open_list("1.21.1", mods.into(), dir.path(), cx);
    cx.update(|_, cx| {
        let host = Backend::global(cx).host();
        host.set_config_value("curseforge", false.into()).unwrap();
    });
    cx.simulate_resize(gpui::size(gpui::px(800.), gpui::px(500.)));
    test_app::stand_in().mock(|when, then| {
        when.path("/v2/project/move-silent/version");
        then.status(400);
    });
    let form = cx.update(|window, cx| open(pack, Some(fabric("1.20.1")), window, cx));
    wait_for(&mut cx, "what there is", |cx| {
        cx.debug_bounds("move-again").is_some()
    });
    test_app::at_rest(&mut cx);
    let below = cx.debug_bounds("confirm").unwrap().top();
    for what in ["pack-name", "move-again", "move-off", "move-leave-out"] {
        let bounds = cx.debug_bounds(what).unwrap();
        assert!(
            bounds.bottom() < below,
            "{what} is at {bounds:?}, not above {below}"
        );
    }
    form.update(&mut cx, |form, cx| {
        form.list.state.scroll_to(gpui::ListOffset {
            item_ix: 1,
            offset_in_item: gpui::px(0.),
        });
        cx.notify();
    });
    test_app::at_rest(&mut cx);
    assert!(cx.debug_bounds("move-Unknown").is_some());
}

#[gpui::test]
fn a_modpack_that_changed_meanwhile_is_looked_at_again(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mods = json!([entry("link", "ModSource.online")]);
    let (pack, mut cx) = open_list("1.21.1", mods, dir.path(), cx);
    let form = cx.update(|window, cx| open(pack, Some(fabric("1.20.1")), window, cx));
    wait_for(&mut cx, "what there is", |cx| {
        cx.debug_bounds("move-Unknown").is_some()
    });
    let manifest = dir.path().join("mc/modpacks/Alpha 1.21.1/modConfigV2.json");
    let mut changed: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest).unwrap()).unwrap();
    let more = entry("another", "ModSource.online");
    changed["mods"].as_array_mut().unwrap().push(more);
    std::fs::write(&manifest, changed.to_string()).unwrap();

    click(&mut cx, "confirm");
    wait_for(&mut cx, "the other look", |cx| {
        form.read_with(cx, |form, _| {
            form.plan().is_some_and(|plan| plan.mods.len() == 2)
        })
    });
    assert!(is_open(&mut cx));
    assert!(!dir.path().join("mc/modpacks/Alpha 1.20.1").exists());
    let said = cx.update(|_, cx| snackbar::text(cx)).unwrap();
    assert_eq!(said, t("errorModpackChanged"));
}
