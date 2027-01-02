//! Friends and playing together as the window has them: shown with the
//! privileges, and nowhere without them.

use std::path::Path;

use gpui::{TestAppContext, VisualTestContext};
use quadrant_core::{
    events::{HostEvent, PlayTogetherChange},
    links::PlayCode,
};

use super::*;
use crate::test_app::{self, at_rest, click, wait_for};

fn is_there(part: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(part).is_some()
}

/// Every request of the account with this token about friends or playing.
fn new_routes(token: &str) -> [httpmock::Mock<'static>; 2] {
    ["^/social", "^/play"].map(|path| {
        test_app::stand_in().mock(|when, then| {
            when.path_matches(path)
                .header("authorization", format!("Bearer {token}"));
            then.status(404);
        })
    })
}

fn app(
    features: &[&str],
    dir: &Path,
    cx: &mut TestAppContext,
) -> (Entity<QuadrantApp>, VisualTestContext) {
    test_app::open_showing(features, dir, cx, |window, cx| {
        // The page that was open last.
        QuadrantApp::new(Route::Friends, window, cx)
    })
}

/// The live API gives nobody the two privileges, and older ones know neither
/// them nor the routes.
#[gpui::test]
fn without_the_privileges_nothing_shows_asks_or_fails(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "before";
    let routes = new_routes(token);
    let (app, mut cx) = app(&["launcher"], dir.path(), cx);
    let _account = test_app::sign_in(token, &["launcher"], &mut cx);
    wait_for(&mut cx, "the account", test_app::has_answers);
    at_rest(&mut cx);
    assert!(is_there("rail-settings", &mut cx));
    assert!(!is_there("rail-friends", &mut cx));

    let code = PlayCode::parse("K7QM2XW9RT").unwrap();
    app.update_in(&mut cx, |app, window, cx| {
        app.follow(
            deep_link::plan(&[code.link(), play_link(&code)]),
            window,
            cx,
        );
        let broken = ["quadrantnext://play".to_string()];
        app.follow(deep_link::plan(&broken), window, cx);
    });
    let opened = PlayTogetherChange::WorldOpened {
        instance: "isles".into(),
    };
    crate::events::report(HostEvent::PlayTogether(opened), &mut cx);
    crate::events::report(HostEvent::FriendsChanged, &mut cx);
    wait_for(&mut cx, "what was asked", test_app::has_answers);
    at_rest(&mut cx);
    assert_ne!(
        app.read_with(&cx, |app, _| app.history.current()),
        Route::Friends
    );
    assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
    assert_eq!(cx.update(|_, cx| snackbar::text(cx)), None);
    assert_eq!(routes.each_ref().map(|route| route.calls()), [0, 0]);
}

fn play_link(code: &PlayCode) -> String {
    format!("quadrantnext://play?code={code}")
}

#[gpui::test]
fn the_page_of_friends_comes_and_goes_with_the_privilege(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "friends-go";
    let (app, mut cx) = app(&["launcher"], dir.path(), cx);
    let mut account = test_app::sign_in(token, &["launcher", "social"], &mut cx);
    click(&mut cx, "rail-friends");
    at_rest(&mut cx);
    let route = |cx: &mut VisualTestContext| app.read_with(cx, |app, _| app.history.current());
    assert_eq!(route(&mut cx), Route::Friends);
    assert!(is_there("friends", &mut cx));
    account.delete();
    let _account = test_app::sign_in(token, &["launcher"], &mut cx);
    wait_for(&mut cx, "the page to go", |cx| route(cx) == Route::Modpacks);
    at_rest(&mut cx);
    assert!(!is_there("rail-friends", &mut cx));
}

#[gpui::test]
fn a_link_into_a_world_asks_before_it_is_followed(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (app, mut cx) = app(&["launcher", "social", "p2p"], dir.path(), cx);
    let code = PlayCode::parse("K7QM2XW9RT").unwrap();
    let follow = |link: String, cx: &mut VisualTestContext| {
        app.update_in(cx, |app, window, cx| {
            app.follow(deep_link::plan(&[link]), window, cx)
        });
    };
    follow("https://usequadrant.dev/play#K7QM2".into(), &mut cx);
    let said = cx.update(|_, cx| snackbar::text(cx));
    assert_eq!(said, Some(t("errorPlayCodeUnknown")));
    assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));

    let host = cx.update(|_, cx| Backend::global(cx).host());
    quadrant_host::test_support::sign_in(&host, "follows-a-link").unwrap();
    follow(play_link(&code), &mut cx);
    wait_for(&mut cx, "the dialog", |cx| {
        cx.update(|window, cx| window.has_active_dialog(cx))
    });
    assert!(host.joining().is_none() && !is_there("guest-ended", &mut cx));
    click(&mut cx, "confirm");
    wait_for(&mut cx, "how to connect", |cx| is_there("way-server", cx));
    click(&mut cx, "way-server");
    assert!(host.joining().is_none());
    click(&mut cx, "confirm");
    // The server knows nothing of joining, which ends the way at once.
    wait_for(&mut cx, "why it ended", |cx| is_there("guest-ended", cx));
}

/// Nothing of it is the page's own, so that one that starts over ends nothing.
#[gpui::test]
fn the_page_that_starts_over_leaves_the_way_into_a_world(cx: &mut TestAppContext) {
    use quadrant_host::play_together::joining::JoinStep;

    use crate::{
        play_together::{Together, guest},
        social::samples,
    };

    let dir = tempfile::tempdir().unwrap();
    let (app, mut cx) = app(&["launcher", "social", "p2p"], dir.path(), cx);
    cx.update(|window, cx| {
        let asking = samples::joining(JoinStep::Asking);
        Together::global(cx).update(cx, |this, cx| {
            this.preview(Vec::new(), None, Some(asking), cx);
        });
        guest::show(window, cx);
    });
    at_rest(&mut cx);
    app.update(&mut cx, |app, cx| app.start_over(Route::Friends, cx));
    at_rest(&mut cx);
    assert!(cx.update(|window, cx| window.has_active_dialog(cx)));
    assert!(is_there("leave-j-sam", &mut cx));
    assert!(cx.update(|_, cx| crate::play_together::is_under_way(cx)));
}
