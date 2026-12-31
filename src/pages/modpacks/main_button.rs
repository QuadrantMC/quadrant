//! The main button of an entry, which starts its game or puts it where it is
//! played, beside the arrow with the other ways to start it and everywhere else
//! it can go (`places`). What the button does is decided in [`entries`].

use std::sync::Arc;

use gpui::{
    Anchor, App, Div, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Window, prelude::FluentBuilder as _, px,
};
use gpui_component::{Icon, h_flex};
use quadrant_core::{launcher::places::Place, models::LocalModpack};
use quadrant_host::launcher::{InstanceInfo, PlayOptions};

use super::{
    cards::At,
    list::Shown,
    op::Op,
    places,
    prism::{self, PrismMenus},
};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    instances::{
        self, Instances,
        entries::{self, Doing, Entry, Main, doing},
        play::{self, Face},
    },
    launcher,
    ops::{InFlight, Op as _},
    pages::pack_ui::changeable,
    sign_in,
    snackbar::{self, SnackbarKind},
    theme::Tone,
    widgets::{self, Button},
};

/// What an entry of the list is about.
#[derive(Clone)]
pub enum Subject {
    Pack(Arc<LocalModpack>),
    /// A Minecraft without a modpack.
    Own(Box<InstanceInfo>),
}

impl Subject {
    pub fn name(&self) -> &str {
        match self {
            Self::Pack(pack) => &pack.name,
            Self::Own(info) => &info.instance.name,
        }
    }

    pub fn shown(&self) -> Shown {
        match self {
            Self::Pack(pack) => Shown::Local(pack.name.clone()),
            Self::Own(info) => Shown::Own(info.instance.id().to_string()),
        }
    }

    fn entry(&self, instances: &Instances) -> Entry {
        match self {
            Self::Pack(pack) => instances.entry_for(&pack.name),
            Self::Own(info) => Entry::Own(info.instance.id().to_string()),
        }
    }
}

/// Why a button can't be pressed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Off {
    /// What it does, or what that waits for, runs.
    Busy,
    Unable,
}

/// What the main button of `subject` does, and why it can't now. With `place`,
/// as if that was where the modpack goes.
pub fn does(
    subject: &Subject,
    place: Option<Place>,
    prism: &PrismMenus,
    cx: &mut App,
) -> (Main, Option<Off>) {
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let entry = subject.entry(instances);
    let doing = doing(&entry, instances.all());
    let (mut place, pack) = match subject {
        Subject::Pack(pack) => (
            place.unwrap_or_else(|| match instances.place(&pack.name) {
                _ if launcher::is_only(cx) => Place::Quadrant,
                Place::Quadrant if launcher::needs_sign_in(cx) => Place::Minecraft,
                place => place,
            }),
            Some(pack),
        ),
        Subject::Own(_) => (Place::Quadrant, None),
    };
    let mut applied = false;
    let mut listing = false;
    match (place.clone(), pack) {
        (Place::Minecraft, Some(pack)) => applied = pack.is_applied,
        (Place::Prism(id), Some(pack)) => match prism.instance(&id) {
            Some(instance) => applied = prism::is_linked(instance, &pack.name),
            None if prism.is_listed() => place = Place::Quadrant,
            None => listing = true,
        },
        _ => {}
    }
    let is_sure = instances.is_known() && instances.unreadable().is_none();
    let main = entries::main_button(&entry, &doing, &place, applied, is_sure);
    let is_reading = instances.is_reading();

    let waits =
        |op: instances::Op| InFlight::<instances::Op>::is_any(cx, |running| op.waits_for(running));
    let changes = pack.is_some_and(|pack| {
        InFlight::<Op>::is_any(cx, |op| match op {
            Op::Update { from, .. } | Op::Delete(from) => *from == pack.name,
            _ => false,
        })
    });
    let is_broken = pack.is_some_and(|pack| !changeable(pack));
    let busy = |busy: bool| busy.then_some(Off::Busy);
    let off = match &main {
        Main::Cancel(id) | Main::Stop(id) => busy(waits(instances::Op::Stop(id.clone()))),
        Main::Taken => Some(Off::Unable),
        Main::Play { .. } | Main::Unknown if is_broken => Some(Off::Unable),
        Main::Unknown if !is_reading => Some(Off::Unable),
        Main::Unknown => Some(Off::Busy),
        Main::Play { to } => busy(
            changes
                || waits(match (pack, to) {
                    (None, Some(id)) => instances::Op::Play {
                        id: id.clone(),
                        how: PlayOptions::default(),
                    },
                    (pack, to) => instances::Op::PlaceModpack {
                        pack: pack.map(|pack| pack.name.clone()).unwrap_or_default(),
                        to: to.clone(),
                        take_game: false,
                        bind: None,
                    },
                }),
        ),
        Main::Apply(place) | Main::Applied(place) => {
            let name = subject.name().to_string();
            let waits = match place {
                Place::Prism(id) => {
                    let op = prism::Op::Apply {
                        modpack: name,
                        instance: id.clone(),
                    };
                    InFlight::<prism::Op>::is_any(cx, |running| op.waits_for(running))
                }
                _ => {
                    let op = Op::Apply(name);
                    InFlight::<Op>::is_any(cx, |running| op.waits_for(running))
                }
            };
            busy(listing || changes || waits)
        }
    };
    (main, off)
}

/// The two buttons.
pub fn split(subject: &Subject, at: At, prism: &Entity<PrismMenus>, cx: &mut App) -> Div {
    // From there the menu reaches farthest into the window.
    let anchor = match at {
        At::OnTop(_) => Anchor::TopLeft,
        At::Row(_) | At::Page => Anchor::TopRight,
    };
    let (main, off) = prism.update(cx, |menus, cx| does(subject, None, menus, cx));
    let name = format!("pack-{at}");
    if matches!(main, Main::Play { .. }) && launcher::needs_sign_in(cx) {
        return h_flex().flex_none().child(sign_in::to_play(&name, cx));
    }
    let is_busy = off == Some(Off::Busy);
    let game = |face: Face, tone: Tone, cx: &App| (play::face(&name, face, is_busy, cx), tone);
    let (button, tone) = match &main {
        Main::Play { .. } | Main::Taken | Main::Unknown => game(Face::Play, Tone::Positive, cx),
        Main::Cancel(_) => game(Face::Cancel, Tone::Control, cx),
        Main::Stop(_) => game(Face::Stop, Tone::Danger, cx),
        Main::Apply(_) => {
            let tone = Tone::Positive;
            let id = SharedString::from(format!("apply:{}", subject.name()));
            let button = widgets::pill_button(id, tone, t("apply"), None, cx)
                .debug_selector(move || format!("apply-{at}"))
                .loading(is_busy);
            (button, tone)
        }
        Main::Applied(_) => {
            let tone = at.quiet();
            let id = SharedString::from(format!("applied:{}", subject.name()));
            let icon = Some(MdIcon::Check);
            let button = widgets::pill_button(id, tone, t("applied"), icon, cx)
                .debug_selector(move || format!("applied-{at}"))
                .loading(is_busy);
            (button, tone)
        }
    };
    let tooltip = match (&main, subject) {
        (Main::Taken, _) => in_use(subject, cx),
        (Main::Unknown, Subject::Pack(pack)) if off == Some(Off::Unable) && changeable(pack) => {
            Instances::global(cx).read(cx).doubt()
        }
        (Main::Apply(place), _) => Some(goes_to(subject.name(), place, prism, cx)),
        _ => None,
    };
    // An open menu stays, since it would come back by itself with its arrow.
    let has_menu =
        prism.read(cx).is_open(&subject.shown()) || places::has_menu(subject, &main, off, cx);
    let button: Button = button
        .when(has_menu, |button| button.pr_3().rounded_r(px(0.)))
        .map(widgets::disabled_when(off == Some(Off::Unable)))
        .when_some(tooltip, |button, text| button.tooltip(text))
        .when(off.is_none(), |button| {
            let (subject, prism) = (subject.clone(), prism.clone());
            button.on_click(move |event, window, cx| {
                // The first press of a double click can have put another entry
                // under the pointer.
                if event.click_count() < 2 {
                    press(&main, &subject, &prism, window, cx);
                }
            })
        });
    let buttons = h_flex().flex_none().gap(px(1.)).child(button);
    if !has_menu {
        return buttons;
    }
    let arrow = widgets::filled(
        SharedString::from(format!("where:{:?}", subject.shown())),
        tone,
        cx,
    )
    .debug_selector(move || format!("where-{at}"))
    .h_10()
    .px_2()
    .rounded_l(px(0.))
    .child(Icon::new(MdIcon::ExpandMore).size_5())
    .accessibility_label(t_with("moreWaysToPlayFor", &[("name", subject.name())]))
    .tooltip(t("moreWaysToPlay"));
    buttons.child(places::menu(prism, subject, arrow, anchor, cx).into_any_element())
}

/// Where the modpack `pack` is applied to, and what that changes there.
pub fn goes_to(
    pack: &str,
    place: &Place,
    prism: &Entity<PrismMenus>,
    cx: &mut App,
) -> SharedString {
    if matches!(place, Place::Prism(_)) {
        prism.update(cx, |menus, cx| menus.plan(pack, cx));
    }
    let menus = prism.read(cx);
    let text = t_with("applyToPlace", &[("place", &places::name(place, menus))]);
    let instance = match place {
        Place::Prism(id) => menus.instance(id),
        _ => None,
    };
    let hint = instance.and_then(|it| prism::switch_hint(it, pack, menus.plans_for(pack)));
    match hint {
        Some(hint) => format!("{text}\n{hint}").into(),
        None => text,
    }
}

/// Who plays with the instance of `subject`.
pub fn in_use(subject: &Subject, cx: &mut App) -> Option<SharedString> {
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let entry = subject.entry(instances);
    let Doing::Elsewhere(info) = doing(&entry, instances.all()) else {
        return None;
    };
    let name = info.modpack.as_ref().unwrap_or(&info.instance.name);
    Some(t_with("worldsInUse", &[("name", name)]))
}

/// Does what the main button says.
pub fn press(
    main: &Main,
    subject: &Subject,
    prism: &Entity<PrismMenus>,
    window: &mut Window,
    cx: &mut App,
) {
    match (main, subject) {
        (Main::Play { to }, Subject::Pack(pack)) => play::play_modpack(
            pack.name.clone(),
            to.clone(),
            PlayOptions::default(),
            window,
            cx,
        ),
        (Main::Play { to }, Subject::Own(_)) => {
            if let Some(id) = to {
                play::play(id.clone(), false, window, cx);
            }
        }
        (Main::Apply(place), _) => apply(subject.name(), place, cx),
        (Main::Applied(place), _) => {
            let place = places::name(place, prism.read(cx));
            let text = t_with("alreadyApplied", &[("place", &place)]);
            snackbar::show(cx, SnackbarKind::Success, text);
        }
        (Main::Cancel(id) | Main::Stop(id), _) => {
            InFlight::start(instances::Op::Stop(id.clone()), cx);
        }
        (Main::Taken | Main::Unknown, _) => {}
    }
}

/// Has the modpack `pack` where `place` says, and remembers that it was used.
pub fn apply(pack: &str, place: &Place, cx: &mut App) {
    let name = pack.to_string();
    let used = move |worked: bool, cx: &mut App| {
        if worked {
            Instances::global(cx).update(cx, |instances, cx| instances.used(&name, cx));
        }
    };
    let modpack = pack.to_string();
    match place {
        Place::Quadrant => {}
        Place::Minecraft => {
            let then = move |result: &Result<_, _>, cx: &mut App| used(result.is_ok(), cx);
            InFlight::start_then(Op::Apply(modpack), then, cx);
        }
        Place::Prism(id) => {
            let op = prism::Op::Apply {
                modpack,
                instance: id.clone(),
            };
            let then = move |result: &Result<_, _>, cx: &mut App| used(result.is_ok(), cx);
            InFlight::start_then(op, then, cx);
        }
    }
}
