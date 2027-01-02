use chrono::Utc;
use gpui::{TestAppContext, VisualTestContext};
use quadrant_core::{
    models::{ModLoader, ModType},
    providers::Provider,
};

use super::*;
use crate::{
    i18n::{t_count, t_with},
    pages::{
        mod_install::tests::{from_host, opened},
        search::logic::tests::result,
    },
    snackbar, test_app,
};

fn version(id: &str, release_type: ReleaseType) -> ProjectFile {
    ProjectFile {
        id: id.to_string(),
        name: id.to_string(),
        version: id.to_string(),
        file_name: format!("{id}.mrpack"),
        minecraft_versions: vec!["1.21.1".to_string()],
        loaders: vec![ModLoader::Fabric],
        release_type,
        published: Utc::now(),
        download_count: 0,
        size: 1,
        distributable: true,
    }
}

fn open(
    dir: &std::path::Path,
    features: &[&str],
    linked: Option<&str>,
    cx: &mut TestAppContext,
) -> (Entity<PackInstallView>, VisualTestContext) {
    let mut item = result("Big Pack", ModSource::Modrinth, 0, "");
    item.mod_type = ModType::Modpack;
    let what = OpenInstall {
        from: OpenedFrom::Link {
            file_id: linked.map(ToString::to_string),
        },
        ..opened(item)
    };
    let (view, mut cx) = test_app::open_showing(features, dir, cx, |window, cx| {
        PackInstallView::new(what, window, cx)
    });
    // Its provider has no such modpack, so the versions are given to it.
    test_app::wait_for(&mut cx, "the provider's answer", |cx| {
        view.read_with(cx, |view, _| matches!(view.versions, Loadable::Failed(_)))
    });
    view.update_in(&mut cx, |view, window, cx| {
        let versions = vec![
            version("2.0-beta", ReleaseType::Beta),
            version("1.3", ReleaseType::Release),
            version("1.2", ReleaseType::Release),
        ];
        view.versions = Loadable::Ready(view.offer(versions, window, cx));
        cx.notify();
    });
    (view, cx)
}

fn picked(view: &Entity<PackInstallView>, cx: &mut VisualTestContext) -> Option<String> {
    view.read_with(cx, |view, cx| view.picked(cx).map(|file| file.id.clone()))
}

#[gpui::test]
fn the_newest_release_is_picked_unless_a_link_names_another(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, mut cx) = open(dir.path(), &[], None, cx);
    assert_eq!(picked(&view, &mut cx).as_deref(), Some("1.3"));
}

#[gpui::test]
fn a_link_picks_its_version(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, mut cx) = open(dir.path(), &[], Some("2.0-beta"), cx);
    assert_eq!(picked(&view, &mut cx).as_deref(), Some("2.0-beta"));
}

#[gpui::test]
fn the_version_the_search_was_for_is_picked(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, mut cx) = open(dir.path(), &[], None, cx);
    let mut offer = |minecraft: &str| {
        view.update_in(&mut cx, |view, window, cx| {
            view.wanted.minecraft = Some(minecraft.to_string());
            let mut older = version("1.2", ReleaseType::Release);
            older.minecraft_versions = vec!["1.20.1".to_string()];
            let versions = vec![version("1.3", ReleaseType::Release), older];
            view.versions = Loadable::Ready(view.offer(versions, window, cx));
        });
        picked(&view, &mut cx)
    };
    assert_eq!(offer("1.20.1").as_deref(), Some("1.2"));
    assert_eq!(offer("1.7.10").as_deref(), Some("1.3"), "none is for it");
}

#[gpui::test]
fn the_form_stays_where_it_is_when_the_versions_arrive(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, mut cx) = open(dir.path(), &[], None, cx);
    let cx = &mut cx;
    cx.run_until_parked();
    let ready = cx.debug_bounds("install-pack").unwrap();
    view.update(cx, |view, cx| {
        view.versions = Loadable::Loading;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("install-pack").unwrap(), ready);
}

#[gpui::test]
fn a_name_that_is_taken_can_not_be_installed_under(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, mut cx) = open(dir.path(), &[], None, cx);
    let cx = &mut cx;
    make_pack("big pack", cx);
    let can = |name: &str, cx: &mut VisualTestContext| {
        view.update_in(cx, |view, window, cx| {
            view.name.update(cx, |input, cx| {
                input.set_value(name.to_string(), window, cx)
            });
            view.op(window, cx).is_some()
        })
    };
    assert!(!can("Big Pack", cx));
    assert!(!can(" / ", cx));
    assert!(can("Big Pack 2", cx));
}

/// Makes a modpack without mods and has the app read it.
fn make_pack(name: &'static str, cx: &mut VisualTestContext) {
    from_host(cx, move |host| async move {
        host.create_modpack(name.into(), "1.21.1".into(), ModLoader::Fabric)
            .await
    });
    cx.update(|_, cx| LocalPacks::changed(cx));
    test_app::wait_for(cx, "the modpack", |cx| {
        cx.update(|_, cx| {
            let packs = LocalPacks::global(cx);
            packs.read(cx).named(name).is_some()
        })
    });
}

/// Puts what `name` exports to into an install of the view's modpack.
fn op_with_file(
    dir: &std::path::Path,
    view: &Entity<PackInstallView>,
    cx: &mut VisualTestContext,
) -> PackOp {
    make_pack("Old", cx);
    let file = dir.join("old.zip");
    let pack = from_host(cx, move |host| async move {
        host.export_modpack_to("Old".into(), file.clone()).await?;
        host.read_pack_file(file).await
    });
    view.update_in(cx, |view, window, cx| {
        view.op(window, cx).unwrap().agreed_to(pack)
    })
}

#[gpui::test]
fn an_install_makes_the_modpack_and_closes_the_page(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, mut cx) = open(dir.path(), &["launcher"], None, cx);
    let cx = &mut cx;
    let op = op_with_file(dir.path(), &view, cx);
    assert_eq!(op.project.provider, Provider::Modrinth);
    let closed = std::rc::Rc::new(std::cell::Cell::new(false));
    cx.update({
        let closed = closed.clone();
        |_, cx| {
            cx.subscribe(&view, move |_, event, _| {
                closed.set(matches!(event, InstallViewEvent::Close));
            })
            .detach();
            assert!(InFlight::start(op, cx));
        }
    });
    assert!(view.read_with(cx, |view, cx| view.running(cx).is_some()));
    test_app::wait_for(cx, "the page to close", |_| closed.get());
    let said = cx.update(|_, cx| snackbar::text(cx));
    assert_eq!(said, Some(t_with("packInstalled", &[("name", "Big Pack")])));
    assert!(dir.path().join("mc/modpacks/Big Pack").is_dir());
    #[cfg(feature = "launcher")]
    {
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let instances = host.launcher().list().unwrap().instances;
        assert_eq!(instances.len(), 1);
        assert_eq!(instances[0].modpack.as_deref(), Some("Big Pack"));
    }
}

/// Nobody could tell otherwise why its settings are missing.
#[gpui::test]
fn an_install_without_a_game_says_what_it_leaves_out(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, mut cx) = open(dir.path(), &[], None, cx);
    let cx = &mut cx;
    cx.run_until_parked();
    assert!(cx.debug_bounds("without-game").is_some());
    let file = dir.path().join("big.mrpack");
    let index = r#"{
        "formatVersion": 1, "game": "minecraft", "versionId": "1", "name": "Big Pack",
        "files": [], "dependencies": {"minecraft": "1.21.1"}
    }"#;
    let files = [
        ("modrinth.index.json", index),
        ("overrides/options.txt", ""),
    ];
    test_app::write_zip(&file, &files);
    let pack = from_host(cx, |host| async move { host.read_pack_file(file).await });
    let op = view.update_in(cx, |view, window, cx| {
        view.op(window, cx).unwrap().agreed_to(pack)
    });
    cx.update(|_, cx| assert!(InFlight::start(op, cx)));
    let left_out = t_count("filesLeftOut", 1, &[]);
    test_app::wait_for(cx, "what was left out", |cx| {
        let said = cx.update(|_, cx| snackbar::text(cx));
        said.is_some_and(|said| said.contains(left_out.as_ref()))
    });
}

#[gpui::test]
fn a_stopped_install_leaves_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (view, mut cx) = open(dir.path(), &[], None, cx);
    let cx = &mut cx;
    let op = op_with_file(dir.path(), &view, cx);
    op.stop();
    cx.update(|_, cx| assert!(InFlight::start(op, cx)));
    test_app::wait_for(cx, "the install to stop", |cx| {
        view.read_with(cx, |view, cx| view.running(cx).is_none())
    });
    assert!(!dir.path().join("mc/modpacks/Big Pack").exists());
}
