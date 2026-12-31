//! The menu of the main button's arrow: where an entry can be played, which is
//! in Quadrant or, for a modpack, wherever it is applied to. Choosing one is
//! what the main button does from then on.

use gpui::{
    Anchor, AnyElement, App, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ParentElement as _, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use quadrant_core::{launcher::places::Place, models::LocalModpack};

use super::{
    main_button::{self, Subject, does},
    op::Op,
    prism::{self, PrismMenus, is_linked, menu_item, summary},
};
use crate::{
    i18n::{t, t_with},
    instances::{Instances, entries::Main},
    local_packs::LocalPacks,
    ops::{InFlight, Op as _},
    pages::pack_ui::{changeable, muted},
    widgets::Button,
};

/// `arrow` with the menu, which opens from its corner `anchor`.
pub fn menu(
    menus: &Entity<PrismMenus>,
    subject: &Subject,
    arrow: Button,
    anchor: Anchor,
    cx: &App,
) -> impl IntoElement + use<> {
    let content = {
        let (menus, subject) = (menus.clone(), subject.clone());
        move |window: &mut Window, cx: &mut App| items(&menus, &subject, window, cx)
    };
    let shown = subject.shown();
    let popover = PrismMenus::popover(menus, shown.clone(), arrow, anchor, content, cx);
    let menus = menus.clone();
    div()
        .on_key_down(move |event: &KeyDownEvent, window, cx| {
            let by = match event.keystroke.key.as_str() {
                "down" => 1,
                "up" => -1,
                _ => return,
            };
            let menus = menus.read(cx);
            if menus.is_open(&shown) {
                step(&menus.places.clone(), by, window, cx);
                cx.stop_propagation();
            }
        })
        .child(popover)
}

/// Moves the focus `by` as many of the items in `places` that can be pressed,
/// from the last one on to the first.
fn step(places: &FocusHandle, by: isize, window: &mut Window, cx: &mut App) {
    let before = window.focused(cx);
    places.focus(window, cx);
    let mut items = Vec::new();
    loop {
        window.focus_next(cx);
        match window.focused(cx) {
            Some(item) if places.contains(&item, window) && !items.contains(&item) => {
                items.push(item)
            }
            _ => break,
        }
    }
    let at = items.iter().position(|item| before.as_ref() == Some(item));
    let next = match (at, by) {
        (Some(at), _) => (at as isize + by).rem_euclid(items.len() as isize) as usize,
        (None, 1..) => 0,
        (None, _) => items.len().saturating_sub(1),
    };
    if let Some(item) = items.get(next).or(before.as_ref()) {
        item.focus(window, cx);
    }
}

/// What the user calls `place`.
pub fn name(place: &Place, menus: &PrismMenus) -> SharedString {
    match place {
        Place::Quadrant => "Quadrant".into(),
        Place::Minecraft => t("minecraftLauncher"),
        Place::Prism(id) => {
            let instance = menus.instance(id).map(|instance| instance.name.as_str());
            prism_name(instance.unwrap_or(id))
        }
    }
}

fn prism_name(instance: &str) -> SharedString {
    t_with("prismPlace", &[("name", instance)])
}

/// Everywhere the modpack is applied to, in one line.
pub fn applied_line(modpack: &LocalModpack, menus: &PrismMenus) -> Option<SharedString> {
    let minecraft = modpack.is_applied.then(|| t("minecraftLauncher"));
    let prism = menus.instances().iter();
    let prism = prism
        .filter(|instance| is_linked(instance, &modpack.name))
        .map(|instance| prism_name(&instance.name));
    let places: Vec<_> = minecraft.into_iter().chain(prism).collect();
    let places = in_words(&places)?;
    Some(t_with("appliedToPlaces", &[("places", &places)]))
}

/// "A, B and C"
pub fn in_words<S: AsRef<str>>(names: &[S]) -> Option<String> {
    let (last, others) = names.split_last()?;
    if others.is_empty() {
        return Some(last.as_ref().to_string());
    }
    let others: Vec<_> = others.iter().map(AsRef::as_ref).collect();
    let values = [
        ("others", others.join(", ")),
        ("last", last.as_ref().to_string()),
    ];
    let values = values
        .each_ref()
        .map(|(name, value)| (*name, value.as_str()));
    Some(t_with("namesAnd", &values).to_string())
}

/// One place of the menu.
struct Item {
    id: SharedString,
    name: SharedString,
    lines: Vec<SharedString>,
    applied: bool,
    off: bool,
}

/// An item as it is drawn, with its focus.
type Row = (FocusHandle, AnyElement);

impl Item {
    fn draw(
        self,
        menus: &Entity<PrismMenus>,
        press: impl Fn(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Row {
        let selector = self.id.clone();
        let menus = menus.clone();
        let focus = window.use_keyed_state(self.id.clone(), cx, |_, cx| {
            cx.focus_handle().tab_stop(true)
        });
        let focus = focus.read(cx).clone();
        let item = menu_item(self.id, self.off)
            .when(!self.off, |item| item.track_focus(&focus))
            .debug_selector(move || selector.to_string())
            .aria_label(self.name.clone())
            .flex()
            .flex_col()
            .items_start()
            .when(!self.off, |item| {
                item.on_click(move |_, window, cx| {
                    menus.update(cx, |menus, cx| menus.set_open(None, cx));
                    press(window, cx);
                })
            })
            .child(prism::place(self.name, self.applied))
            .children(self.lines.into_iter().map(muted))
            .into_any_element();
        (focus, item)
    }

    /// Somewhere other than Quadrant, where `other` is applied now unless the
    /// modpack is.
    fn elsewhere(id: &str, place: &str, applied: bool, other: Option<&str>) -> Self {
        let name = if applied {
            "appliedToPlace"
        } else {
            "applyToPlace"
        };
        let line = match other {
            _ if applied => t("pressToStop"),
            Some(other) => t_with("inPlaceOf", &[("name", other)]),
            None => t("startItThere"),
        };
        Self {
            id: id.to_string().into(),
            name: t_with(name, &[("place", place)]),
            lines: vec![line],
            applied,
            off: false,
        }
    }
}

fn items(
    menus: &Entity<PrismMenus>,
    subject: &Subject,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let pack = match subject {
        Subject::Pack(pack) => {
            let packs = LocalPacks::global(cx);
            Some(packs.read(cx).named(&pack.name).unwrap_or(pack).clone())
        }
        Subject::Own(_) => None,
    };
    let mut rows = vec![quadrant(menus, subject, window, cx)];
    if let Some(pack) = &pack {
        rows.push(minecraft(menus, pack, window, cx));
        if changeable(pack) {
            rows.extend(instances(menus, pack, window, cx));
        }
    }
    // The focus goes on to rows that are out of view.
    let reached = rows.iter().position(|(focus, _)| focus.is_focused(window));
    let state = window.use_keyed_state("places-reached", cx, |_, _| (ScrollHandle::new(), None));
    let scroll = state.update(cx, |(scroll, before), _| {
        if std::mem::replace(before, reached) != reached
            && let Some(row) = reached
        {
            scroll.scroll_to_item(row);
        }
        scroll.clone()
    });
    div()
        .id("places")
        .debug_selector(|| "places".into())
        .track_focus(&menus.read(cx).places)
        .flex()
        .flex_col()
        .max_h(rems(20.))
        .overflow_y_scroll()
        .track_scroll(&scroll)
        .children(rows.into_iter().map(|(_, row)| row))
}

/// To play it here.
fn quadrant(
    menus: &Entity<PrismMenus>,
    subject: &Subject,
    window: &mut Window,
    cx: &mut App,
) -> Row {
    let (main, off) = menus.update(cx, |menus, cx| {
        does(subject, Some(Place::Quadrant), menus, cx)
    });
    let item = Item {
        id: "place-quadrant".into(),
        name: t("playInQuadrant"),
        lines: vec![t("playInQuadrantHint")],
        applied: false,
        off: off.is_some() || !matches!(main, Main::Play { .. }),
    };
    let (subject, prism) = (subject.clone(), menus.clone());
    let press = move |window: &mut Window, cx: &mut App| {
        if let Subject::Pack(pack) = &subject {
            choose(&pack.name, Place::Quadrant, cx);
        }
        main_button::press(&main, &subject, &prism, window, cx);
    };
    item.draw(menus, press, window, cx)
}

fn minecraft(
    menus: &Entity<PrismMenus>,
    pack: &LocalModpack,
    window: &mut Window,
    cx: &mut App,
) -> Row {
    let packs = LocalPacks::global(cx);
    let other = packs.read(cx).applied();
    let other = other.filter(|other| other.name != quadrant_core::modpacks::FREE_MODPACK);
    let other = other.map(|other| other.name.as_str());
    let applied = pack.is_applied;
    let item = Item::elsewhere("place-minecraft", &t("minecraftLauncher"), applied, other);
    let op = match applied {
        true => Op::Clear,
        false => Op::Apply(pack.name.clone()),
    };
    let off = InFlight::<Op>::is_any(cx, |running| op.waits_for(running));
    let pack = pack.name.clone();
    let press = move |_: &mut Window, cx: &mut App| {
        if applied {
            InFlight::start(Op::Clear, cx);
        } else {
            go(&pack, Place::Minecraft, cx);
        }
    };
    Item { off, ..item }.draw(menus, press, window, cx)
}

fn instances(
    menus: &Entity<PrismMenus>,
    pack: &LocalModpack,
    window: &mut Window,
    cx: &mut App,
) -> Vec<Row> {
    let this = menus.read(cx);
    let plans = this.plans_for(&pack.name).to_vec();
    let all = this.instances().to_vec();
    let all = all.iter().map(|instance| {
        let applied = is_linked(instance, &pack.name);
        let other = instance.applied_modpack.as_deref();
        let id = format!("place-prism-{}", instance.id);
        let place = prism_name(&instance.name);
        let mut item = Item::elsewhere(&id, &place, applied, other);
        let switch = prism::switch_hint(instance, &pack.name, &plans);
        item.lines
            .splice(0..0, [summary(instance).into()].into_iter().chain(switch));
        let op = prism::Op::toggle(&pack.name, instance);
        item.off = InFlight::<prism::Op>::is_any(cx, |running| op.waits_for(running));
        let (pack, id) = (pack.name.clone(), instance.id.clone());
        let press = move |_: &mut Window, cx: &mut App| {
            if applied {
                InFlight::start(op.clone(), cx);
            } else {
                go(&pack, Place::Prism(id.clone()), cx);
            }
        };
        item.draw(menus, press, window, cx)
    });
    all.collect()
}

fn choose(pack: &str, place: Place, cx: &mut App) {
    let instances = Instances::global(cx);
    instances.update(cx, |instances, cx| instances.choose_place(pack, place, cx));
}

/// Applies the modpack to `place`, which the main button does from now on.
fn go(pack: &str, place: Place, cx: &mut App) {
    choose(pack, place.clone(), cx);
    main_button::apply(pack, &place, cx);
}
