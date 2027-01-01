use std::path::Path;

use gpui::{Entity, TestAppContext, VisualTestContext};
use httpmock::Method::GET;
use quadrant_core::{
    models::{InstalledMod, ModSource, ModType},
    providers::Project,
};
use serde_json::json;

use super::{super::SearchPage, FavoritesView};
use crate::{
    backend::Backend,
    favorites::FavoriteStore,
    i18n::{t, t_count, t_with},
    installs::Chosen,
    local_packs::LocalPacks,
    snackbar,
    test_app::{self, click, press, wait_for},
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
    write_pack(dir, "Alpha", "1.21.1", json!([]));
    let liked = [
        project("LAMPSFAV", "Lamps", ModType::Mod),
        project("ROPESFAV", "Ropes", ModType::Mod),
        project("JOURNEYFAV", "Journey", ModType::Modpack),
    ];
    open_with(&[], liked.into(), dir, cx)
}

fn write_pack(dir: &Path, name: &str, version: &str, mods: serde_json::Value) {
    let pack = dir.join("mc/modpacks").join(name);
    std::fs::create_dir_all(&pack).unwrap();
    let manifest = json!({
        "name": name, "version": version, "modLoader": "Fabric", "modConfigVersion": "2",
        "mods": mods,
    });
    std::fs::write(pack.join("modConfigV2.json"), manifest.to_string()).unwrap();
}

fn open_with(
    features: &[&str],
    liked: Vec<Project>,
    dir: &Path,
    cx: &mut TestAppContext,
) -> (Entity<SearchPage>, VisualTestContext) {
    let (page, mut cx) = test_app::open_showing(features, dir, cx, SearchPage::new);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(800.)));
    cx.update(|_, cx| {
        LocalPacks::changed(cx);
        for project in liked {
            FavoriteStore::toggle(&[project.into()], cx);
        }
    });
    wait_for(&mut cx, "the modpacks", |cx| {
        cx.update(|_, cx| LocalPacks::global(cx).read(cx).listed().next().is_some())
    });
    (page, cx)
}

/// Has the stand-in offer the mod `id` for 1.21.1 and Fabric, which needs
/// `needs`.
fn serve(id: &'static str, needs: &[&str]) {
    let server = test_app::stand_in();
    let jar = format!("/data/{id}/versions/{id}-file/{id}.jar");
    let needs: Vec<_> = needs
        .iter()
        .map(|id| json!({ "project_id": id, "dependency_type": "required" }))
        .collect();
    let version = json!({
        "id": format!("{id}-file"), "project_id": id, "name": "1.0",
        "version_number": "1.0", "version_type": "release",
        "game_versions": ["1.21.1"], "loaders": ["fabric"], "dependencies": needs,
        "date_published": "2026-01-01T00:00:00Z",
        "files": [{
            "hashes": {
                "sha1": "f19a57f67e570fa19754b1d59f4574a511a06423",
                "sha512": concat!(
                    "62c325725324b53798beec048a1c33f38fa7300ba19081ffd9ae6ece8e194423",
                    "3c87dc41b4225341abc8db8a2ddbcef3f2e5b0094a010d4ddb22a2a7a14ad79a",
                ),
            },
            "url": server.url(&jar), "filename": format!("{id}.jar"), "primary": true, "size": 5,
        }],
    });
    server.mock(|when, then| {
        when.method(GET).path(format!("/v2/project/{id}"));
        then.json_body(json!({
            "id": id, "project_type": "mod", "slug": id.to_lowercase(), "title": id,
            "status": "approved",
        }));
    });
    server.mock(|when, then| {
        when.method(GET).path(format!("/v2/project/{id}/version"));
        then.json_body(json!([version]));
    });
    server.mock(|when, then| {
        when.method(GET).path(jar);
        then.body("a jar");
    });
}

fn view(page: &Entity<SearchPage>, cx: &mut VisualTestContext) -> Entity<FavoritesView> {
    page.read_with(cx, |page, _| page.favorites.clone())
}

fn chosen(page: &Entity<SearchPage>, cx: &mut VisualTestContext) -> Option<Chosen> {
    view(page, cx).read_with(cx, |view, _| view.selection.clone())
}

fn names(chosen: Option<Chosen>) -> Vec<String> {
    let chosen = chosen.into_iter().flat_map(|it| it.projects);
    chosen.map(|it| it.id.clone()).collect()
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

#[gpui::test]
fn several_are_added_and_undo_takes_them_out(cx: &mut TestAppContext) {
    serve("BELLSFAV", &[]);
    serve("KITESFAV", &[]);
    let server = test_app::stand_in();
    server.mock(|when, then| {
        when.method(GET).path("/v2/project/OLDFAV/version");
        then.json_body(json!([]));
    });
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path(), "Alpha", "1.21.1", json!([]));
    let liked = [
        ("BELLSFAV", "Bells"),
        ("KITESFAV", "Kites"),
        ("OLDFAV", "Old"),
    ];
    let liked = liked.map(|(id, name)| project(id, name, ModType::Mod));
    let (page, mut cx) = open_with(&[], liked.into(), dir.path(), cx);
    let cx = &mut cx;
    page.update(cx, |page, cx| page.favorites_into("Alpha".into(), cx));
    wait_for(cx, "the favorites", |cx| shows("choose-BELLSFAV", cx));
    click(cx, "select-all");
    click(cx, "add-chosen");
    wait_for(cx, "the answer", |cx| shows("several-outcome", cx));
    assert!(shows("dialog-notes", cx), "one has no version");
    click(cx, "confirm");

    let said = t_count("severalAdded", 2, &[("modpack", "Alpha")]);
    wait_for(cx, "it to say so", |cx| {
        cx.update(|_, cx| snackbar::text(cx)) == Some(said.clone())
    });
    let pack = dir.path().join("mc/modpacks/Alpha");
    let jars = ["BELLSFAV.jar", "KITESFAV.jar"].map(|jar| pack.join(jar));
    assert!(jars.iter().all(|jar| jar.is_file()));
    let listed = || std::fs::read_to_string(pack.join("modConfigV2.json")).unwrap();
    assert!(listed().contains("BELLSFAV") && !listed().contains("OLDFAV"));
    assert!(!shows("choosing-bar", cx), "what was chosen is in it");
    #[cfg(unix)]
    {
        cx.update(|window, cx| snackbar::press("undo", window, cx));
        wait_for(cx, "them to go", |_| !listed().contains("KITESFAV"));
        assert!(!jars.iter().any(|jar| jar.exists()));
    }
}

#[gpui::test]
fn the_end_of_an_addition_leaves_what_was_chosen_since(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), cx);
    let cx = &mut cx;
    click(cx, "open-favorites");
    click(cx, "choose-favorites");
    click(cx, "choose-LAMPSFAV");
    let sent = chosen(&page, cx).unwrap();
    click(cx, "choose-ROPESFAV");
    let view = view(&page, cx);
    view.update(cx, |view, cx| view.added(&sent, cx));
    assert_eq!(names(chosen(&page, cx)), ["ROPESFAV"]);

    // The same one, but for another modpack by now.
    click(cx, "stop-choosing");
    page.update(cx, |page, cx| page.favorites_into("Beta".into(), cx));
    click(cx, "choose-LAMPSFAV");
    view.update(cx, |view, cx| view.added(&sent, cx));
    assert_eq!(names(chosen(&page, cx)), ["LAMPSFAV"]);
    let now = chosen(&page, cx).unwrap();
    view.update(cx, |view, cx| view.added(&now, cx));
    assert!(chosen(&page, cx).is_none());
}

#[gpui::test]
fn select_all_is_about_what_is_shown(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = open(dir.path(), cx);
    let cx = &mut cx;
    click(cx, "open-favorites");
    click(cx, "choose-favorites");
    click(cx, "choose-LAMPSFAV");
    let find = |text: &str, cx: &mut VisualTestContext| {
        let search = view(&page, cx).read_with(cx, |view, _| view.search.clone());
        search.update_in(cx, |search, window, cx| {
            search.set_value(text.to_string(), window, cx)
        });
        cx.run_until_parked();
    };
    find("ropes", cx);
    assert!(!shows("choose-LAMPSFAV", cx));
    click(cx, "select-all");
    assert_eq!(names(chosen(&page, cx)), ["LAMPSFAV", "ROPESFAV"]);
    click(cx, "select-all");
    assert_eq!(names(chosen(&page, cx)), ["LAMPSFAV"]);
    // What is searched for can be seen, and ended.
    click(cx, "clear-find");
    assert!(shows("choose-LAMPSFAV", cx) && shows("choose-ROPESFAV", cx));
}

#[gpui::test]
fn a_modpack_that_cant_have_any_isnt_swapped_for_another(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path(), "Beta", "-", json!([]));
    write_pack(dir.path(), "Broken", "1.21.1", json!("none"));
    let (page, mut cx) = open(dir.path(), cx);
    let cx = &mut cx;
    for target in ["Beta", "Broken", "Gone"] {
        page.update(cx, |page, cx| page.favorites_into(target.into(), cx));
        wait_for(cx, "the favorites", |cx| shows("choose-LAMPSFAV", cx));
        click(cx, "choose-LAMPSFAV");
        click(cx, "add-chosen");
        assert!(shows("several-refused", cx), "{target}");
        press(cx, "confirm");
        assert!(shows("several-refused", cx), "{target}");
        click(cx, "cancel");
        click(cx, "stop-choosing");
    }
}

/// The command line added some since they were read here.
#[gpui::test]
fn one_too_many_isnt_kept_and_it_says_so(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = open(dir.path(), cx);
    let cx = &mut cx;
    click(cx, "open-favorites");
    wait_for(cx, "the favorites", |cx| shows("mod-LAMPSFAV", cx));
    let host = cx.update(|_, cx| Backend::global(cx).host());
    let full: Vec<_> = (0..500)
        .map(|id| {
            json!({
                "source": "ModSource.modRinth", "id": format!("FULL{id}"), "name": "Full", "type": "Mod",
                "added": "2026-01-01T00:00:00Z",
            })
        })
        .collect();
    host.set_config_value("favorites", full.into()).unwrap();
    cx.update(|_, cx| {
        let more = project("MOREFAV", "More", ModType::Mod);
        FavoriteStore::toggle(&[more.into()], cx);
    });
    let said = t("errorTooManyFavorites");
    wait_for(cx, "it to say so", |cx| {
        cx.update(|_, cx| snackbar::text(cx)) == Some(said.clone())
    });
    wait_for(cx, "what there is", |cx| {
        cx.update(|_, cx| FavoriteStore::global(cx).read(cx).all().iter().count()) == 500
    });
}

#[cfg(feature = "launcher")]
#[gpui::test]
fn what_has_to_be_turned_on_waits_for_the_end_of_the_game(cx: &mut TestAppContext) {
    use quadrant_core::events::{HostEvent, InstanceChange, InstanceEvent, PlayingAs, RunningGame};

    serve("GEARSFAV", &["ENGINEFAV"]);
    serve("ENGINEFAV", &[]);
    test_app::stand_in().mock(|when, then| {
        when.method(GET)
            .path("/v2/projects")
            .query_param("ids", r#"["ENGINEFAV"]"#);
        then.json_body(json!([{
            "id": "ENGINEFAV", "project_type": "mod", "slug": "enginefav", "title": "Engine",
            "status": "approved",
        }]));
    });
    let dir = tempfile::tempdir().unwrap();
    let engine = json!([{
        "id": "ENGINEFAV", "source": "ModSource.modRinth", "name": "Engine", "slug": "enginefav",
        "downloadUrl": "https://cdn.modrinth.com/data/ENGINEFAV/versions/old/engine.jar",
    }]);
    write_pack(dir.path(), "Alpha", "1.21.1", engine);
    let pack = dir.path().join("mc/modpacks/Alpha");
    std::fs::write(pack.join("engine.jar.disabled"), "old").unwrap();
    let liked = vec![project("GEARSFAV", "Gears", ModType::Mod)];
    let (page, mut cx) = open_with(&["launcher"], liked, dir.path(), cx);
    let cx = &mut cx;
    let host = cx.update(|_, cx| Backend::global(cx).host());
    host.set_config_value("prismLauncher", false.into())
        .unwrap();
    let instance = host.launcher().new_for_modpack("Alpha").unwrap();
    let id = instance.id().to_string();
    let played = host.clone();
    let task = cx.update(|_, cx| {
        let id = id.clone();
        Backend::global(cx).run(cx, |_| async move {
            played.launcher().apply_modpack(&id, "Alpha", true).await
        })
    });
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let is_done = done.clone();
    cx.spawn(|_| async move {
        task.await.unwrap();
        is_done.set(true);
    })
    .detach();
    wait_for(cx, "the instance to have it", |_| done.get());

    page.update(cx, |page, cx| page.favorites_into("Alpha".into(), cx));
    wait_for(cx, "the favorites", |cx| shows("choose-GEARSFAV", cx));
    click(cx, "choose-GEARSFAV");
    click(cx, "add-chosen");
    wait_for(cx, "the answer", |cx| shows("several-outcome", cx));
    assert!(!shows("dialog-notes", cx));
    let game = RunningGame {
        started: chrono::Utc::now(),
        player: PlayingAs::Demo,
        minecraft_version: "1.21.1".into(),
        loader: None,
        java: 21,
    };
    // The host knows of no game, and says so whenever it is asked meanwhile.
    wait_for(cx, "it to say why", |cx| {
        let change = InstanceChange::Started(game.clone());
        let event = InstanceEvent {
            instance: id.clone(),
            change,
        };
        crate::events::report(HostEvent::Instance(event), cx);
        shows("dialog-notes", cx)
    });
}
