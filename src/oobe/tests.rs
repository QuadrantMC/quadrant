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

#[gpui::test]
fn slides_glide_in_a_card_that_stays(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    wait_for(&mut cx, "the introduction", |cx| {
        cx.debug_bounds("introduction").is_some()
    });
    test_app::at_rest(&mut cx);
    let card = cx.debug_bounds("introduction").unwrap();
    let place = cx.debug_bounds("introduction-slide-0").unwrap();
    let next = cx.debug_bounds("introduction-slide-1").unwrap();
    assert_eq!(next.left(), place.right());

    let button = cx.debug_bounds("introduction-next").unwrap().center();
    cx.simulate_click(button, gpui::Modifiers::default());
    for _ in 0..3 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(16));
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
    let old = cx.debug_bounds("introduction-slide-0").unwrap();
    let new = cx.debug_bounds("introduction-slide-1").unwrap();
    assert!(old.left() < place.left() && new.left() > place.left());
    assert_eq!(cx.debug_bounds("introduction").unwrap(), card);

    test_app::at_rest(&mut cx);
    let new = cx.debug_bounds("introduction-slide-1").unwrap();
    assert_eq!(new.left(), place.left());
    assert_eq!(cx.debug_bounds("introduction").unwrap(), card);
}

#[gpui::test]
fn friends_follow_the_first_introduction_in_the_same_card(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = test_app::open_showing(&["social", "p2p"], dir.path(), cx, |window, cx| {
        QuadrantApp::new(Route::Modpacks, window, cx)
    });
    cx.update(|_, cx| install(cx));
    wait_for(&mut cx, "friends to be shown", |cx| {
        cx.update(|_, cx| social::is_shown(cx))
    });
    cx.update(look);
    wait_for(&mut cx, "the introduction", |cx| {
        cx.debug_bounds("introduction").is_some()
    });
    cx.update(|window, cx| {
        finish(Kind::FirstRun, window, cx);
        let shown = state(cx).unwrap().shown.unwrap();
        assert!(shown.kind == Kind::Friends && shown.after_first);
    });
    test_app::at_rest(&mut cx);
    let first = cx.update(|_, cx| first_run_steps(cx).len());
    let slide: &'static str = format!("introduction-slide-{first}").leak();
    let card = cx.debug_bounds("introduction").unwrap();
    assert_eq!(cx.debug_bounds(slide).unwrap().left(), card.left());
}
