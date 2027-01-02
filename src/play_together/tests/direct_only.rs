//! What is asked about a world whose game the server lets through its relay or
//! doesn't, and what is sent after it.

use httpmock::{Method::POST, Mock};
use serde_json::json;

use super::*;

const HOSTS_DIRECTLY: &str = "Host { instance: \"isles\", agrees: true }";
const JOINS_DIRECTLY: &str = "Join { by: Session(\"s-sam\"), agrees: true }";

type Begin = fn(&mut Window, &mut App);

/// Both ways to begin, and what each starts without an agreement and with one.
const WAYS: [(Begin, &str, &str); 2] = [
    (invites, HOSTS, HOSTS_DIRECTLY),
    (joins, JOINS, JOINS_DIRECTLY),
];

/// The answer to somebody who looks, for the account of `token`.
fn looks(token: &str, relayed: bool) -> Mock<'static> {
    test_app::stand_in().mock(|when, then| {
        when.method(POST)
            .path("/play/look")
            .header("authorization", format!("Bearer {token}"));
        then.status(200).json_body(json!({ "relayed": relayed }));
    })
}

/// Lets in who comes `directly`, or refuses everybody else.
fn answers_joins(token: &str, directly: bool) -> Mock<'static> {
    test_app::stand_in().mock(|when, then| {
        when.method(POST)
            .path("/play/joins")
            .header("authorization", format!("Bearer {token}"))
            .is_true(move |request| request.body_string().contains("endpoint_id") == directly);
        if directly {
            then.status(200).json_body(json!({
                "id": "j", "session_id": "s-sam", "state": "asking",
                "host": { "username": "sam", "display_name": "Sam" }, "world_name": "Isles",
                "minecraft_version": "1.21.1", "loader": "Fabric", "pack_name": null,
                "mod_count": 0, "relayed": false,
            }));
        } else {
            then.status(409)
                .header("X-Quadrant-Error-Code", "play_direct_only")
                .body("This world only works with direct connections");
        }
    })
}

fn answers(directly: bool, cx: &mut VisualTestContext) {
    let host = cx.update(|_, cx| Backend::global(cx).host());
    host.change_settings(|values| PLAY_DIRECTLY.write(values, directly))
        .unwrap();
}

fn until(part: &'static str, cx: &mut VisualTestContext) {
    wait_for(cx, part, |cx| is_there(part, cx));
    at_rest(cx);
}

fn until_gone(part: &'static str, cx: &mut VisualTestContext) {
    wait_for(cx, part, |cx| {
        at_rest(cx);
        !is_there(part, cx)
    });
}

/// Takes over from the host that the server refused to let the user join.
fn hears_the_refusal(cx: &mut VisualTestContext) {
    let host = cx.update(|_, cx| Backend::global(cx).host());
    wait_for(cx, "the refusal", |_| {
        let step = host.joining().map(|joining| joining.step);
        matches!(step, Some(JoinStep::Ended(ErrorCode::PlayDirectOnly)))
    });
    wait_for(cx, "the end of the request", test_app::has_answers);
    cx.update(|_, cx| follow_host(cx));
}

fn close_all(cx: &mut VisualTestContext) {
    cx.update(|window, cx| window.close_all_dialogs(cx));
    at_rest(cx);
}

#[gpui::test]
fn a_world_without_the_relay_has_a_question_of_its_own(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "looks-before";
    let mut cx = open_as(token, dir.path(), cx);
    cx.update(|window, _| window.activate_window());
    show(None, None, &mut cx);
    for (begin, op, directly) in WAYS {
        forget_the_answer(&mut cx);
        // What the relay may carry is asked about as ever.
        let mut look = looks(token, true);
        cx.update(begin);
        until("play-way", &mut cx);
        assert!(!is_there("play-only-direct", &mut cx));
        assert_eq!(look.calls(), 1);
        close_all(&mut cx);
        look.delete();

        let mut look = looks(token, false);
        let asked = |cx: &mut VisualTestContext| {
            cx.update(begin);
            until("play-only-direct", cx);
            assert!(!is_there("play-way", cx));
        };
        asked(&mut cx);
        let enters = runs_after(|cx| press_keys("enter enter", cx), &mut cx);
        assert!(enters.is_empty(), "a stray Enter agreed");
        assert!(is_there("play-only-direct", &mut cx));
        click(&mut cx, "way-always");
        assert!(runs("cancel", &mut cx).is_empty());
        wait_for(&mut cx, "the question to go", |cx| !asks(cx));
        assert_eq!(answered(&mut cx), None);

        asked(&mut cx);
        assert_eq!(runs("confirm", &mut cx), [directly]);
        assert_eq!(answered(&mut cx), None, "it was for this world alone");
        close_all(&mut cx);

        asked(&mut cx);
        // By the keyboard, too.
        let ran = runs_after(|cx| press_keys("tab enter tab enter", cx), &mut cx);
        assert_eq!(ran, [directly]);
        assert_eq!(answered(&mut cx), Some(true));
        close_all(&mut cx);

        // Whoever answered isn't asked, and nobody looks.
        let calls = look.calls();
        for answer in [true, false] {
            answers(answer, &mut cx);
            assert_eq!(runs_after(|cx| cx.update(begin), &mut cx), [op]);
            assert!(!is_there("play-only-direct", &mut cx));
            assert_eq!(answered(&mut cx), Some(answer));
            close_all(&mut cx);
        }
        assert_eq!(look.calls(), calls);
        look.delete();
    }
}

#[gpui::test]
fn a_look_that_fails_opens_and_joins_nothing(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "looks-in-vain";
    let mut cx = open_as(token, dir.path(), cx);
    show(None, None, &mut cx);
    let refuses = |status: u16, code: &str| {
        test_app::stand_in().mock(|when, then| {
            when.method(POST)
                .path("/play/look")
                .header("authorization", format!("Bearer {token}"));
            then.status(status).header("X-Quadrant-Error-Code", code);
        })
    };
    for (begin, _, directly) in WAYS {
        // Another try can't help.
        let mut look = refuses(404, "play_code_unknown");
        let ran = runs_after(|cx| cx.update(begin), &mut cx);
        assert!(ran.is_empty(), "{ran:?}");
        until("look-failed", &mut cx);
        assert!(!is_there("cancel", &mut cx));
        assert!(runs("confirm", &mut cx).is_empty());
        until_gone("look-failed", &mut cx);
        look.delete();

        let mut look = refuses(503, "later");
        cx.update(begin);
        until("look-failed", &mut cx);
        assert!(is_there("cancel", &mut cx));
        look.delete();
        let mut look = looks(token, false);
        assert!(runs("confirm", &mut cx).is_empty());
        until("play-only-direct", &mut cx);
        assert_eq!(runs("confirm", &mut cx), [directly]);
        close_all(&mut cx);
        look.delete();
    }
    assert_eq!(answered(&mut cx), None);
}

/// A no stays one, and is asked about only where it leads nowhere.
#[gpui::test]
fn who_said_no_is_asked_once_the_server_refuses(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "said-no";
    let mut cx = open_as(token, dir.path(), cx);
    let (refused, joined) = (answers_joins(token, false), answers_joins(token, true));
    answers(false, &mut cx);
    let sent = || (refused.calls(), joined.calls());

    cx.update(joins);
    hears_the_refusal(&mut cx);
    until("play-only-direct", &mut cx);
    assert_eq!(sent(), (1, 0));
    // Without it there is nothing but to try again, which asks.
    click(&mut cx, "cancel");
    until_gone("play-only-direct", &mut cx);
    assert!(is_there("guest-ended", &mut cx));
    assert!(runs("confirm", &mut cx).is_empty());
    until("play-only-direct", &mut cx);
    assert_eq!(sent(), (1, 0));

    assert_eq!(runs("confirm", &mut cx), [JOINS_DIRECTLY]);
    wait_for(&mut cx, "the place", |_| sent() == (1, 1));
    assert_eq!(answered(&mut cx), Some(false));
    close_all(&mut cx);

    // Trying again in the same world doesn't ask again.
    let lost = JoinStep::Ended(ErrorCode::PlayNoDirectWay);
    show(None, Some(samples::joining(lost)), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    assert_eq!(runs("confirm", &mut cx), [JOINS_DIRECTLY]);
    close_all(&mut cx);

    // Who was in a world that lost the relay isn't asked until they try again.
    cx.update(|_, cx| guest::start(JoinBy::Session("s-sam".into()), false, cx));
    wait_for(&mut cx, "the refusal", |_| sent().0 == 2);
    wait_for(&mut cx, "the answer", test_app::has_answers);
    let out = JoinStep::Ended(ErrorCode::PlayDirectOnly);
    show(None, Some(samples::joining(out)), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    assert!(!is_there("play-only-direct", &mut cx));
    assert!(runs("confirm", &mut cx).is_empty());
    until("play-only-direct", &mut cx);
}

/// Between the question and the answer, the world can lose the relay.
#[gpui::test]
fn the_other_question_follows_when_the_server_changes_its_mind(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let token = "changes-its-mind";
    let mut cx = open_as(token, dir.path(), cx);
    let _looks = looks(token, true);
    let (refused, joined) = (answers_joins(token, false), answers_joins(token, true));
    cx.update(joins);
    until("play-way", &mut cx);
    click(&mut cx, "way-server");
    click(&mut cx, "confirm");
    hears_the_refusal(&mut cx);
    until("play-only-direct", &mut cx);
    assert_eq!((refused.calls(), joined.calls()), (1, 0));
    assert_eq!(runs("confirm", &mut cx), [JOINS_DIRECTLY]);
    assert_eq!(answered(&mut cx), Some(false));
}

#[gpui::test]
fn the_host_is_asked_and_agrees_for_this_world(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    answers(false, &mut cx);
    show(None, None, &mut cx);
    assert_eq!(runs_after(|cx| cx.update(invites), &mut cx), [HOSTS]);
    let refused = || Some(HostStep::Ended(ErrorCode::PlayDirectOnly));
    show(refused(), None, &mut cx);
    until("play-only-direct", &mut cx);
    click(&mut cx, "cancel");
    until_gone("play-only-direct", &mut cx);
    show(refused(), None, &mut cx);
    assert!(!is_there("play-only-direct", &mut cx), "it was asked again");
    assert!(runs("host-again", &mut cx).is_empty());
    until("play-only-direct", &mut cx);
    assert_eq!(runs("confirm", &mut cx), [HOSTS_DIRECTLY]);
    assert_eq!(answered(&mut cx), Some(false));

    let lost = HostStep::Ended(ErrorCode::PlayNoDirectWay);
    show(Some(lost), None, &mut cx);
    assert_eq!(runs("host-again", &mut cx), [HOSTS_DIRECTLY]);
    // Another world of the same game is another question.
    cx.update(|_, cx| {
        let mut world = samples::world(INSTANCE);
        world.port += 1;
        Together::global(cx).update(cx, |this, cx| {
            this.preview(vec![world], None, None, cx);
        });
    });
    at_rest(&mut cx);
    assert_eq!(runs("host-again", &mut cx), [HOSTS]);
}

/// All that it says is in sight at once, and so is what it is for.
#[cfg(target_os = "linux")]
#[test]
fn the_question_fits_the_smallest_window() {
    for &locale in crate::i18n::Locale::all() {
        crate::i18n::tests::in_locale(locale, || {
            let token = "reads-it-all";
            let _look = looks(token, false);
            let mut cx = test_app::with_real_text();
            let dir = tempfile::tempdir().unwrap();
            let mut cx = open_as(token, dir.path(), &mut cx);
            let height = gpui::px(500.);
            cx.simulate_resize(gpui::size(gpui::px(800.), height));
            show(None, None, &mut cx);
            cx.update(joins);
            until("play-only-direct", &mut cx);
            let part =
                |part: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(part).expect(part);
            let (seen, always) = (
                part("play-only-direct", &mut cx),
                part("way-always", &mut cx),
            );
            assert!(seen.top() >= gpui::px(0.), "{locale:?}");
            assert!(always.bottom() <= seen.bottom(), "{locale:?}");
            assert!(part("confirm", &mut cx).bottom() <= height, "{locale:?}");
        });
    }
}
