use gpui::{TestAppContext, VisualTestContext};
use quadrant_core::cache::file_hash;
use serde_json::{Value, json};

use super::*;
use crate::test_app::{self, click, wait_for};

fn entry(id: &str) -> Value {
    json!({
        "id": id, "name": id, "source": "ModSource.modRinth", "modType": "ModType.mod",
        "downloadUrl": format!("https://cdn.modrinth.com/data/{id}/versions/{id}-1/{id}.jar"),
    })
}

fn manifest(name: &str, ids: &[&str]) -> Value {
    json!({
        "modConfigVersion": "2", "name": name, "version": "1.21.1", "modLoader": "Fabric",
        "mods": ids.iter().map(|id| entry(id)).collect::<Vec<_>>(),
    })
}

/// A dialog that compares "Mine" with what is picked. There is "Theirs", too.
fn compare(
    theirs: &[&str],
    dir: &std::path::Path,
    cx: &mut TestAppContext,
) -> (Entity<CompareForm>, VisualTestContext) {
    for (name, ids) in [("Mine", &[][..]), ("Theirs", theirs)] {
        let folder = dir.join("mc/modpacks").join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let manifest = manifest(name, ids).to_string();
        std::fs::write(folder.join("modConfigV2.json"), manifest).unwrap();
    }
    let (_, mut cx) = test_app::open(dir, cx, |_, _| gpui::Empty);
    cx.update(|_, cx| LocalPacks::global(cx));
    wait_for(&mut cx, "the modpacks", test_app::has_answers);
    let form = cx.update(|window, cx| open("Mine".into(), &[], window, cx));
    (form, cx)
}

#[gpui::test]
fn a_missing_mod_is_added_once_its_plan_was_shown(cx: &mut TestAppContext) {
    let id = "compared-iris";
    let server = test_app::stand_in();
    let version = json!({
        "id": format!("{id}-1"), "project_id": id, "version_type": "release",
        "date_published": "2026-01-01T00:00:00Z", "dependencies": [],
        "game_versions": ["1.21.1"], "loaders": ["fabric"],
        "files": [{
            "hashes": { "sha1": file_hash(id.as_bytes()), "sha512": "" },
            "filename": format!("{id}.jar"), "primary": true, "size": id.len(),
            "url": server.url(format!("/data/{id}/versions/{id}-1/{id}.jar")),
        }],
    });
    for (path, answer) in [
        (format!("/v2/version/{id}-1"), version.clone()),
        (format!("/v2/project/{id}/version"), json!([version])),
        (
            format!("/v2/project/{id}"),
            json!({ "id": id, "slug": id, "title": id, "project_type": "mod" }),
        ),
    ] {
        server.mock(|when, then| {
            when.path(path);
            then.status(200).json_body(answer);
        });
    }
    server.mock(|when, then| {
        when.path(format!("/data/{id}/versions/{id}-1/{id}.jar"));
        then.status(200).body(id);
    });

    let dir = tempfile::tempdir().unwrap();
    let (form, mut cx) = compare(&[id], dir.path(), cx);
    form.update(&mut cx, |form, cx| {
        form.pick(PackRef::Local("Theirs".into()), cx)
    });
    click(&mut cx, "add-compared-iris");
    wait_for(&mut cx, "the plan", |cx| {
        cx.debug_bounds("compare-adds").is_some()
    });
    let jar = dir.path().join("mc/modpacks/Mine/compared-iris.jar");
    assert!(!jar.exists());
    click(&mut cx, "confirm");
    wait_for(&mut cx, "the mod", |_| jar.exists());
    wait_for(&mut cx, "the word", |cx| {
        test_app::has_answers(cx) && cx.debug_bounds("add-compared-iris").is_none()
    });
    assert!(cx.debug_bounds("diff-compared-iris").is_some());
}

#[gpui::test]
fn a_share_code_is_only_looked_at(cx: &mut TestAppContext) {
    let mut share = test_app::stand_in().mock(|when, then| {
        when.path("/quadrant/share/get")
            .query_param("code", "7654321")
            .header("X-Quadrant-Share-Preview", "1");
        then.status(200).json_body(json!({
            "code": 7654321, "uses_left": 1,
            "mod_config": manifest("Shared", &["shared-mod"]).to_string(),
        }));
    });
    let dir = tempfile::tempdir().unwrap();
    let (form, mut cx) = compare(&[], dir.path(), cx);
    let type_in = |text: &'static str, cx: &mut VisualTestContext| {
        form.update_in(cx, |form, window, cx| {
            form.code.clone().update(cx, |code, cx| {
                code.set_value("", window, cx);
                code.insert(text, window, cx);
            });
        });
        cx.run_until_parked();
    };
    type_in("765432", &mut cx);
    assert!(form.read_with(&cx, |form, _| form.other.is_none()));
    type_in("https://usequadrant.dev/modpack/7654321", &mut cx);
    wait_for(&mut cx, "the other one", |cx| {
        cx.debug_bounds("diff-shared-mod").is_some()
    });
    share.assert();
    share.delete();

    type_in("1111111", &mut cx);
    wait_for(&mut cx, "the failure", |cx| {
        cx.debug_bounds("compare-failed").is_some()
    });
}

#[gpui::test]
fn what_is_compared_folds_away_and_only_one_is_picked(cx: &mut TestAppContext) {
    let mut share = test_app::stand_in().mock(|when, then| {
        when.path("/quadrant/share/get")
            .query_param("code", "7654322");
        then.status(200).json_body(json!({
            "code": 7654322, "uses_left": 1,
            "mod_config": manifest("Shared", &["folded-mod"]).to_string(),
        }));
    });
    let dir = tempfile::tempdir().unwrap();
    let (form, mut cx) = compare(&["their-mod"], dir.path(), cx);
    let theirs = PackRef::Local("Theirs".into());
    let picks = |cx: &mut VisualTestContext| {
        form.update_in(cx, |form, window, cx| {
            form.picker.as_ref().unwrap().select(&theirs, window, cx);
            form.pick(theirs.clone(), cx);
        });
        wait_for(cx, "the modpack", |cx| {
            cx.debug_bounds("diff-their-mod").is_some()
        });
    };
    picks(&mut cx);
    test_app::at_rest(&mut cx);
    assert!(cx.debug_bounds("compare-pick").is_none());

    click(&mut cx, "compare-change");
    test_app::at_rest(&mut cx);
    assert!(cx.debug_bounds("compare-pick").is_some());
    assert!(cx.debug_bounds("diff-their-mod").is_some(), "until another");
    picks(&mut cx);
    test_app::at_rest(&mut cx);
    assert!(
        cx.debug_bounds("compare-pick").is_none(),
        "the same one counts too"
    );

    click(&mut cx, "compare-change");
    form.update_in(&mut cx, |form, window, cx| {
        let code = form.code.clone();
        code.update(cx, |code, cx| code.insert("7654322", window, cx));
    });
    wait_for(&mut cx, "the shared one", |cx| {
        cx.debug_bounds("diff-folded-mod").is_some()
    });
    form.read_with(&cx, |form, cx| {
        assert_eq!(form.other, Some(PackRef::Shared("7654322".into())));
        assert_ne!(form.picker.as_ref().unwrap().selected(cx), Some(&theirs));
        assert_eq!(form.code.read(cx).value(), "7654322");
    });
    picks(&mut cx);
    assert_eq!(
        form.read_with(&cx, |form, cx| form.code.read(cx).value()),
        ""
    );
    share.delete();
}
