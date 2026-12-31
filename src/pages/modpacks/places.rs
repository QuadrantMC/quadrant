//! The menu of the main button's arrow: the other ways to start an entry
//! ([`starts`]), and where else a modpack can be played, which is wherever it is
//! applied to. Choosing a place is what the main button does from then on.

use gpui::{
    Anchor, AnyElement, App, Div, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, h_flex, v_flex, window_paddings};
use quadrant_core::{launcher::places::Place, models::LocalModpack};

use super::{
    main_button::{self, Off, Subject, does},
    op::Op,
    prism::{self, PrismMenus, is_linked, menu_item, summary},
    starts,
};
use crate::{
    assets::MdIcon,
    dialog,
    i18n::{t, t_with},
    instances::{Instances, entries::Main},
    local_packs::LocalPacks,
    ops::{InFlight, Op as _},
    pages::{
        minecraft::Picture,
        pack_ui::{changeable, muted},
    },
    theme,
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
        move |window: &Window, cx: &mut App| items(&menus, &subject, window, cx)
    };
    PrismMenus::popover(menus, subject.shown(), arrow, anchor, content, cx)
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
        ("names", others.join(", ")),
        ("last", last.as_ref().to_string()),
    ];
    let values = values
        .each_ref()
        .map(|(name, value)| (*name, value.as_str()));
    Some(t_with("namesAnd", &values).to_string())
}

/// What stands before a row of the menu.
pub(super) enum Mark {
    Icon(MdIcon),
    /// The head of a player.
    Head(Option<Picture>),
}

impl Mark {
    fn draw(self) -> Div {
        let muted = theme::palette().text_muted;
        let icon = |icon| Icon::new(icon).size_5().text_color(muted);
        let place = h_flex().flex_none().size_6().justify_center();
        match self {
            Self::Icon(which) => place.child(icon(which)),
            Self::Head(Some(head)) => {
                place.child(head.element().size_full().rounded(theme::radius(0.35)))
            }
            Self::Head(None) => place.child(icon(MdIcon::Person)),
        }
    }
}

/// One row of the menu.
pub(super) struct Item {
    pub id: SharedString,
    pub mark: Mark,
    pub name: SharedString,
    pub lines: Vec<SharedString>,
    pub applied: bool,
    pub off: bool,
}

impl Item {
    pub fn new(id: impl Into<SharedString>, mark: Mark, name: SharedString) -> Self {
        Self {
            id: id.into(),
            mark,
            name,
            lines: Vec::new(),
            applied: false,
            off: false,
        }
    }

    pub fn line(mut self, line: impl Into<Option<SharedString>>) -> Self {
        self.lines.extend(line.into());
        self
    }

    pub fn off(self, off: bool) -> Self {
        Self { off, ..self }
    }

    pub fn draw(
        self,
        menus: &Entity<PrismMenus>,
        press: impl Fn(&mut Window, &mut App) + 'static,
    ) -> AnyElement {
        let selector = self.id.clone();
        let menus = menus.clone();
        let name = div()
            .flex_1()
            .min_w_0()
            .line_clamp(2)
            .text_ellipsis()
            .child(self.name.clone());
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(h_flex().gap_2().child(name).when(self.applied, |row| {
                row.child(Icon::new(MdIcon::Check).size_5().flex_none())
            }))
            .children(self.lines.into_iter().map(muted));
        menu_item(self.id, self.off)
            .debug_selector(move || selector.to_string())
            .aria_label(self.name)
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .when(!self.off, |item| {
                item.on_click(move |_, window, cx| {
                    menus.update(cx, |menus, cx| menus.set_open(None, cx));
                    press(window, cx);
                })
            })
            .child(self.mark.draw())
            .child(words)
            .into_any_element()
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
        let name = t_with(name, &[("place", place)]);
        let item = Self::new(id.to_string(), Mark::Icon(MdIcon::OpenInNew), name).line(line);
        Self { applied, ..item }
    }
}

/// Whether there is anything in the menu of `subject`, whose main button does
/// `main`.
pub fn has_menu(subject: &Subject, main: &Main, cx: &mut App) -> bool {
    match (subject, main) {
        (Subject::Pack(_), _) | (_, Main::Play { .. }) => true,
        (_, Main::Stop(_)) => {
            let instances = Instances::global(cx);
            !instances.read(cx).profilers().is_empty()
        }
        _ => false,
    }
}

fn items(
    menus: &Entity<PrismMenus>,
    subject: &Subject,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let (main, off) = menus.update(cx, |menus, cx| does(subject, None, menus, cx));
    let mut groups = match &main {
        Main::Play { to } if off != Some(Off::Unable) => {
            starts::groups(menus, subject, to.as_deref(), off.is_some(), cx)
        }
        Main::Stop(id) => vec![starts::profilers(menus, id, cx)],
        Main::Apply(_) | Main::Applied(_) => vec![vec![quadrant(menus, subject, cx)]],
        _ => Vec::new(),
    };
    if let Subject::Pack(pack) = subject {
        let packs = LocalPacks::global(cx);
        let pack = packs.read(cx).named(&pack.name).unwrap_or(pack).clone();
        let mut places = vec![minecraft(menus, &pack, cx)];
        if changeable(&pack) {
            places.extend(instances(menus, &pack, cx));
        }
        groups.push(places);
    }
    groups.retain(|group| !group.is_empty());
    let line = || div().h(px(1.)).mx_3().my_2().bg(theme::palette().divider);
    // The panel, whose padding is around this, keeps clear of the window's edges.
    let edges = window_paddings(window);
    let around = edges.top + edges.bottom + rems(2.).to_pixels(window.rem_size());
    let room = window.viewport_size().height - around;
    let room = room.min(rems(28.).to_pixels(window.rem_size()));
    let groups = groups
        .into_iter()
        .enumerate()
        .map(|(at, group)| div().children((at > 0).then(line)).children(group));
    let scroll = menus.read(cx).scroll();
    // The bar is at the edge of the panel.
    div().w(rems(19.)).px_1().child(dialog::scrolling(
        "places",
        scroll,
        room,
        div().children(groups),
    ))
}

/// To play it here from now on.
fn quadrant(menus: &Entity<PrismMenus>, subject: &Subject, cx: &mut App) -> AnyElement {
    let (main, off) = menus.update(cx, |menus, cx| {
        does(subject, Some(Place::Quadrant), menus, cx)
    });
    let taken = (main == Main::Taken).then(|| main_button::in_use(subject, cx));
    let line = taken.flatten().unwrap_or_else(|| t("playInQuadrantHint"));
    let mark = Mark::Icon(MdIcon::PlayArrow);
    let item = Item::new("place-quadrant", mark, t("playInQuadrant"))
        .line(line)
        .off(off.is_some() || !matches!(main, Main::Play { .. }));
    let (subject, prism) = (subject.clone(), menus.clone());
    item.draw(menus, move |window, cx| {
        if let Subject::Pack(pack) = &subject {
            choose(&pack.name, Place::Quadrant, cx);
        }
        main_button::press(&main, &subject, &prism, window, cx);
    })
}

fn minecraft(menus: &Entity<PrismMenus>, pack: &LocalModpack, cx: &mut App) -> AnyElement {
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
    item.off(off).draw(menus, move |_, cx| {
        if applied {
            InFlight::start(Op::Clear, cx);
        } else {
            go(&pack, Place::Minecraft, cx);
        }
    })
}

fn instances(menus: &Entity<PrismMenus>, pack: &LocalModpack, cx: &App) -> Vec<AnyElement> {
    let this = menus.read(cx);
    let plans = this.plans_for(&pack.name);
    let all = this.instances().iter();
    all.map(|instance| {
        let applied = is_linked(instance, &pack.name);
        let other = instance.applied_modpack.as_deref();
        let id = format!("place-prism-{}", instance.id);
        let place = prism_name(&instance.name);
        let mut item = Item::elsewhere(&id, &place, applied, other);
        let switch = prism::switch_hint(instance, &pack.name, plans);
        item.lines
            .splice(0..0, [summary(instance).into()].into_iter().chain(switch));
        let op = prism::Op::toggle(&pack.name, instance);
        item.off = InFlight::<prism::Op>::is_any(cx, |running| op.waits_for(running));
        let (pack, id) = (pack.name.clone(), instance.id.clone());
        item.draw(menus, move |_, cx| {
            if applied {
                InFlight::start(op.clone(), cx);
            } else {
                go(&pack, Place::Prism(id.clone()), cx);
            }
        })
    })
    .collect()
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
