use std::path::Path;

use gpui::{Entity, TestAppContext, VisualTestContext};
use httpmock::Method::GET;
use quadrant_core::{
    models::{InstalledMod, ModSource, ModType},
    providers::Project,
};
use serde_json::json;

use super::super::SearchPage;
use crate::{
    favorites::FavoriteStore,
    i18n::{t, t_with},
    local_packs::LocalPacks,
    snackbar,
    test_app::{self, click, wait_for},
};

fn project(id: &str, name: &str, mod_type: ModType) -> Project {
    Project::from(&InstalledMod {
        name: name.into(),
        slug: id.to_lowercase(),
        mod_type: mod_type.into(),
        ..InstalledMod::minimal(id.into(), ModSource::Modrinth, String::new())
    })
}

/// Search with Lamps and Ropes, which are mods, and the modpack Journey as
/// favorites, and the modpack Alpha on this computer.
fn open(dir: &Path, cx: &mut TestAppContext) -> (Entity<SearchPage>, VisualTestContext) {
    let pack = dir.join("mc/modpacks/Alpha");
    std::fs::create_dir_all(&pack).unwrap();
    let manifest = json!({
        "name": "Alpha", "version": "1.21.1", "modLoader": "Fabric", "modConfigVersion": "2",
        "mods": [],
    });
    std::fs::write(pack.join("modConfigV2.json"), manifest.to_string()).unwrap();
    let (page, mut cx) = test_app::open(dir, cx, SearchPage::new);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(800.)));
    cx.update(|_, cx| {
        LocalPacks::changed(cx);
        for project in [
            project("LAMPSFAV", "Lamps", ModType::Mod),
            project("ROPESFAV", "Ropes", ModType::Mod),
            project("JOURNEYFAV", "Journey", ModType::Modpack),
        ] {
            FavoriteStore::toggle(&[project.into()], cx);
        }
    });
    (page, cx)
}

fn shows(part: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.run_until_parked();
    cx.debug_bounds(part).is_some()
}

#[gpui::test]
fn the_heart_of_a_favorite_takes_it_out_and_undo_brings_it_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), cx);
    let cx = &mut cx;
    click(cx, "open-favorites");
    wait_for(cx, "the favorites", |cx| shows("mod-LAMPSFAV", cx));
    assert!(shows("mod-JOURNEYFAV", cx));

    // Every kind, modpacks, mods.
    click(cx, "kind-1");
    assert!(shows("mod-JOURNEYFAV", cx) && !shows("mod-LAMPSFAV", cx));
    click(cx, "kind-2");
    assert!(!shows("mod-JOURNEYFAV", cx) && shows("mod-LAMPSFAV", cx));

    click(cx, "heart-LAMPSFAV");
    wait_for(cx, "it to go", |cx| !shows("mod-LAMPSFAV", cx));
    let said = cx.update(|_, cx| snackbar::text(cx));
    assert_eq!(said, Some(t_with("favoriteRemoved", &[("name", "Lamps")])));
    #[cfg(unix)]
    {
        cx.update(|window, cx| snackbar::press("undo", window, cx));
        wait_for(cx, "it to come back", |cx| shows("mod-LAMPSFAV", cx));
    }

    assert!(page.update(cx, |page, cx| page.back(cx)));
    assert!(!shows("favorites", cx) && shows("open-favorites", cx));
}

#[gpui::test]
fn what_a_modpack_cant_have_is_said_before_several_are_added(cx: &mut TestAppContext) {
    let server = test_app::stand_in();
    server.mock(|when, then| {
        when.method(GET).path("/v2/project/LAMPSFAV");
        then.json_body(json!({
            "id": "LAMPSFAV", "project_type": "mod", "slug": "lampsfav", "title": "Lamps",
            "status": "approved",
        }));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v2/project/LAMPSFAV/version");
        then.json_body(json!([{
            "id": "LAMPSFILE", "project_id": "LAMPSFAV", "name": "1.0",
            "version_number": "1.0", "version_type": "release",
            "game_versions": ["1.21.1"], "loaders": ["fabric"], "dependencies": [],
            "date_published": "2026-01-01T00:00:00Z",
            "files": [{
                "hashes": { "sha1": "0".repeat(40), "sha512": "0".repeat(128) },
                "url": "https://cdn.modrinth.com/data/LAMPSFAV/versions/LAMPSFILE/lamps.jar",
                "filename": "lamps.jar", "primary": true, "size": 3,
            }],
        }]));
    });
    server.mock(|when, then| {
        when.method(GET).path("/v2/project/ROPESFAV/version");
        then.json_body(json!([]));
    });
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), cx);
    let cx = &mut cx;
    wait_for(cx, "the modpack", |cx| {
        cx.update(|_, cx| LocalPacks::global(cx).read(cx).named("Alpha").is_some())
    });
    page.update(cx, |page, cx| page.favorites_into("Alpha".into(), cx));
    wait_for(cx, "the favorites", |cx| shows("choose-LAMPSFAV", cx));
    assert!(!shows("mod-JOURNEYFAV", cx), "a modpack goes into none");

    click(cx, "choose-ROPESFAV");
    click(cx, "add-chosen");
    wait_for(cx, "the answer", |cx| shows("several-outcome", cx));
    let form = |cx: &mut VisualTestContext| {
        use gpui_component::WindowExt as _;
        cx.update(|window, cx| window.has_active_dialog(cx))
    };
    // There is nothing to add, so it can't be confirmed.
    assert!(shows("dialog-notes", cx));
    click(cx, "confirm");
    assert!(form(cx));
    click(cx, "cancel");

    click(cx, "choose-LAMPSFAV");
    click(cx, "add-chosen");
    wait_for(cx, "the answer", |cx| shows("several-outcome", cx));
    assert!(shows("dialog-notes", cx), "Ropes has no version for it");
    click(cx, "cancel");

    click(cx, "choose-ROPESFAV");
    click(cx, "add-chosen");
    wait_for(cx, "the answer", |cx| shows("several-outcome", cx));
    assert!(!shows("dialog-notes", cx));
    click(cx, "cancel");
    click(cx, "stop-choosing");
    assert!(shows("heart-LAMPSFAV", cx));
}

#[gpui::test]
fn without_a_modpack_to_add_to_it_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), cx);
    let cx = &mut cx;
    test_app::show_local(Vec::new(), cx);
    click(cx, "open-favorites");
    click(cx, "choose-favorites");
    click(cx, "select-all");
    click(cx, "add-chosen");
    let said = cx.update(|_, cx| snackbar::text(cx));
    assert_eq!(said, Some(t("severalNoModpack")));
}
