use std::{
    io::{Cursor, Write as _},
    path::{Path, PathBuf},
};

use gpui::{Entity, TestAppContext, VisualTestContext};
use httpmock::Method::GET;
use quadrant_core::{
    models::{ModSource, PrereleaseChoice},
    modpacks::items::PackItem,
    settings::FOLDED_CONTENT,
};
use serde_json::json;

use super::ModsTab;
use crate::{
    backend::Backend,
    local_packs::LocalPacks,
    pages::{content_words, mod_install::tests::from_host},
    prefs::Prefs,
    snackbar,
    test_app::{self, click, wait_for},
};

const PACK: &str = "Alpha";

fn folder(dir: &Path) -> PathBuf {
    dir.join("mc/modpacks").join(PACK)
}

/// A jar of the Fabric mod `id`, which needs `needs`.
fn jar(id: &str, version: &str, needs: &[&str]) -> Vec<u8> {
    let needs = needs.iter().map(|id| (id.to_string(), json!("*")));
    let depends: serde_json::Map<_, _> = needs.collect();
    let about = json!({
        "schemaVersion": 1, "id": id, "name": id, "version": version, "depends": depends,
    });
    let mut jar = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    jar.start_file("fabric.mod.json", options).unwrap();
    jar.write_all(about.to_string().as_bytes()).unwrap();
    jar.finish().unwrap().into_inner()
}

fn entry(name: &str, downloads: i64) -> serde_json::Value {
    let id = format!("tab-{}", name.to_lowercase());
    json!({
        "id": id, "name": name, "source": "ModSource.modRinth", "downloadCount": downloads,
        "downloadUrl": format!(
            "https://cdn.modrinth.com/data/{id}/versions/{id}-1/{}-1.0.jar", name.to_lowercase()
        ),
    })
}

fn write_manifest(dir: &Path, mods: Vec<serde_json::Value>) {
    let manifest = json!({
        "modConfigVersion": "2", "name": PACK, "version": "1.21.1", "modLoader": "Fabric",
        "mods": mods,
    });
    std::fs::create_dir_all(folder(dir)).unwrap();
    std::fs::write(folder(dir).join("modConfigV2.json"), manifest.to_string()).unwrap();
}

/// Sodium, Iris that needs it, and Lithium, as listed mods with their jars.
fn write_pack(dir: &Path) {
    write_manifest(
        dir,
        vec![entry("Lithium", 1), entry("Sodium", 3), entry("Iris", 2)],
    );
    for (id, needs) in [
        ("sodium", vec![]),
        ("iris", vec!["sodium"]),
        ("lithium", vec![]),
    ] {
        let file = folder(dir).join(format!("{id}-1.0.jar"));
        std::fs::write(file, jar(id, "1.0", &needs)).unwrap();
    }
}

fn is_on(dir: &Path, id: &str) -> bool {
    let file = |ending| folder(dir).join(format!("{id}-1.0.jar{ending}"));
    assert!(file("").exists() != file(".disabled").exists());
    file("").exists()
}

fn open(dir: &Path, cx: &mut TestAppContext) -> (Entity<ModsTab>, VisualTestContext) {
    open_showing(&[], dir, cx)
}

fn open_showing(
    features: &[&str],
    dir: &Path,
    cx: &mut TestAppContext,
) -> (Entity<ModsTab>, VisualTestContext) {
    let (tab, mut cx) = test_app::open_showing(features, dir, cx, |window, cx| {
        ModsTab::new(PACK.into(), window, cx)
    });
    cx.update(|window, cx| {
        window.activate_window();
        LocalPacks::changed(cx);
    });
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(700.)));
    wait_for(&mut cx, "the jars to be read", |cx| {
        tab.read_with(cx, |tab, _| tab.needs.is_some())
    });
    (tab, cx)
}

fn has(cx: &mut VisualTestContext, part: &'static str) -> bool {
    cx.run_until_parked();
    cx.debug_bounds(part).is_some()
}

fn wait_until_idle(tab: &Entity<ModsTab>, cx: &mut VisualTestContext) {
    wait_for(cx, "the change to end", |cx| {
        tab.read_with(cx, |tab, cx| {
            tab.switching.0.is_empty() && tab.ops.read(cx).iter().next().is_none()
        })
    });
}

fn names(tab: &Entity<ModsTab>, cx: &VisualTestContext) -> Vec<String> {
    tab.read_with(cx, |tab, _| {
        tab.rows.iter().map(|row| row.name.to_string()).collect()
    })
}

fn listed(name: &str) -> PackItem {
    PackItem::Mod {
        source: ModSource::Modrinth,
        id: format!("tab-{name}"),
    }
}

#[gpui::test]
fn a_switch_turns_a_mod_off_and_on(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    assert_eq!(names(&tab, &cx), ["Sodium", "Iris", "Lithium"]);

    click(&mut cx, "switch-Lithium");
    wait_until_idle(&tab, &mut cx);
    assert!(!is_on(dir.path(), "lithium"));
    click(&mut cx, "switch-Lithium");
    wait_until_idle(&tab, &mut cx);
    assert!(is_on(dir.path(), "lithium"));
}

/// The mods of [`write_pack`] with two resource packs, a shader and one that
/// nobody listed.
fn write_mixed(dir: &Path) {
    write_pack(dir);
    let pack = |name: &str, kind: &str, downloads| {
        let mut entry = entry(name, downloads);
        entry["modType"] = json!(kind);
        entry["downloadUrl"] = json!(format!(
            "https://cdn.modrinth.com/data/a/versions/b/{name}.zip"
        ));
        entry
    };
    let mods = vec![
        pack("Glow", "ShaderPack", 9),
        entry("Lithium", 1),
        pack("Look", "ResourcePack", 7),
        entry("Sodium", 3),
        pack("Faithful", "ResourcePack", 8),
        entry("Iris", 2),
    ];
    write_manifest(dir, mods);
    for file in [
        "resourcepacks/Look.zip",
        "resourcepacks/Faithful.zip",
        "resourcepacks/Mine.zip",
        "shaderpacks/Glow.zip",
    ] {
        let file = folder(dir).join(file);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "pack").unwrap();
    }
}

#[gpui::test]
fn resource_packs_and_shaders_are_under_headings_of_their_own(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_mixed(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    // Every row and heading at once.
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(1400.)));
    assert_eq!(
        names(&tab, &cx),
        [
            "Sodium", "Iris", "Lithium", "Faithful", "Look", "Glow", "Mine.zip"
        ]
    );
    tab.read_with(&cx, |tab, _| {
        assert!(tab.rows.iter().all(|row| row.file().is_some()));
    });
    for head in [
        "head-mods",
        "head-resourcepacks",
        "head-shaderpacks",
        "unlisted-head",
    ] {
        assert!(has(&mut cx, head), "{head}");
    }

    click(&mut cx, "switch-Look");
    wait_until_idle(&tab, &mut cx);
    let packs = folder(dir.path()).join("resourcepacks");
    assert!(packs.join("Look.zip.disabled").exists());
    click(&mut cx, "switch-Mine.zip");
    wait_until_idle(&tab, &mut cx);
    assert!(packs.join("Mine.zip.disabled").exists());

    // Only what the search finds has a heading.
    tab.update_in(&mut cx, |tab, window, cx| tab.focus_search(window, cx));
    cx.simulate_input("glow");
    assert!(has(&mut cx, "head-shaderpacks") && has(&mut cx, "mod-Glow"));
    assert!(!has(&mut cx, "head-mods") && !has(&mut cx, "head-resourcepacks"));
}

#[gpui::test]
fn each_kind_folds_and_stays_folded(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_mixed(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(1400.)));
    click(&mut cx, "head-mods");
    assert!(has(&mut cx, "head-mods") && !has(&mut cx, "mod-Sodium"));
    for other in ["mod-Look", "mod-Glow", "mod-Mine.zip"] {
        assert!(has(&mut cx, other), "{other}");
    }

    // The search finds what is folded, and it is folded again after it.
    tab.update_in(&mut cx, |tab, window, cx| tab.focus_search(window, cx));
    cx.simulate_input("sod");
    assert!(has(&mut cx, "mod-Sodium"));
    cx.simulate_keystrokes("escape");
    assert!(has(&mut cx, "mod-Look") && !has(&mut cx, "mod-Sodium"));

    // So it is at the next start.
    wait_for(&mut cx, "the setting to be saved", |cx| {
        cx.update(|_, cx| {
            let saved = Backend::global(cx).host().setting(&FOLDED_CONTENT);
            saved.unwrap() == ["mods"]
        })
    });
    click(&mut cx, "head-shaderpacks");
    click(&mut cx, "head-mods");
    assert!(has(&mut cx, "mod-Sodium") && !has(&mut cx, "mod-Glow"));
}

/// Without a heading there is no way to unfold them.
#[gpui::test]
fn a_modpack_of_mods_alone_is_never_folded(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (_, mut cx) = open(dir.path(), cx);
    cx.update(|_, cx| Prefs::fold_content("mods", true, cx));
    assert!(has(&mut cx, "mod-Sodium") && !has(&mut cx, "head-mods"));
}

#[gpui::test]
fn only_mods_are_called_mods(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_mixed(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    for (picked, said, left) in [
        (["mod-Look", "mod-Iris"], "2 files deleted", 5),
        (["mod-Lithium", "mod-Sodium"], "2 mods deleted", 3),
    ] {
        click(&mut cx, "select");
        for row in picked {
            click(&mut cx, row);
        }
        click(&mut cx, "selected-delete");
        click(&mut cx, "confirm");
        wait_until_idle(&tab, &mut cx);
        assert_eq!(cx.update(|_, cx| snackbar::text(cx)).unwrap(), said);
        wait_for(&mut cx, "the list to be read again", |cx| {
            names(&tab, cx).len() == left
        });
    }
    assert_eq!(names(&tab, &cx), ["Faithful", "Glow", "Mine.zip"]);
}

#[gpui::test]
fn what_a_game_doesnt_have_of_its_modpack_is_said(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_mixed(dir.path());
    let own = dir.path().join("mc/resourcepacks");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("Look.zip"), "own").unwrap();
    // No folder can be made there.
    std::fs::write(dir.path().join("mc/shaderpacks"), "").unwrap();
    let (tab, mut cx) = open(dir.path(), cx);
    assert!(!has(&mut cx, "absent-content"));
    from_host(&mut cx, |host| async move {
        host.frontend_apply_modpack(PACK.into())
    });
    cx.update(|_, cx| LocalPacks::changed(cx));
    wait_for(&mut cx, "the note", |cx| has(cx, "absent-content"));
    let said = tab.read_with(&cx, |tab, _| content_words::absent(&tab.absent[0]));
    assert_eq!(
        said,
        "Minecraft folder: your own Look.zip is used there, not the modpack's. \
         Minecraft folder: Glow.zip couldn't be put there. \
         Close the game if it's running. Quadrant tries again whenever you open the modpack."
    );
    assert_eq!(std::fs::read(own.join("Look.zip")).unwrap(), b"own");
}

#[gpui::test]
fn turning_off_a_mod_that_another_needs_asks_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    let on = |id| is_on(dir.path(), id);

    click(&mut cx, "switch-Sodium");
    click(&mut cx, "cancel");
    wait_until_idle(&tab, &mut cx);
    assert!(on("sodium") && on("iris"));

    click(&mut cx, "switch-Sodium");
    click(&mut cx, "only-these");
    wait_until_idle(&tab, &mut cx);
    assert!(!on("sodium") && on("iris"));

    click(&mut cx, "switch-Sodium");
    wait_until_idle(&tab, &mut cx);
    click(&mut cx, "switch-Sodium");
    click(&mut cx, "confirm");
    wait_until_idle(&tab, &mut cx);
    assert!(!on("sodium") && !on("iris"));

    // The other way round, what it needs comes along.
    click(&mut cx, "switch-Iris");
    click(&mut cx, "confirm");
    wait_until_idle(&tab, &mut cx);
    assert!(on("sodium") && on("iris") && on("lithium"));
}

#[gpui::test]
fn several_mods_are_selected_and_deleted(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    click(&mut cx, "select");
    click(&mut cx, "mod-Iris");
    click(&mut cx, "tick-Lithium");
    click(&mut cx, "selected-delete");
    click(&mut cx, "confirm");
    wait_for(&mut cx, "the mods to go", |cx| {
        names(&tab, cx) == ["Sodium"]
    });
    assert!(!folder(dir.path()).join("iris-1.0.jar").exists());
    assert!(!has(&mut cx, "selection-bar"));
    cx.update(|window, cx| snackbar::press("undo", window, cx));
    wait_for(&mut cx, "the mods to come back", |cx| {
        names(&tab, cx).len() == 3
    });
    assert!(is_on(dir.path(), "iris") && is_on(dir.path(), "lithium"));

    click(&mut cx, "select");
    click(&mut cx, "select-all");
    click(&mut cx, "selected-switch");
    wait_until_idle(&tab, &mut cx);
    assert!(!is_on(dir.path(), "sodium"));
    // Escape leaves the selection.
    tab.update(&mut cx, |tab, cx| assert!(tab.back(cx)));
    assert!(!has(&mut cx, "selection-bar"));
}

#[gpui::test]
fn the_menu_locks_a_mod_and_decides_on_its_prereleases(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    let state = |cx: &mut VisualTestContext| {
        tab.read_with(cx, |tab, _| tab.row(&listed("sodium")).unwrap().state)
    };
    click(&mut cx, "more-Sodium");
    click(&mut cx, "lock");
    wait_for(&mut cx, "the lock", |cx| state(cx).locked);

    click(&mut cx, "more-Sodium");
    // Prereleases are after the version, what's new and the lock. Their menu
    // opens to the left, where there is room.
    for key in ["down", "down", "down", "down", "left", "down", "enter"] {
        cx.simulate_keystrokes(key);
        test_app::at_rest(&mut cx);
    }
    wait_for(&mut cx, "the choice", |cx| {
        state(cx).prereleases == PrereleaseChoice::Always
    });
    assert!(state(&mut cx).locked, "one rule leaves the other");
}

#[gpui::test]
fn what_changes_in_the_folder_shows(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    assert!(!has(&mut cx, "unlisted-head"));
    let file = folder(dir.path()).join("tweaks.jar");
    std::fs::write(file, jar("tweaks", "2.0", &[])).unwrap();
    std::fs::remove_file(folder(dir.path()).join("sodium-1.0.jar")).unwrap();
    cx.update(|_, cx| LocalPacks::changed(cx));
    wait_for(&mut cx, "the jar and the missing file", |cx| {
        tab.read_with(cx, |tab, _| {
            tab.rows.len() == 4 && tab.rows[0].is_missing() && tab.rows[3].file().is_some()
        })
    });
    assert!(has(&mut cx, "unlisted-head"));
    // Nobody is signed in to upload it.
    assert!(!has(&mut cx, "upload-unknown"));
    click(&mut cx, "switch-tweaks.jar");
    wait_until_idle(&tab, &mut cx);
    assert!(folder(dir.path()).join("tweaks.jar.disabled").exists());
}

#[gpui::test]
fn the_search_shows_only_what_it_finds(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    tab.update_in(&mut cx, |tab, window, cx| tab.focus_search(window, cx));
    cx.simulate_input("lith");
    assert!(has(&mut cx, "mod-Lithium") && !has(&mut cx, "mod-Sodium"));
    cx.simulate_input("x");
    assert!(has(&mut cx, "no-matching-mods"));
    cx.simulate_keystrokes("escape");
    assert!(has(&mut cx, "mod-Sodium"));
}

#[gpui::test]
fn only_the_rows_on_screen_are_drawn(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mods = (0..500).map(|n| entry(&format!("Mod{n}"), 500 - n));
    write_manifest(dir.path(), mods.collect());
    let (tab, mut cx) = open(dir.path(), cx);
    assert_eq!(names(&tab, &cx).len(), 500);
    test_app::at_rest(&mut cx);
    assert!(has(&mut cx, "mod-Mod0"));
    assert!(!has(&mut cx, "mod-Mod60"));
}

#[gpui::test]
fn a_modpack_without_mods_says_how_to_get_some(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_manifest(dir.path(), Vec::new());
    let (_, mut cx) = open(dir.path(), cx);
    assert!(has(&mut cx, "add-mods"));
    assert!(!has(&mut cx, "select") && !has(&mut cx, "updates"));
}

/// Answers for the project `id` with its installed version and a newer one of
/// this `kind`.
fn publish(id: &str, kind: &str) {
    let version = |n: u32, kind: &str| {
        let file = format!("{}-{n}.0.jar", id.trim_start_matches("tab-"));
        json!({
            "id": format!("{id}-{n}"), "project_id": id, "version_type": kind,
            "name": format!("{n}.0"), "version_number": format!("{n}.0"),
            "game_versions": ["1.21.1"], "loaders": ["fabric"], "downloads": 1,
            "date_published": format!("2026-01-0{n}T00:00:00Z"), "dependencies": [],
            "changelog": format!("- What {n} brought"),
            "files": [{
                "hashes": { "sha1": "", "sha512": "" }, "filename": file, "primary": true, "size": 1,
                "url": format!("https://cdn.modrinth.com/data/{id}/versions/{id}-{n}/{file}"),
            }],
        })
    };
    let versions = [version(2, kind), version(1, "release")];
    for version in &versions {
        let path = format!("/v2/version/{}", version["id"].as_str().unwrap());
        test_app::stand_in().mock(|when, then| {
            when.method(GET).path(path);
            then.status(200).json_body(version.clone());
        });
    }
    test_app::stand_in().mock(|when, then| {
        when.method(GET).path(format!("/v2/project/{id}/version"));
        then.status(200).json_body(json!(versions));
    });
}

#[gpui::test]
fn updates_are_ticked_and_leave_once_they_are_installed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    publish("tab-sodium", "release");
    publish("tab-iris", "beta");
    let ticked = |cx: &mut VisualTestContext| {
        tab.read_with(cx, |tab, _| {
            let items = tab.updates.ticked().map(|(item, _)| item);
            items.collect::<Vec<_>>()
        })
    };
    let checked = |cx: &mut VisualTestContext| {
        wait_for(cx, "the check", |cx| {
            tab.read_with(cx, |tab, _| tab.updates.is_settled())
        })
    };

    click(&mut cx, "updates");
    checked(&mut cx);
    assert!(has(&mut cx, "update-Sodium") && !has(&mut cx, "update-Iris"));
    // Lithium's site has nothing to say here.
    assert!(has(&mut cx, "check-again"));
    assert_eq!(ticked(&mut cx), [listed("sodium")]);
    click(&mut cx, "update-Sodium");
    assert_eq!(ticked(&mut cx), []);

    // With prereleases there is one of Iris too, not ticked by itself.
    click(&mut cx, "offer-prereleases");
    wait_for(&mut cx, "the beta", |cx| has(cx, "update-Iris"));
    checked(&mut cx);
    click(&mut cx, "mod-Iris");
    assert_eq!(ticked(&mut cx), [listed("iris")]);

    click(&mut cx, "news-Iris");
    assert!(has(&mut cx, "changelog-Iris"));
    click(&mut cx, "news-Iris");
    assert!(!has(&mut cx, "changelog-Iris"));

    // As the updates leave the manifest behind.
    let updated = |name: &str| {
        let mut entry = entry(name, 1);
        let url = entry["downloadUrl"].as_str().unwrap().replace("-1", "-2");
        entry["downloadUrl"] = url.into();
        entry
    };
    write_manifest(dir.path(), vec![updated("Sodium"), updated("Iris")]);
    tab.update(&mut cx, |tab, _| tab.updates.installed());
    cx.update(|_, cx| LocalPacks::changed(cx));
    wait_for(&mut cx, "the list again", |cx| {
        tab.read_with(cx, |tab, _| !tab.is_inside())
    });
    assert_eq!(ticked(&mut cx), []);
}

#[gpui::test]
fn the_selected_mods_are_the_ones_to_update(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    publish("tab-sodium", "release");
    tab.update(&mut cx, |tab, cx| {
        tab.open_updates(Some(vec![listed("lithium")]), cx)
    });
    wait_for(&mut cx, "the update", |cx| has(cx, "update-Sodium"));
    tab.read_with(&cx, |tab, _| assert_eq!(tab.updates.ticked().count(), 0));
}

#[gpui::test]
fn another_version_is_picked_from_the_ones_for_the_modpack(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (_, mut cx) = open(dir.path(), cx);
    publish("tab-sodium", "release");
    click(&mut cx, "more-Sodium");
    click(&mut cx, "change-version");
    wait_for(&mut cx, "the versions", |cx| has(cx, "file-tab-sodium-2"));
    assert!(has(&mut cx, "file-tab-sodium-1"));
    // Nothing is picked yet, so nothing is to install.
    cx.simulate_keystrokes("enter");
    assert!(has(&mut cx, "file-tab-sodium-1"));
    cx.simulate_keystrokes("escape");
    test_app::at_rest(&mut cx);
    assert!(!has(&mut cx, "file-tab-sodium-1"));
}

#[gpui::test]
fn what_is_new_is_read_in_a_dialog(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (_, mut cx) = open(dir.path(), cx);
    publish("tab-sodium", "release");
    click(&mut cx, "more-Sodium");
    click(&mut cx, "whats-new");
    wait_for(&mut cx, "the changelog", |cx| has(cx, "changelog"));
}

#[gpui::test]
fn a_change_that_fails_leaves_the_switch_as_it_was(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open(dir.path(), cx);
    // Another program deletes the file just now.
    tab.read_with(&cx, |tab, _| {
        std::fs::remove_file(tab.row(&listed("lithium")).unwrap().file().unwrap()).unwrap();
    });
    click(&mut cx, "switch-Lithium");
    wait_for(&mut cx, "the error", |cx| {
        cx.update(|_, cx| snackbar::text(cx).is_some())
    });
    tab.read_with(&cx, |tab, _| assert!(tab.switching.0.is_empty()));
}

#[cfg(feature = "launcher")]
#[gpui::test]
fn nothing_changes_the_files_of_a_game_that_runs(cx: &mut TestAppContext) {
    use quadrant_core::{
        events::{HostEvent, InstanceChange, InstanceEvent},
        launcher::{instance::NewInstance, options::InstanceOptions},
        models::{InstallProgress, Step, Transfer},
    };

    use crate::{backend::Backend, events, instances::Instances};

    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (tab, mut cx) = open_showing(&["launcher"], dir.path(), cx);
    let launcher = cx.update(|_, cx| Backend::global(cx).host().launcher().clone());
    let game = NewInstance {
        name: "Survival".into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    };
    let id = launcher.create(game).unwrap().id().to_string();
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(launcher.apply_modpack(&id, PACK, false))
        .unwrap();
    let instances = cx.update(|_, cx| Instances::global(cx));
    instances.update(&mut cx, |instances, cx| instances.refresh(cx));
    wait_for(&mut cx, "the instance", |cx| {
        instances.read_with(cx, |it, _| it.played_with(PACK).is_some())
    });

    // Asked before the game was started, answered after it.
    click(&mut cx, "switch-Sodium");
    test_app::at_rest(&mut cx);
    // Play gets what the game needs first.
    let started = InstanceEvent {
        instance: id,
        change: InstanceChange::Installing(InstallProgress {
            step: Step::Assets,
            transfer: Transfer::default(),
        }),
    };
    events::report(HostEvent::Instance(started), &mut cx);
    click(&mut cx, "confirm");
    wait_until_idle(&tab, &mut cx);
    click(&mut cx, "switch-Lithium");
    wait_until_idle(&tab, &mut cx);
    for id in ["sodium", "iris", "lithium"] {
        assert!(is_on(dir.path(), id), "{id}");
    }
}

#[gpui::test]
fn the_search_finds_a_mod_by_its_note_and_its_tags(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    write_pack(dir.path());
    let (_, mut cx) = open(dir.path(), cx);
    let cx = &mut cx;
    click(cx, "more-Iris");
    click(cx, "mod-note");
    click(cx, "note-text");
    cx.simulate_input("Only for the trailer");
    click(cx, "note-tags");
    cx.simulate_input("looks");
    click(cx, "confirm");
    wait_for(cx, "the note", |cx| has(cx, "row-note"));
    // What says it in its text doesn't have the tag.
    click(cx, "more-Sodium");
    click(cx, "mod-note");
    click(cx, "note-text");
    cx.simulate_input("It looks right only with this");
    click(cx, "note-tags");
    cx.simulate_input("looks better");
    click(cx, "confirm");
    wait_for(cx, "the other note", |cx| has(cx, "tag-looks better"));

    click(cx, "tag-looks");
    wait_for(cx, "the others to go", |cx| !has(cx, "mod-Sodium"));
    assert!(has(cx, "mod-Iris"));
    click(cx, "clear-find");
    cx.simulate_input("trailer");
    wait_for(cx, "only that one again", |cx| !has(cx, "mod-Sodium"));
    assert!(has(cx, "mod-Iris"));
}
