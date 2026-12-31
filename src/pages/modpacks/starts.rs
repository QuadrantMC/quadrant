//! The part of the arrow's menu for starting an entry in another way than its
//! Play button does, this one time: with another account, offline, straight into
//! a world or server, or recorded. While its game runs, the programs that look
//! into it.

use gpui::{
    AnyElement, App, Entity, FocusHandle, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _, Task, Window,
    div, prelude::FluentBuilder as _,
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
    places::{Item, Mark, Row, focus},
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

/// A way to start an entry.
struct Way {
    item: Item,
    how: PlayOptions,
    /// The account that it is with.
    account: Option<Account>,
}

struct Account {
    /// Its place among the players.
    at: usize,
    uuid: Uuid,
    name: SharedString,
    /// Whether the instance is always played with it.
    always: bool,
}

/// Every way to start `subject`, with the instance `to` if it has one yet.
/// `off` while it can't be started.
pub fn groups(
    menus: &Entity<PrismMenus>,
    subject: &Subject,
    to: Option<&str>,
    off: bool,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Vec<Row>> {
    let own = to.and_then(|id| {
        let instances = Instances::global(cx);
        instances.read(cx).get(id)?.instance.account
    });
    let mut ways = accounts(own, cx);
    ways.extend(offline(own, cx));
    let mark = Mark::Icon(MdIcon::FiberManualRecord);
    let record = Way {
        item: Item::new("play-recorded", mark, t("recordStart")).line(t("recordStartHint")),
        how: PlayOptions {
            record: true,
            ..PlayOptions::default()
        },
        account: None,
    };
    let places = straight_into(menus, cx);
    let mut draw = |way: Way| {
        let (subject, started) = (subject.clone(), to.map(str::to_string));
        let off = way.item.off || off;
        let how = way.how;
        let press = move |window: &mut Window, cx: &mut App| {
            start(&subject, started.clone(), how.clone(), window, cx)
        };
        let row = way.item.off(off).draw(menus, press, window, cx);
        match to.zip(way.account) {
            Some((id, account)) => beside_pin(row, menus, id, account, window, cx),
            None => row,
        }
    };
    if places.is_empty() {
        ways.push(record);
        return vec![ways.into_iter().map(draw).collect()];
    }
    vec![
        ways.into_iter().map(&mut draw).collect(),
        under("straightInto", places.into_iter().map(&mut draw)),
        vec![draw(record)],
    ]
}

/// Whom it can be played with, if that is a choice.
fn accounts(own: Option<Uuid>, cx: &mut App) -> Vec<Way> {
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
            _ if player.is_made_up => Some(t("offlineNameLine")),
            _ => None,
        };
        let name = players.name(at, cx);
        let item = Item::new(
            format!("play-as-{at}"),
            Mark::Head(player.head.clone()),
            t_with("playAs", &[("name", &name)]),
        );
        Way {
            item: item.line(line),
            how: PlayOptions {
                player: PlayAs {
                    account: Some(player.uuid),
                    offline: false,
                },
                ..PlayOptions::default()
            },
            account: Some(Account {
                at,
                uuid: player.uuid,
                name,
                always,
            }),
        }
    })
    .collect()
}

/// Without the internet, as whoever plays, unless they always do.
fn offline(own: Option<Uuid>, cx: &mut App) -> Option<Way> {
    let players = Players::global(cx);
    let player = players.read(cx).playing(own)?;
    if player.is_made_up {
        return None;
    }
    let plays_offline = player.plays_offline;
    let mark = Mark::Icon(MdIcon::CloudOff);
    let line = match plays_offline {
        true => "playOfflineHint",
        false => "playOnlineFirst",
    };
    Some(Way {
        item: Item::new("play-offline", mark, t("playOffline"))
            .line(t(line))
            .off(!plays_offline),
        how: PlayOptions {
            player: PlayAs {
                account: None,
                offline: true,
            },
            ..PlayOptions::default()
        },
        account: None,
    })
}

/// The row of an account, and the button that has the instance `id` always
/// played with it, or no longer.
fn beside_pin(
    row: Row,
    menus: &Entity<PrismMenus>,
    id: &str,
    account: Account,
    window: &mut Window,
    cx: &mut App,
) -> Row {
    let Account {
        at,
        uuid,
        name,
        always,
    } = account;
    let pinned = (!always).then_some(uuid);
    let selector = SharedString::from(format!("always-{at}"));
    let focus = focus(&selector, window, cx);
    let pin = pin(menus, id, selector, &focus, pinned, name, cx);
    Row {
        focus: row.focus.into_iter().chain([focus]).collect(),
        element: h_flex()
            .child(div().flex_1().min_w_0().child(row.element))
            .child(pin)
            .into_any_element(),
    }
}

fn pin(
    menus: &Entity<PrismMenus>,
    id: &str,
    selector: SharedString,
    focus: &FocusHandle,
    account: Option<Uuid>,
    name: SharedString,
    cx: &App,
) -> AnyElement {
    let p = theme::palette();
    let (icon, color, label) = match account {
        Some(_) => (MdIcon::OutlinePushPin, p.text_muted, "alwaysThisAccount"),
        None => (MdIcon::PushPin, p.text, "notAlwaysThisAccount"),
    };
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
        .p_1p5()
        .debug_selector(move || selector.to_string())
        .aria_label(format!("{label}: {name}"))
        .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
        .child(Icon::new(icon).size_5().text_color(color))
        .when(!off, |pin| {
            pin.track_focus(focus).on_click(move |_, _, cx| {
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

fn straight_into(menus: &Entity<PrismMenus>, cx: &App) -> Vec<Way> {
    let destinations = menus.read(cx).destinations().iter().enumerate();
    let ways = destinations.map(|(at, destination)| {
        let icon = match destination.to {
            QuickPlay::World { .. } => MdIcon::Public,
            QuickPlay::Server { .. } => MdIcon::Dns,
        };
        let name = destination.name.clone().into();
        Way {
            item: Item::new(format!("go-to-{at}"), Mark::Icon(icon), name),
            how: PlayOptions {
                straight_into: Some(destination.to.clone()),
                ..PlayOptions::default()
            },
            account: None,
        }
    });
    ways.collect()
}

/// These rows below a caption.
fn under(caption: &str, rows: impl Iterator<Item = Row>) -> Vec<Row> {
    let caption = Row::still(muted(t(caption)).px_3().py_1());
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
pub fn profilers(
    menus: &Entity<PrismMenus>,
    id: &str,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Row> {
    let instances = Instances::global(cx);
    let profilers = instances.read(cx).profilers().to_vec();
    if profilers.is_empty() {
        return Vec::new();
    }
    let row = |profiler: Profiler| {
        let op = instances::Op::Profile {
            id: id.to_string(),
            profiler,
        };
        let name = t_with("openProfiler", &[("name", profiler.name())]);
        let mark = Mark::Icon(MdIcon::Speed);
        let off = InFlight::<instances::Op>::is_any(cx, |running| {
            matches!(running, instances::Op::Profile { .. })
        });
        let press = move |_: &mut Window, cx: &mut App| {
            let text = t_with("openingProfiler", &[("name", profiler.name())]);
            snackbar::show(cx, SnackbarKind::Neutral, text);
            InFlight::start(op.clone(), cx);
        };
        let item = Item::new(format!("open-{}", profiler.name()), mark, name);
        item.off(off).draw(menus, press, window, cx)
    };
    under("whatTheGameDoes", profilers.into_iter().map(row))
}
