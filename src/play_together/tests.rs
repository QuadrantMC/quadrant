use std::path::Path;

use gpui::{TestAppContext, VisualTestContext};
use gpui_component::WindowExt as _;
use quadrant_core::{
    account::social::Friends,
    events::{PlayingAs, RunningGame},
    settings::HOSTED_A_WORLD,
};
use quadrant_host::{launcher::InstanceState, play_together::joining::PackHere};

use super::*;
use crate::{
    instances::Instances,
    ops::InFlight,
    pages::{EntryTab, ModpacksPage},
    social::{friends::FriendList, samples},
    test_app::{self, at_rest, click, click_meanwhile, wait_for},
};

const ALL: &[&str] = &["launcher", "social", "p2p"];
const INSTANCE: &str = "isles";

fn open(dir: &Path, cx: &mut TestAppContext) -> VisualTestContext {
    test_app::open_showing(ALL, dir, cx, |_, _| gpui::Empty).1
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

/// The ops that `press` starts, as they are printed.
fn runs(press: &'static str, cx: &mut VisualTestContext) -> Vec<String> {
    use std::{cell::RefCell, rc::Rc};
    let ran = Rc::new(RefCell::new(Vec::new()));
    let heard = ran.clone();
    let following = cx.update(|_, cx| {
        let ops = InFlight::<Op>::global(cx);
        cx.subscribe(&ops, move |_, ended: &ops::Ended<Op>, _| {
            heard.borrow_mut().push(format!("{:?}", ended.op));
        })
    });
    click(cx, press);
    wait_for(cx, "what it started", test_app::has_answers);
    drop(following);
    ran.take()
}

#[gpui::test]
fn who_hosts_first_is_told_what_it_means(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let mut cx = open(dir.path(), cx);
    show(None, None, &mut cx);
    let knows = |cx: &mut VisualTestContext| {
        let host = cx.update(|_, cx| Backend::global(cx).host());
        host.setting(&HOSTED_A_WORLD).unwrap()
    };
    let invite = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| host::open(INSTANCE, window, cx));
        wait_for(cx, "a dialog", asks);
    };
    invite(&mut cx);
    assert!(runs("cancel", &mut cx).is_empty());
    wait_for(&mut cx, "the note to go", |cx| !asks(cx));
    assert!(!knows(&mut cx), "it wasn't agreed to");

    invite(&mut cx);
    assert_eq!(runs("confirm", &mut cx), ["Host(\"isles\")"]);
    wait_for(&mut cx, "the note to be remembered", |cx| knows(cx));

    cx.update(|window, cx| window.close_all_dialogs(cx));
    at_rest(&mut cx);
    invite(&mut cx);
    // No note again: the world isn't really open, which only its own dialog says.
    wait_for(&mut cx, "the world's dialog", |cx| {
        is_there("host-again", cx)
    });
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

    let mut lost = session;
    lost.is_connected = false;
    show(Some(HostStep::Open(lost)), None, &mut cx);
    assert!(is_there("host-lost", &mut cx));
    show(
        Some(HostStep::Ended(ErrorCode::RelayUnreachable)),
        None,
        &mut cx,
    );
    assert!(!is_there("play-code", &mut cx));
    assert_eq!(runs("host-again", &mut cx), ["Host(\"isles\")"]);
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
    assert_eq!(runs("confirm", &mut cx), ["Join(Session(\"s-sam\"))"]);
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

    show(None, Some(elsewhere), &mut cx);
    cx.update(guest::show);
    at_rest(&mut cx);
    assert_eq!(runs("leave-world", &mut cx), ["Leave"]);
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
    assert_eq!(said(&mut cx), Some(text.into()));
    // The world is closed again by now.
    cx.update(|window, cx| snackbar::press("inviteFriends", window, cx));
    wait_for(&mut cx, "the answer", |cx| {
        said(cx) == Some(t("errorWorldNotOpen"))
    });
    assert!(!asks(&mut cx));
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
    wait_for(&mut cx, "the note", asks);
}
