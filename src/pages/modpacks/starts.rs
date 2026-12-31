//! The part of the arrow's menu for starting an entry in another way than its
//! Play button does, this one time: with another account, offline, straight into
//! a world or server, or recorded. While its game runs, the programs that look
//! into it.

use gpui::{
    AnyElement, App, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{Icon, h_flex, tooltip::Tooltip};
use quadrant_core::{launcher::destinations::Destination, models::QuickPlay};
use quadrant_host::{
    launcher::{PlayOptions, Profiler},
    minecraft::PlayAs,
};
use uuid::Uuid;

use super::{
    list::Shown,
    main_button::Subject,
    places::{Item, Mark},
    prism::{PrismMenus, menu_item},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    instances::{self, Change, Instances, Players, play},
    launcher,
    ops::{InFlight, Op as _},
    pages::pack_ui::muted,
    snackbar::{self, SnackbarKind},
    theme,
};

/// How many worlds, and how many servers, there are at most. The page of the
/// worlds has the others.
const DESTINATIONS: usize = 2;

/// Reads where the game of `entry` can go straight into, if it has one.
pub fn destinations(entry: &Shown, cx: &mut App) -> Option<Task<Vec<Destination>>> {
    if !launcher::can_play(cx) {
        return None;
    }
    // An account may have come to this computer since.
    Players::global(cx).update(cx, |players, cx| players.refresh(cx));
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let id = match entry {
        Shown::Own(id) => id.clone(),
        Shown::Local(pack) => instances.played_with(pack)?.instance.id().to_string(),
        _ => return None,
    };
    let task = Backend::global(cx).run(cx, move |host| async move {
        host.launcher().destinations(&id, DESTINATIONS).await
    });
    Some(cx.spawn(async move |_| {
        task.await.unwrap_or_else(|error| {
            log::warn!("Couldn't read where a game can go straight into: {error:#}");
            Vec::new()
        })
    }))
}

/// Every way to start `subject`, with the instance `to` if it has one yet.
/// `off` while it can't be started.
pub fn groups(
    menus: &Entity<PrismMenus>,
    subject: &Subject,
    to: Option<&str>,
    off: bool,
    cx: &mut App,
) -> Vec<Vec<AnyElement>> {
    let row = |item: Item, how: PlayOptions| {
        let (subject, to) = (subject.clone(), to.map(str::to_string));
        let off = item.off || off;
        item.off(off).draw(menus, move |window, cx| {
            start(&subject, to.clone(), how.clone(), window, cx)
        })
    };
    let own = to.and_then(|id| {
        let instances = Instances::global(cx);
        instances.read(cx).get(id)?.instance.account
    });
    let mut ways = accounts(menus, to, own, &row, cx);
    let players = Players::global(cx);
    if let Some(player) = players.read(cx).playing(own) {
        let offline = Item::new(
            "play-offline",
            Mark::Icon(MdIcon::CloudOff),
            t("playOffline"),
        );
        let line = match player.plays_offline {
            true => "playOfflineHint",
            false => "playOnlineFirst",
        };
        let how = PlayOptions {
            player: PlayAs {
                account: None,
                offline: true,
            },
            ..PlayOptions::default()
        };
        ways.push(row(offline.line(t(line)).off(!player.plays_offline), how));
    }
    let mark = Mark::Icon(MdIcon::FiberManualRecord);
    let record = Item::new("play-recorded", mark, t("recordStart")).line(t("recordStartHint"));
    let how = PlayOptions {
        record: true,
        ..PlayOptions::default()
    };
    let record = row(record, how);
    let places = straight_into(menus, &row, cx);
    if places.is_empty() {
        ways.push(record);
        return vec![ways];
    }
    vec![ways, places, vec![record]]
}

/// Whom it can be played with, if that is a choice.
fn accounts(
    menus: &Entity<PrismMenus>,
    to: Option<&str>,
    own: Option<Uuid>,
    row: &impl Fn(Item, PlayOptions) -> AnyElement,
    cx: &mut App,
) -> Vec<AnyElement> {
    let players = Players::global(cx);
    let players = players.read(cx);
    if players.all().len() < 2 {
        return Vec::new();
    }
    let all = players.all().iter().enumerate();
    all.map(|(at, player)| {
        let always = own == Some(player.uuid);
        let line = match at {
            _ if always => Some(t("alwaysThisAccount")),
            0 => Some(t("defaultAccount")),
            _ => None,
        };
        let name = players.name(at, cx);
        let item = Item::new(
            format!("play-as-{at}"),
            Mark::Head(player.head.clone()),
            t_with("playAs", &[("name", &name)]),
        );
        let how = PlayOptions {
            player: PlayAs {
                account: Some(player.uuid),
                offline: false,
            },
            ..PlayOptions::default()
        };
        let account = (!always).then_some(player.uuid);
        h_flex()
            .gap_1()
            .child(div().flex_1().min_w_0().child(row(item.line(line), how)))
            .children(to.map(|id| pin(menus, id, at, account, name, cx)))
            .into_any_element()
    })
    .collect()
}

/// The button that has the player at `at` always play the instance `id`, or no
/// longer.
fn pin(
    menus: &Entity<PrismMenus>,
    id: &str,
    at: usize,
    account: Option<Uuid>,
    name: SharedString,
    cx: &App,
) -> AnyElement {
    let p = theme::palette();
    let (icon, color, label) = match account {
        Some(_) => (MdIcon::OutlinePushPin, p.text_muted, "alwaysThisAccount"),
        None => (MdIcon::PushPin, p.text, "notAlwaysThisAccount"),
    };
    let selector = SharedString::from(format!("always-{at}"));
    let change = instances::Op::Edit {
        id: id.to_string(),
        change: Change::Account(account),
    };
    let off = InFlight::<instances::Op>::is_any(cx, |running| change.waits_for(running));
    let menus = menus.clone();
    let label = t(label);
    menu_item(selector.clone(), off)
        .w_auto()
        .flex_none()
        .p_2()
        .debug_selector(move || selector.to_string())
        .aria_label(format!("{label}: {name}"))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .child(Icon::new(icon).size_5().text_color(color))
        .when(!off, |pin| {
            pin.on_click(move |_, _, cx| {
                menus.update(cx, |menus, cx| menus.set_open(None, cx));
                let name = name.clone();
                let then = move |result: &Result<_, _>, cx: &mut App| {
                    if result.is_ok() {
                        let text = match account {
                            Some(_) => t_with("playsAlwaysAs", &[("name", &name)]),
                            None => t("playsAsDefault"),
                        };
                        snackbar::show(cx, SnackbarKind::Saved, text);
                    }
                };
                InFlight::start_then(change.clone(), then, cx);
            })
        })
        .into_any_element()
}

fn straight_into(
    menus: &Entity<PrismMenus>,
    row: &impl Fn(Item, PlayOptions) -> AnyElement,
    cx: &App,
) -> Vec<AnyElement> {
    let destinations = menus.read(cx).destinations();
    if destinations.is_empty() {
        return Vec::new();
    }
    let rows = destinations.iter().enumerate().map(|(at, destination)| {
        let icon = match destination.to {
            QuickPlay::World { .. } => MdIcon::Public,
            QuickPlay::Server { .. } => MdIcon::Dns,
        };
        let name = destination.name.clone().into();
        let how = PlayOptions {
            straight_into: Some(destination.to.clone()),
            ..PlayOptions::default()
        };
        row(
            Item::new(format!("go-to-{at}"), Mark::Icon(icon), name),
            how,
        )
    });
    under("straightInto", rows)
}

/// These rows below a caption.
fn under(caption: &str, rows: impl Iterator<Item = AnyElement>) -> Vec<AnyElement> {
    let caption = muted(t(caption)).px_3().py_1().into_any_element();
    [caption].into_iter().chain(rows).collect()
}

fn start(
    subject: &Subject,
    to: Option<String>,
    how: PlayOptions,
    window: &mut Window,
    cx: &mut App,
) {
    match (subject, to) {
        (Subject::Pack(pack), to) => play::play_modpack(pack.name.clone(), to, how, window, cx),
        (Subject::Own(_), Some(id)) => play::play_with(id, how, window, cx),
        (Subject::Own(_), None) => {}
    }
}

/// The programs that can look into the running game of the instance `id`.
pub fn profilers(menus: &Entity<PrismMenus>, id: &str, cx: &mut App) -> Vec<AnyElement> {
    let instances = Instances::global(cx);
    let profilers = instances.read(cx).profilers().to_vec();
    let row = |profiler: Profiler| {
        let op = instances::Op::Profile {
            id: id.to_string(),
            profiler,
        };
        let name = t_with("openProfiler", &[("name", profiler.name())]);
        let mark = Mark::Icon(MdIcon::Speed);
        Item::new(format!("open-{}", profiler.name()), mark, name)
            .off(InFlight::<instances::Op>::is_any(cx, |running| {
                matches!(running, instances::Op::Profile { .. })
            }))
            .draw(menus, move |_, cx| {
                let text = t_with("openingProfiler", &[("name", profiler.name())]);
                snackbar::show(cx, SnackbarKind::Neutral, text);
                InFlight::start(op.clone(), cx);
            })
    };
    if profilers.is_empty() {
        return Vec::new();
    }
    under("whatTheGameDoes", profilers.into_iter().map(row))
}
