use gpui::{TestAppContext, VisualTestContext};
use quadrant_core::settings::{FRIENDS_INTRODUCTION_DONE, INTRODUCTION_DONE};

use super::*;
use crate::{
    app::QuadrantApp,
    route::Route,
    test_app::{self, click, wait_for},
};

fn open(dir: &std::path::Path, cx: &mut TestAppContext) -> VisualTestContext {
    let (_, mut cx) = test_app::open(dir, cx, |window, cx| {
        QuadrantApp::new(Route::Modpacks, window, cx)
    });
    cx.update(|_, cx| install(cx));
    cx.update(look);
    cx
}

#[gpui::test]
fn a_first_start_shows_the_introduction(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    wait_for(&mut cx, "the introduction", |cx| {
        cx.debug_bounds("introduction").is_some()
    });
    assert!(cx.debug_bounds("introduction-next").is_some());
}

#[gpui::test]
fn skipping_the_introduction_keeps_it_from_coming_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    wait_for(&mut cx, "the introduction", |cx| {
        cx.debug_bounds("introduction").is_some()
    });
    click(&mut cx, "introduction-skip");
    wait_for(&mut cx, "the introduction to go", |cx| {
        cx.debug_bounds("introduction").is_none()
    });
    wait_for(&mut cx, "the setting", |cx| {
        cx.update(|_, cx| {
            Backend::global(cx)
                .host()
                .setting(&INTRODUCTION_DONE)
                .unwrap_or(false)
        })
    });
}

#[gpui::test]
fn the_last_step_closes_the_introduction(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    wait_for(&mut cx, "the introduction", |cx| {
        cx.debug_bounds("introduction").is_some()
    });
    for _ in 0..8 {
        if cx.debug_bounds("introduction").is_none() {
            break;
        }
        click(&mut cx, "introduction-next");
        cx.run_until_parked();
    }
    wait_for(&mut cx, "the introduction to go", |cx| {
        cx.debug_bounds("introduction").is_none()
    });
}

#[gpui::test]
fn friends_are_explained_once_they_are_shown(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = test_app::open_showing(&["social", "p2p"], dir.path(), cx, |window, cx| {
        QuadrantApp::new(Route::Modpacks, window, cx)
    });
    cx.update(|_, cx| {
        Backend::global(cx)
            .host()
            .set_config_value("introductionDone", true.into())
            .unwrap();
        install(cx);
    });
    cx.update(look);
    wait_for(&mut cx, "the friends introduction", |cx| {
        cx.update(|_, cx| social::is_shown(cx)) && cx.debug_bounds("introduction").is_some()
    });
    click(&mut cx, "introduction-skip");
    wait_for(&mut cx, "the friends introduction to go", |cx| {
        cx.debug_bounds("introduction").is_none()
    });
    wait_for(&mut cx, "the setting", |cx| {
        cx.update(|_, cx| {
            Backend::global(cx)
                .host()
                .setting(&FRIENDS_INTRODUCTION_DONE)
                .unwrap_or(false)
        })
    });
}
