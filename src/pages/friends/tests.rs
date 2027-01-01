use std::path::Path;

use gpui::{Entity, TestAppContext, VisualTestContext};
use gpui_component::WindowExt as _;
use httpmock::{
    Method::{self, DELETE, GET, POST},
    Mock,
};
use quadrant_host::test_support;
use serde_json::{Value, json};

use super::*;
use crate::{
    backend::Backend,
    snackbar,
    social::samples,
    test_app::{self, click, press_keys, stand_in, wait_for},
};

/// Has the API answer the account with this token.
fn serve(token: &str, method: Method, path: &str, status: u16, answer: Value) -> Mock<'static> {
    stand_in().mock(|when, then| {
        when.method(method)
            .path(path)
            .header("authorization", format!("Bearer {token}"));
        then.status(status).json_body(answer);
    })
}

fn serve_friends(token: &str, friends: &Friends) -> Mock<'static> {
    let friends = serde_json::to_value(friends).unwrap();
    serve(token, GET, "/social/friends", 200, friends)
}

/// The page of the account with this token, once it shows `part`.
fn page(
    token: &str,
    features: &[&str],
    part: &'static str,
    dir: &Path,
    cx: &mut TestAppContext,
) -> (Entity<FriendsPage>, VisualTestContext) {
    let (page, mut cx) = test_app::open_showing(features, dir, cx, FriendsPage::new);
    cx.update(|_, cx| test_support::sign_in(&Backend::global(cx).host(), token).unwrap());
    page.update(&mut cx, |page, cx| page.revalidate(cx));
    wait_for(&mut cx, part, |cx| cx.debug_bounds(part).is_some());
    (page, cx)
}

fn is_there(part: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(part).is_some()
}

#[gpui::test]
fn everybody_is_listed_with_what_can_be_done(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let _friends = serve_friends("listed", &samples::friends());
    let (_, mut cx) = page("listed", &["social"], "friend-f-sam", dir.path(), cx);
    for part in [
        "accept-friend-r-ada",
        "decline-friend-r-ada",
        "menu-r-ada",
        "menu-f-sam",
        "menu-f-dana",
        "undo-sent-r-kim",
        "undo-blocked-b-max",
    ] {
        assert!(is_there(part, &mut cx), "{part}");
    }
    assert!(!is_there("no-friends", &mut cx));
    // Only with the privilege to play together, which this account lacks.
    assert!(!is_there("join-f-sam", &mut cx));
    // Nor does it see who plays, who would come first.
    let mut top = |part: &'static str| cx.debug_bounds(part).unwrap().top();
    assert!(top("request-r-ada") < top("friend-f-dana"));
    assert!(top("friend-f-dana") < top("friend-f-olena"));
    assert!(top("friend-f-olena") < top("friend-f-sam"));
    assert!(top("friend-f-sam") < top("sent-r-kim"));
}

#[gpui::test]
fn a_press_answers_and_takes_back(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "answers";
    let _friends = serve_friends(token, &samples::friends());
    let (_, mut cx) = page(token, &["social"], "friend-f-sam", dir.path(), cx);
    let state = json!({ "state": "friends" });
    for (button, method, path) in [
        ("accept-friend-r-ada", POST, "/social/friends/r-ada/accept"),
        ("decline-friend-r-ada", DELETE, "/social/friends/r-ada"),
        ("undo-sent-r-kim", DELETE, "/social/friends/r-kim"),
        ("undo-blocked-b-max", DELETE, "/social/blocks/b-max"),
    ] {
        let asked = serve(token, method, path, 200, state.clone());
        click(&mut cx, button);
        wait_for(&mut cx, button, |_| asked.calls() == 1);
    }
}

#[gpui::test]
fn a_username_is_added_and_a_wrong_one_stays_to_be_corrected(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "adds";
    let _friends = serve_friends(token, &samples::no_friends());
    let (page, mut cx) = page(token, &["social"], "no-friends", dir.path(), cx);
    let typed = |cx: &mut VisualTestContext| {
        page.read_with(cx, |page, cx| page.username.read(cx).value().to_string())
    };
    // Nothing to add.
    click(&mut cx, "add-friend");
    assert!(!cx.update(|_, cx| InFlight::<Op>::is_any(cx, |_| true)));

    let mut refused = stand_in().mock(|when, then| {
        when.method(POST)
            .path("/social/friends")
            .header("authorization", format!("Bearer {token}"));
        then.status(404)
            .header("X-Quadrant-Error-Code", "account_not_found");
    });
    click(&mut cx, "friend-name");
    cx.simulate_input("@nobody");
    press_keys("enter", &mut cx);
    wait_for(&mut cx, "the refusal", |cx| {
        cx.update(|_, cx| snackbar::text(cx)) == Some(t("errorPersonMissing"))
    });
    assert_eq!(typed(&mut cx), "@nobody");
    refused.delete();

    let added = stand_in().mock(|when, then| {
        when.method(POST)
            .path("/social/friends")
            .header("authorization", format!("Bearer {token}"))
            .json_body(json!({ "username": "sam" }));
        then.status(200).json_body(json!({ "state": "requested" }));
    });
    page.update_in(&mut cx, |page, window, cx| {
        let input = page.username.clone();
        input.update(cx, |input, cx| input.set_value(" sam ", window, cx));
    });
    click(&mut cx, "add-friend");
    wait_for(&mut cx, "the request", |cx| {
        cx.update(|_, cx| snackbar::text(cx)) == Some(t("friendRequested"))
    });
    assert_eq!(added.calls(), 1);
    assert_eq!(typed(&mut cx), "");

    // The next name is typed before the answer comes.
    let type_in = |name: &'static str, cx: &mut VisualTestContext| {
        page.update_in(cx, |page, window, cx| {
            let input = page.username.clone();
            input.update(cx, |input, cx| input.set_value(name, window, cx));
        });
    };
    type_in("sam", &mut cx);
    page.update(&mut cx, |page, cx| page.add(cx));
    type_in("dana", &mut cx);
    wait_for(&mut cx, "the answer", |cx| {
        added.calls() == 2 && test_app::has_answers(cx)
    });
    assert_eq!(typed(&mut cx), "dana");
}

/// A refreshed token is no other account.
#[gpui::test]
fn the_next_account_sees_none_of_the_last_ones_friends(cx: &mut TestAppContext) {
    use quadrant_core::events::HostEvent;

    let dir = tempfile::tempdir().unwrap();
    let _friends = serve_friends("first", &samples::friends());
    let (_, mut cx) = page("first", &["social"], "friend-f-sam", dir.path(), cx);
    let mut next = serve("second", GET, "/social/friends", 400, json!({}));
    let changes = |login: Option<&str>, cx: &mut VisualTestContext| {
        let host = cx.update(|_, cx| Backend::global(cx).host());
        test_support::sign_in(&host, "second").unwrap();
        if let Some(login) = login {
            host.set_config_value("lastLogin", login.into()).unwrap();
        }
        crate::events::report(HostEvent::AccountChanged, cx);
        wait_for(cx, "the answer", test_app::has_answers);
    };
    changes(None, &mut cx);
    assert!(is_there("friend-f-sam", &mut cx));
    changes(Some("another"), &mut cx);
    assert!(!is_there("friend-f-sam", &mut cx));
    wait_for(&mut cx, "the failure", |cx| is_there("friends-again", cx));
    next.delete();
}

#[gpui::test]
fn to_remove_or_block_asks_first(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "asks";
    let _friends = serve_friends(token, &samples::friends());
    let (_, mut cx) = page(token, &["social"], "friend-f-sam", dir.path(), cx);
    let removed = serve(token, DELETE, "/social/friends/f-dana", 200, json!({}));
    let blocked = stand_in().mock(|when, then| {
        when.method(POST)
            .path("/social/blocks")
            .header("authorization", format!("Bearer {token}"))
            .json_body(json!({ "friend_id": "f-dana" }));
        then.status(200).json_body(json!({}));
    });
    for (entry, asked, other) in [
        ("remove-friend", &removed, &blocked),
        ("block-person", &blocked, &removed),
    ] {
        let others = other.calls();
        click(&mut cx, "menu-f-dana");
        click(&mut cx, entry);
        click(&mut cx, "cancel");
        wait_for(&mut cx, "the dialog to go", |cx| {
            cx.update(|window, cx| !window.has_active_dialog(cx))
        });
        assert_eq!(asked.calls(), 0);
        click(&mut cx, "menu-f-dana");
        click(&mut cx, entry);
        click(&mut cx, "confirm");
        wait_for(&mut cx, entry, |_| asked.calls() == 1);
        assert_eq!(other.calls(), others);
    }
    // Who asks can only be blocked.
    wait_for(&mut cx, "the friends", test_app::has_answers);
    click(&mut cx, "menu-r-ada");
    wait_for(&mut cx, "the menu", |cx| is_there("block-person", cx));
    assert!(!is_there("remove-friend", &mut cx));
}

#[gpui::test]
fn a_failure_offers_another_try(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "fails";
    let mut fails = serve(token, GET, "/social/friends", 400, json!({}));
    let (_, mut cx) = page(token, &["social"], "friends-again", dir.path(), cx);
    wait_for(&mut cx, "the failure", |cx| {
        fails.calls() > 0 && test_app::has_answers(cx)
    });
    fails.delete();
    let _friends = serve_friends(token, &samples::no_friends());
    click(&mut cx, "friends-again");
    wait_for(&mut cx, "the friends", |cx| is_there("no-friends", cx));
}

#[gpui::test]
fn an_open_page_asks_again_and_a_left_one_does_not(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "looks";
    let friends = serve_friends(token, &samples::no_friends());
    let (page, mut cx) = page(token, &["social"], "no-friends", dir.path(), cx);
    wait_for(&mut cx, "the friends", test_app::has_answers);
    let once = friends.calls();
    cx.executor().advance_clock(LOOK_AGAIN);
    wait_for(&mut cx, "the next question", |_| {
        friends.calls() == once + 1
    });
    wait_for(&mut cx, "its answer", test_app::has_answers);
    page.update(&mut cx, |page, _| page.hidden());
    cx.executor().advance_clock(LOOK_AGAIN * 2);
    wait_for(&mut cx, "nothing", test_app::has_answers);
    assert_eq!(friends.calls(), once + 1);
}

#[gpui::test]
fn streamer_mode_numbers_people(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
    let sam = &samples::friends().friends[1].person;
    let shown = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| (person::name(sam, cx), person::username(sam, cx)))
    };
    assert_eq!(shown(&mut cx), ("Sam".into(), Some("sam".into())));
    cx.update(|_, cx| {
        let prefs = Prefs::global(cx).clone();
        Prefs {
            streamer_mode: true,
            ..prefs
        }
        .apply(cx)
    });
    let hidden = t_with("hiddenPerson", &[("number", "1")]);
    assert_eq!(shown(&mut cx), (hidden.clone(), None));
    assert_eq!(shown(&mut cx), (hidden, None));
}

#[cfg(target_os = "linux")]
#[test]
fn the_page_fits_every_window() {
    test_app::at_every_size(|locale, width| {
        let mut cx = test_app::with_real_text();
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) =
            test_app::open_showing(&["social"], dir.path(), &mut cx, FriendsPage::new);
        cx.simulate_resize(gpui::size(width, gpui::px(2000.)));
        cx.update(|_, cx| {
            let list = FriendList::global(cx);
            list.update(cx, |list, cx| list.preview(samples::friends(), cx));
        });
        test_app::at_rest(&mut cx);
        let panel = cx.debug_bounds("friends").unwrap();
        for part in [
            "add-friend",
            "menu-r-ada",
            "menu-f-sam",
            "undo-sent-r-kim",
            "undo-blocked-b-max",
        ] {
            let part = cx.debug_bounds(part).expect(part);
            assert!(
                part.right() <= panel.right() && part.left() >= panel.left(),
                "{locale:?} at {width}"
            );
        }
    });
}

#[cfg(feature = "launcher")]
mod playing {
    use quadrant_core::{account::play::JoinBy, error::ErrorCode, settings::PLAY_DIRECTLY};
    use quadrant_host::play_together::{WayTaken, hosting::HostStep, joining::JoinStep};

    use super::*;
    use crate::play_together::Together;

    const ALL: &[&str] = &["launcher", "social", "p2p"];

    #[gpui::test]
    fn worlds_come_first_with_the_way_into_them(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let _friends = serve_friends("worlds", &samples::friends());
        let (_, mut cx) = page("worlds", ALL, "friend-f-sam", dir.path(), cx);
        assert!(is_there("join-f-sam", &mut cx));
        let mut top = |part: &'static str| cx.debug_bounds(part).unwrap().top();
        assert!(top("friend-f-sam") < top("friend-f-dana"), "Sam plays");
        assert!(!is_there("worlds", &mut cx));
        let show = |worlds, hosting, joining, cx: &mut VisualTestContext| {
            cx.update(|_, cx| {
                Together::global(cx)
                    .update(cx, |this, cx| this.preview(worlds, hosting, joining, cx))
            });
            test_app::at_rest(cx);
        };
        let hosting = samples::hosting("isles", HostStep::Open(samples::open_session()));
        let asking = samples::joining(JoinStep::Asking);
        let world = vec![samples::world("isles")];
        show(world, Some(hosting), Some(asking), &mut cx);
        for part in ["own-world-isles", "show-world-j-sam", "leave-j-sam"] {
            assert!(is_there(part, &mut cx), "{part}");
        }
        assert!(!is_there("join-f-sam", &mut cx), "they are on the way");

        let instance = "isles".to_string();
        let mut playing = samples::joining(JoinStep::Playing { instance });
        for (way, part) in [
            (WayTaken::Direct, "plays-directly"),
            (WayTaken::Relay, "plays-through-server"),
        ] {
            playing.way = Some(way);
            show(Vec::new(), None, Some(playing.clone()), &mut cx);
            assert!(is_there(part, &mut cx), "the dialog is closed by now");
        }
        assert!(is_there("leave-j-sam", &mut cx));
        assert!(!is_there("show-world-j-sam", &mut cx));

        let ended = samples::joining(JoinStep::Ended(ErrorCode::PlayOver));
        show(Vec::new(), None, Some(ended), &mut cx);
        assert!(!is_there("worlds", &mut cx));
        assert!(is_there("join-f-sam", &mut cx), "another try");
    }

    #[gpui::test]
    fn a_code_or_a_link_leads_into_a_world(cx: &mut TestAppContext) {
        use quadrant_core::links::PlayCode;

        let dir = tempfile::tempdir().unwrap();
        let _friends = serve_friends("code", &samples::no_friends());
        let (page, mut cx) = page("code", ALL, "no-friends", dir.path(), cx);
        let host = cx.update(|_, cx| crate::backend::Backend::global(cx).host());
        let asks =
            |cx: &mut VisualTestContext| cx.update(|window, cx| window.has_active_dialog(cx));
        let typed = |cx: &mut VisualTestContext| {
            page.read_with(cx, |page, cx| page.code.read(cx).value().to_string())
        };
        click(&mut cx, "play-code-field");
        cx.simulate_input("K7QM2");
        press_keys("enter", &mut cx);
        let said = cx.update(|_, cx| snackbar::text(cx));
        assert_eq!(said, Some(t("errorPlayCodeUnknown")));
        assert_eq!(typed(&mut cx), "K7QM2");
        assert!(!asks(&mut cx));

        // Whoever cancels the question how to connect can go on with the code.
        let code = PlayCode::parse("K7QM2XW9RT").unwrap();
        click(&mut cx, "play-code-field");
        cx.simulate_input("XW9RT");
        press_keys("enter", &mut cx);
        wait_for(&mut cx, "the question", |cx| is_there("play-way", cx));
        click(&mut cx, "cancel");
        wait_for(&mut cx, "the question to go", |cx| !asks(cx));
        assert_eq!(typed(&mut cx), "K7QM2XW9RT");

        host.change_settings(|values| PLAY_DIRECTLY.write(values, false))
            .unwrap();
        let link = code.link();
        for (typed_in, button) in [("k7qm2-xw9rt", false), (link.as_str(), true)] {
            page.update_in(&mut cx, |page, window, cx| {
                let input = page.code.clone();
                let text = typed_in.to_string();
                input.update(cx, |input, cx| input.set_value(text, window, cx));
            });
            if button {
                click(&mut cx, "join-by-code");
            } else {
                click(&mut cx, "play-code-field");
                press_keys("enter", &mut cx);
            }
            wait_for(&mut cx, "the dialog", asks);
            let ways = cx.update(|_, cx| Together::global(cx).read(cx).way());
            assert_eq!(ways, Some(JoinBy::Code(code.clone())));
            assert_eq!(typed(&mut cx), "");
            cx.update(|window, cx| window.close_all_dialogs(cx));
            test_app::at_rest(&mut cx);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_code_fits_every_window() {
        test_app::at_every_size(|locale, width| {
            let mut cx = test_app::with_real_text();
            let dir = tempfile::tempdir().unwrap();
            let (_, mut cx) = test_app::open_showing(ALL, dir.path(), &mut cx, FriendsPage::new);
            cx.simulate_resize(gpui::size(width, gpui::px(2000.)));
            test_app::at_rest(&mut cx);
            let friends = cx.debug_bounds("friends").unwrap();
            let join = cx.debug_bounds("join-by-code").unwrap();
            assert!(join.right() <= friends.right(), "{locale:?} at {width}");
        });
    }
}
