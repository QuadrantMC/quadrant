use std::path::Path;

use gpui::{TestAppContext, VisualTestContext};
use gpui_component::WindowExt as _;
use quadrant_core::{
    account::social::Friends,
    events::{PlayingAs, RunningGame},
    settings::PLAY_DIRECTLY,
};
use quadrant_host::{
    launcher::InstanceState,
    play_together::{WayTaken, joining::PackHere},
};

use super::*;
use crate::{
    instances::Instances,
    ops::InFlight,
    pages::{EntryTab, ModpacksPage},
    social::{friends::FriendList, samples},
    test_app::{self, at_rest, click, click_meanwhile, press_at, press_keys, wait_for},
};

mod direct_only;

const ALL: &[&str] = &["launcher", "social", "p2p"];
const INSTANCE: &str = "isles";
const HOSTS: &str = "Host { instance: \"isles\", agrees: false }";
const JOINS: &str = "Join { by: Session(\"s-sam\"), agrees: false }";

/// With an API that knows nothing of worlds that only go directly.
fn open(dir: &Path, cx: &mut TestAppContext) -> VisualTestContext {
    open_as("plays-together", dir, cx)
}

fn open_as(token: &str, dir: &Path, cx: &mut TestAppContext) -> VisualTestContext {
    let (_, mut cx) = test_app::open_showing(ALL, dir, cx, |_, _| gpui::Empty);
    let host = cx.update(|_, cx| Backend::global(cx).host());
    quadrant_host::test_support::sign_in(&host, token).unwrap();
    cx
}

/// Shows these as if the host had them, with the world open.
fn show(hosting: Option<HostStep>, joining: Option<Joining>, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        let hosting = hosting.map(|step| samples::hosting(INSTANCE, step));
        let worlds = vec![samples::world(INSTANCE)];
        Together::global(cx).update(cx, |this, cx| this.preview(worlds, hosting, joining, cx));
    });
    at_rest(cx);
}

fn has_friends(friends: Friends, cx: &mut VisualTestContext) {
    cx.update(|_, cx| {
        FriendList::global(cx).update(cx, |list, cx| list.preview(friends, cx));
    });
}

fn is_there(part: &'static str, cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds(part).is_some()
}

fn asks(cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| window.has_active_dialog(cx))
}

fn said(cx: &mut VisualTestContext) -> Option<SharedString> {
    cx.update(|_, cx| snackbar::text(cx))
}

/// The ops that a press of the button `press` starts, as they are printed.
fn runs(press: &'static str, cx: &mut VisualTestContext) -> Vec<String> {
    runs_after(|cx| click(cx, press), cx)
}

fn runs_after(press: impl Fn(&mut VisualTestContext), cx: &mut VisualTestContext) -> Vec<String> {
    use std::{cell::RefCell, rc::Rc};
    let ran = Rc::new(RefCell::new(Vec::new()));
    let heard = ran.clone();
    let following = cx.update(|_, cx| {
        let ops = InFlight::<Op>::global(cx);
        cx.subscribe(&ops, move |_, ended: &ops::Ended<Op>, _| {
            heard.borrow_mut().push(format!("{:?}", ended.op));
        })
    });
    press(cx);
    wait_for(cx, "what it started", test_app::has_answers);
    drop(following);
    ran.take()
}

/// How the user said they want to connect, if they did.
fn answered(cx: &mut VisualTestContext) -> Option<bool> {
    let host = cx.update(|_, cx| Backend::global(cx).host());
    let values = host.config_values().unwrap();
    values
        .contains_key(PLAY_DIRECTLY.key)
        .then(|| PLAY_DIRECTLY.read(&values))
}

fn forget_the_answer(cx: &mut VisualTestContext) {
    let host = cx.update(|_, cx| Backend::global(cx).host());
    host.change_settings(|values| {
        values.remove(PLAY_DIRECTLY.key);
        // As whoever hosted before the question has it.
        values.insert("hostedAWorld".into(), true.into());
    })
    .unwrap();
}

fn invites(window: &mut Window, cx: &mut App) {
    host::open(INSTANCE, window, cx)
}

fn joins(window: &mut Window, cx: &mut App) {
    guest::join(JoinBy::Session("s-sam".into()), window, cx)
}

#[gpui::test]
fn whoever_plays_together_says_first_how_to_connect(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    cx.update(|window, _| window.activate_window());
    show(None, None, &mut cx);
    type Begin = fn(&mut Window, &mut App);
    let ways: [(Begin, _); 2] = [(invites, HOSTS), (joins, JOINS)];
    for (begin, op) in ways {
        for (choice, directly) in [("way-direct", true), ("way-server", false)] {
            forget_the_answer(&mut cx);
            let asked = |cx: &mut VisualTestContext| {
                cx.update(begin);
                wait_for(cx, "the question", |cx| is_there("play-way", cx));
                at_rest(cx);
            };
            asked(&mut cx);
            assert!(runs("confirm", &mut cx).is_empty(), "nothing is picked");
            assert!(runs_after(|cx| press_keys("enter enter", cx), &mut cx).is_empty());
            assert!(is_there("play-way", &mut cx));
            click(&mut cx, choice);
            assert!(runs("cancel", &mut cx).is_empty());
            wait_for(&mut cx, "the question to go", |cx| !asks(cx));
            assert_eq!(answered(&mut cx), None);

            asked(&mut cx);
            click(&mut cx, choice);
            assert_eq!(runs("confirm", &mut cx), [op]);
            assert_eq!(answered(&mut cx), Some(directly));
            cx.update(|window, cx| window.close_all_dialogs(cx));
            at_rest(&mut cx);

            assert_eq!(runs_after(|cx| cx.update(begin), &mut cx), [op]);
            assert!(!is_there("play-way", &mut cx), "it was asked again");
            cx.update(|window, cx| window.close_all_dialogs(cx));
            at_rest(&mut cx);
        }
    }
}

#[gpui::test]
fn the_keyboard_picks_how_to_connect(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    cx.update(|window, _| window.activate_window());
    show(None, None, &mut cx);
    for (keys, directly) in [
        ("tab enter tab tab enter", true),
        ("tab enter enter", true),
        ("tab tab space tab enter", false),
        // Enter on the other choice picks that one.
        ("tab enter tab enter enter", false),
    ] {
        forget_the_answer(&mut cx);
        cx.update(joins);
        wait_for(&mut cx, "the question", |cx| is_there("play-way", cx));
        at_rest(&mut cx);
        let ran = runs_after(|cx| press_keys(keys, cx), &mut cx);
        assert_eq!(ran, [JOINS], "{keys}");
        assert_eq!(answered(&mut cx), Some(directly));
        cx.update(|window, cx| window.close_all_dialogs(cx));
        at_rest(&mut cx);
    }
}

#[gpui::test]
fn only_the_last_press_asks_how_to_connect(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    show(None, None, &mut cx);
    cx.update(|window, cx| {
        invites(window, cx);
        joins(window, cx);
    });
    wait_for(&mut cx, "the question", |cx| is_there("play-way", cx));
    // A link can come in over it.
    cx.update(joins);
    at_rest(&mut cx);
    click(&mut cx, "cancel");
    wait_for(&mut cx, "the only question to go", |cx| !asks(cx));
}

/// The host would read an answer that isn't there as a no.
#[gpui::test]
fn an_answer_that_cant_be_kept_stops_nobody(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    show(None, None, &mut cx);
    cx.update(joins);
    wait_for(&mut cx, "the question", |cx| is_there("play-way", cx));
    click(&mut cx, "way-direct");
    let config = dir.path().join("data/config.json");
    std::fs::remove_file(&config).unwrap();
    std::fs::create_dir(&config).unwrap();
    let ran = runs("confirm", &mut cx);
    assert_eq!(ran, [JOINS]);
    assert!(config.is_dir(), "it was kept after all");
}

#[gpui::test]
fn the_guest_sees_which_way_the_game_goes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    show(None, None, &mut cx);
    cx.update(guest::show);
    let ready = || JoinStep::Ready(samples::plan(PackHere::Same));
    let plays = JoinStep::Playing {
        instance: INSTANCE.into(),
    };
    for (step, address) in [
        (ready(), None),
        (ready(), Some("127.0.0.1:50123".to_string())),
        (plays, None),
    ] {
        for (way, direct, server, lost) in [
            (None, false, false, false),
            (Some(WayTaken::Direct), true, false, false),
            (Some(WayTaken::Relay), false, true, false),
            (Some(WayTaken::Lost), false, false, true),
        ] {
            let mut joining = samples::joining(step.clone());
            (joining.address, joining.way) = (address.clone(), way);
            show(None, Some(joining), &mut cx);
            assert_eq!(is_there("plays-directly", &mut cx), direct);
            assert_eq!(is_there("plays-through-server", &mut cx), server);
            assert_eq!(is_there("direct-is-lost", &mut cx), lost);
        }
    }
}

/// Both choices are in sight at once, or the one that is would be the one taken.
/// So is what the question says of changing it later.
#[cfg(target_os = "linux")]
#[test]
fn the_question_fits_the_smallest_window() {
    for &locale in crate::i18n::Locale::all() {
        crate::i18n::tests::in_locale(locale, || {
            let mut cx = test_app::with_real_text();
            let dir = tempfile::tempdir().unwrap();
            let mut cx = open(dir.path(), &mut cx);
            let height = gpui::px(500.);
            cx.simulate_resize(gpui::size(gpui::px(800.), height));
            show(None, None, &mut cx);
            cx.update(invites);
            wait_for(&mut cx, "the question", |cx| is_there("play-way", cx));
            at_rest(&mut cx);
            let part =
                |part: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(part).expect(part);
            let seen = part("play-way", &mut cx);
            let (direct, server) = (part("way-direct", &mut cx), part("way-server", &mut cx));
            assert!(seen.top() >= gpui::px(0.), "{locale:?}");
            assert!(direct.top() >= seen.top(), "{locale:?}");
            let later = part("way-later", &mut cx);
            assert!(server.bottom() <= later.top(), "{locale:?}");
            assert!(
                later.bottom() <= seen.bottom(),
                "{locale:?}: {later:?} {seen:?}"
            );
            assert!(part("confirm", &mut cx).bottom() <= height, "{locale:?}");
        });
    }
}

#[gpui::test]
fn the_host_sees_everybody_and_answers_them(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    cx.simulate_resize(gpui::size(gpui::px(1000.), gpui::px(1400.)));
    has_friends(samples::friends(), &mut cx);
    show(Some(HostStep::Opening), None, &mut cx);
    cx.update(|window, cx| host::show(samples::world(INSTANCE), window, cx));
    at_rest(&mut cx);
    assert!(!is_there("play-code", &mut cx));

    let session = samples::open_session();
    show(Some(HostStep::Open(session.clone())), None, &mut cx);
    let mut top = |part: &'static str| cx.debug_bounds(part).expect(part).top();
    assert!(top("guest-g-dana") < top("play-code"), "who asks is first");
    assert!(top("play-code") < top("guest-g-sam"));
    assert!(top("guest-g-sam") < top("guest-g-kim"));
    assert!(top("guest-g-kim") < top("guest-g-max"));
    assert!(top("guest-g-max") < top("invite-friend-f-olena"));
    assert!(!is_there("invite-friend-f-sam", &mut cx), "Sam is in");
    assert!(!is_there("host-lost", &mut cx));

    click(&mut cx, "copy-play-link");
    let copied = cx.read_from_clipboard().and_then(|it| it.text());
    assert_eq!(copied, Some(session.code.link()));

    for (press, op) in [
        ("seen-by-friends", "Show(Friends)"),
        (
            "accept-guest-g-dana",
            "Answer { guest: \"g-dana\", accept: true }",
        ),
        (
            "refuse-guest-g-dana",
            "Answer { guest: \"g-dana\", accept: false }",
        ),
        (
            "accept-guest-g-max",
            "Answer { guest: \"g-max\", accept: true }",
        ),
        ("take-out-g-sam", "TakeOut(\"g-sam\")"),
        ("invite-friend-f-olena", "Invite(\"f-olena\")"),
        ("stop-hosting", "StopHosting"),
    ] {
        assert_eq!(runs(press, &mut cx), [op]);
        show(Some(HostStep::Open(session.clone())), None, &mut cx);
    }
    // Who sees it now is no change.
    assert!(runs("seen-by-invited", &mut cx).is_empty());

    assert!(!is_there("host-only-direct", &mut cx));
    let mut lost = session;
    (lost.is_connected, lost.relayed) = (false, false);
    show(Some(HostStep::Open(lost)), None, &mut cx);
    assert!(is_there("host-lost", &mut cx));
    assert!(is_there("host-only-direct", &mut cx));
    show(
        Some(HostStep::Ended(ErrorCode::RelayUnreachable)),
        None,
        &mut cx,
    );
    assert!(!is_there("play-code", &mut cx));
    assert_eq!(runs("host-again", &mut cx), [HOSTS]);
}

/// Enter closes the dialog, whatever it has in it.
#[gpui::test]
fn no_stray_enter_stops_hosting(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    cx.update(|window, _| window.activate_window());
    has_friends(samples::friends(), &mut cx);
    let session = HostStep::Open(samples::open_session());
    show(Some(session), None, &mut cx);
    cx.update(|window, cx| host::show(samples::world(INSTANCE), window, cx));
    at_rest(&mut cx);
    assert!(runs_after(|cx| press_keys("enter", cx), &mut cx).is_empty());
    wait_for(&mut cx, "the dialog to go", |cx| !asks(cx));
}

#[gpui::test]
fn what_ends_unseen_is_told(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    let ends = |change, before: (Option<HostStep>, Option<Joining>), cx: &mut _| {
        let (hosting, joining) = before;
        let was = (hosting.is_some(), joining.is_some());
        show(hosting, joining, cx);
        let before = cx.update(|_, cx| Together::global(cx).read(cx).untold());
        let lost = ErrorCode::RelayUnreachable;
        let hosting = was.0.then_some(HostStep::Ended(lost));
        let joining = was.1.then(|| samples::joining(JoinStep::Ended(lost)));
        show(hosting, joining, cx);
        cx.update(|_, cx| {
            snackbar::show(cx, SnackbarKind::Neutral, "before");
            tell(&change, before, cx)
        });
        said(cx) == Some(describe(ErrorCode::RelayUnreachable.into()))
    };
    let (hosts, joins) = (PlayTogetherChange::Hosting, PlayTogetherChange::Joining);
    let mut elsewhere = samples::joining(JoinStep::Ready(samples::plan(PackHere::Same)));
    elsewhere.address = Some("127.0.0.1:50123".into());
    let opening = || (Some(HostStep::Opening), None);
    assert!(ends(hosts.clone(), opening(), &mut cx));
    assert!(ends(joins.clone(), (None, Some(elsewhere)), &mut cx));
    let asking = samples::joining(JoinStep::Asking);
    assert!(!ends(joins, (None, Some(asking)), &mut cx));

    // Its dialog says so.
    show(Some(HostStep::Opening), None, &mut cx);
    cx.update(|window, cx| host::show(samples::world(INSTANCE), window, cx));
    at_rest(&mut cx);
    assert!(!ends(hosts, opening(), &mut cx));
}

/// The button a guest has for each step, if it can be pressed, and what it does.
#[gpui::test]
fn the_guest_has_one_button_for_what_comes_next(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    let ready = |here| samples::joining(JoinStep::Ready(samples::plan(here)));
    show(None, Some(ready(PackHere::Missing)), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    assert!(is_there("copy-address", &mut cx) && is_there("cancel", &mut cx));
    assert!(!is_there("dialog-notes", &mut cx));
    assert!(runs("confirm", &mut cx)[0].starts_with("Play("));

    for waits in [
        JoinStep::Finding,
        JoinStep::Asking,
        JoinStep::Connecting,
        JoinStep::Installing(samples::plan(PackHere::Missing)),
        JoinStep::Playing {
            instance: INSTANCE.into(),
        },
    ] {
        show(None, Some(samples::joining(waits.clone())), &mut cx);
        assert!(runs("confirm", &mut cx).is_empty(), "{waits:?}");
        assert!(asks(&mut cx), "{waits:?} can't be confirmed away");
    }

    show(None, Some(ready(PackHere::Changed)), &mut cx);
    assert!(is_there("changes-are-lost", &mut cx));
    let mut plan = samples::plan(PackHere::Same);
    plan.only_on_host = vec!["mine.jar".into()];
    show(None, Some(samples::joining(JoinStep::Ready(plan))), &mut cx);
    assert!(is_there("only-on-host", &mut cx));
    assert!(!is_there("changes-are-lost", &mut cx));

    let refused = samples::joining(JoinStep::Ended(ErrorCode::PlayRefused));
    show(None, Some(refused), &mut cx);
    assert!(is_there("guest-ended", &mut cx) && !is_there("cancel", &mut cx));
    assert_eq!(runs("confirm", &mut cx), ["Leave"]);
    wait_for(&mut cx, "the dialog to go", |cx| !asks(cx));

    let lost = samples::joining(JoinStep::Ended(ErrorCode::HostUnreachable));
    cx.update(|_, cx| {
        Together::global(cx).update(cx, |this, _| {
            this.joined_by = Some(JoinBy::Session("s-sam".into()));
        })
    });
    show(None, Some(lost), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    assert_eq!(runs("confirm", &mut cx), [JOINS]);
}

#[gpui::test]
fn whoever_cancels_leaves_and_whoever_has_the_address_stays(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    show(None, Some(samples::joining(JoinStep::Asking)), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    assert_eq!(runs("cancel", &mut cx), ["Leave"]);
    wait_for(&mut cx, "the dialog to go", |cx| !asks(cx));

    let plan = samples::plan(PackHere::Same);
    let mut elsewhere = samples::joining(JoinStep::Ready(plan));
    elsewhere.address = Some("127.0.0.1:50123".into());
    show(None, Some(elsewhere.clone()), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    assert!(!is_there("cancel", &mut cx));
    assert!(runs("confirm", &mut cx).is_empty());
    wait_for(&mut cx, "the dialog to go", |cx| !asks(cx));
    cx.update(guest::show);
    at_rest(&mut cx);
    assert!(runs_after(|cx| press_keys("escape", cx), &mut cx).is_empty());
    wait_for(&mut cx, "the dialog to go", |cx| !asks(cx));

    // The address is no dead end.
    for (press, op) in [
        ("play-here", "Play("),
        ("copy-address", "CopyAddress"),
        ("leave-world", "Leave"),
    ] {
        show(None, Some(elsewhere.clone()), &mut cx);
        cx.update(guest::show);
        at_rest(&mut cx);
        assert!(runs(press, &mut cx)[0].starts_with(op), "{press}");
        cx.update(|window, cx| window.close_all_dialogs(cx));
        at_rest(&mut cx);
    }
}

/// The second press of a double click on Join is one outside the dialog.
#[gpui::test]
fn a_press_outside_keeps_the_way_into_a_world(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    show(None, Some(samples::joining(JoinStep::Asking)), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    let size = cx.update(|window, _| window.viewport_size());
    let corner = gpui::point(size.width - gpui::px(10.), size.height - gpui::px(10.));
    assert!(runs_after(|cx| press_at(corner, cx), &mut cx).is_empty());
    assert!(asks(&mut cx));
}

#[gpui::test]
fn enter_goes_on_once_there_is_something_to_confirm(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    cx.update(|window, _| window.activate_window());
    let enter = |cx: &mut VisualTestContext| runs_after(|cx| press_keys("enter", cx), cx);
    let ready = || samples::joining(JoinStep::Ready(samples::plan(PackHere::Missing)));

    // It opens while there is nothing to do yet.
    show(None, Some(samples::joining(JoinStep::Asking)), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    assert!(enter(&mut cx).is_empty());
    assert!(asks(&mut cx), "it took a wait for a no");
    show(None, Some(ready()), &mut cx);
    assert!(enter(&mut cx)[0].starts_with("Play("));

    // And when all is known.
    cx.update(|window, cx| window.close_all_dialogs(cx));
    show(None, Some(ready()), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    assert!(enter(&mut cx)[0].starts_with("Play("));
}

/// What is left of the dialog beside its notes can be reached.
#[cfg(target_os = "linux")]
#[test]
fn the_guests_dialog_fits_the_smallest_window() {
    for &locale in crate::i18n::Locale::all() {
        crate::i18n::tests::in_locale(locale, || {
            let mut cx = test_app::with_real_text();
            let dir = tempfile::tempdir().unwrap();
            let mut cx = open(dir.path(), &mut cx);
            let height = gpui::px(500.);
            cx.simulate_resize(gpui::size(gpui::px(800.), height));
            let mut plan = samples::plan(PackHere::Changed);
            plan.only_on_host = (0..40).map(|n| format!("my-own-mod-{n}.jar")).collect();
            show(None, Some(samples::joining(JoinStep::Ready(plan))), &mut cx);
            cx.update(guest::show);
            at_rest(&mut cx);
            let part =
                |part: &'static str, cx: &mut VisualTestContext| cx.debug_bounds(part).expect(part);
            let parts = part("guest-dialog", &mut cx);
            assert!(part("confirm", &mut cx).bottom() <= height, "{locale:?}");
            assert!(parts.top() >= gpui::px(0.), "{locale:?}");
            assert!(parts.bottom() <= part("dialog-notes", &mut cx).top());
        });
    }
}

/// A dialog about playing together goes with the privilege.
#[gpui::test]
fn what_is_hidden_closes(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (_, mut cx) = test_app::open_showing(&["launcher"], dir.path(), cx, |_, _| gpui::Empty);
    let mut mock = test_app::sign_in("p2p-goes", ALL, &mut cx);
    wait_for(&mut cx, "the privilege", |cx| {
        cx.update(|_, cx| crate::social::can_play_together(cx))
    });
    show(Some(HostStep::Opening), None, &mut cx);
    cx.update(|window, cx| host::show(samples::world(INSTANCE), window, cx));
    at_rest(&mut cx);
    assert!(asks(&mut cx));
    mock.delete();
    let _mock = test_app::sign_in("p2p-goes", &["launcher"], &mut cx);
    wait_for(&mut cx, "the dialog to go", |cx| !asks(cx));
}

#[gpui::test]
fn an_opened_world_offers_to_invite_friends(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    cx.update(|_, cx| offer(samples::world(INSTANCE), cx));
    let text = t_with("worldOpened", &[("name", "Isles")]);
    assert_eq!(said(&mut cx), Some(text));
    // The world is closed again by now.
    cx.update(|window, cx| snackbar::press("inviteFriends", window, cx));
    wait_for(&mut cx, "the answer", |cx| {
        said(cx) == Some(t("errorWorldNotOpen"))
    });
    assert!(!asks(&mut cx));

    // The offer goes with the world, and nothing else does.
    let closes = |cx: &mut VisualTestContext| {
        let instance = INSTANCE.to_string();
        cx.update(|_, cx| heard(&PlayTogetherChange::WorldClosed { instance }, cx));
    };
    cx.update(|_, cx| offer(samples::world(INSTANCE), cx));
    closes(&mut cx);
    assert_eq!(said(&mut cx), None);
    cx.update(|_, cx| {
        offer(samples::world(INSTANCE), cx);
        snackbar::show(cx, SnackbarKind::Neutral, "another");
    });
    closes(&mut cx);
    assert_eq!(said(&mut cx), Some("another".into()));
}

/// The way ends at the server before the app does.
#[gpui::test]
fn quitting_waits_for_the_server_to_hear_of_it(cx: &mut TestAppContext) {
    use httpmock::Method::{DELETE, POST};

    const SLOW: Duration = Duration::from_millis(600);
    let dir = tempfile::tempdir().unwrap();
    let token = "quits-in-a-world";
    let mut vcx = open(dir.path(), cx);
    let bearer = format!("Bearer {token}");
    let server = test_app::stand_in();
    let _joins = server.mock(|when, then| {
        when.method(POST)
            .path("/play/joins")
            .header("authorization", &bearer);
        then.status(200).json_body(serde_json::json!({
            "id": "j-quit", "session_id": "s-quit", "state": "asking",
            "host": { "username": "sam", "display_name": "Sam" }, "world_name": "Isles",
            "minecraft_version": "1.21.1", "loader": "Fabric", "pack_name": null, "mod_count": 0,
        }));
    });
    let leaves = server.mock(|when, then| {
        when.method(DELETE)
            .path("/play/joins/j-quit")
            .header("authorization", &bearer);
        then.status(204).delay(SLOW);
    });
    let host = vcx.update(|_, cx| Backend::global(cx).host());
    quadrant_host::test_support::sign_in(&host, token).unwrap();
    vcx.update(|_, cx| {
        let by = JoinBy::Session("s-quit".into());
        InFlight::start(Op::Join { by, agrees: false }, cx)
    });
    wait_for(&mut vcx, "the question", |_| {
        let joining = host.joining();
        joining.is_some_and(|it| matches!(it.step, JoinStep::Asking))
    });
    let begun = std::time::Instant::now();
    cx.quit();
    assert!(begun.elapsed() >= SLOW, "it didn't wait");
    assert_eq!(leaves.calls(), 1);
}

#[gpui::test]
fn the_page_of_the_running_game_leads_to_the_host_dialog(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let (page, mut cx) = test_app::open_showing(ALL, dir.path(), cx, ModpacksPage::new);
    let id = cx.update(|_, cx| {
        let host = Backend::global(cx).host();
        test_app::make_survival(&host);
        let list = host.launcher().list().unwrap();
        Instances::changed(cx);
        list.instances[0].instance.id().to_string()
    });
    wait_for(&mut cx, "the instance", test_app::has_answers);
    let game = RunningGame {
        started: chrono::Utc::now(),
        player: PlayingAs::Demo,
        minecraft_version: "1.21.1".into(),
        loader: None,
        java: 21,
    };
    cx.update(|_, cx| {
        let mut infos = Backend::global(cx).host().launcher().list().unwrap();
        infos.instances[0].state = InstanceState::Running { game };
        Instances::global(cx).update(cx, |instances, cx| instances.preview(infos, cx));
    });
    page.update_in(&mut cx, |page, window, cx| {
        page.open_instance(id.clone(), EntryTab::Worlds, window, cx)
    });
    at_rest(&mut cx);
    assert!(!is_there("invite-friends", &mut cx));
    cx.update(|_, cx| {
        let worlds = vec![samples::world(&id)];
        Together::global(cx).update(cx, |this, cx| this.preview(worlds, None, None, cx));
    });
    click_meanwhile(&mut cx, "invite-friends");
    wait_for(&mut cx, "the question", asks);
}
