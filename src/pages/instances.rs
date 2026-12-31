//! The Instances page: Quadrant's own Minecraft instances (`list`), or one of
//! them (`details`). A dialog makes one (`create`) with the same fields that
//! change its Minecraft version and loader (`game`). How it starts is in the
//! `options`, which the Settings page has too, for what every instance follows.
//!
//! The instances and what is done to them are in [`crate::instances`].

use std::{cell::RefCell, collections::HashSet, rc::Rc};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{GlobalState, scroll::ScrollableElement as _};

use crate::{
    instances::{Instances, Op},
    motion::{CARD, CardId, Coming, Entrance, FADE, Flight, GROW, PART, Ramp},
    ops::InFlight,
    pages::mod_grid::WidthProbe,
    theme,
};

mod choose;
mod create;
pub mod defaults;
mod details;
mod dialogs;
mod export;
mod game;
mod list;
mod log_view;
mod menu;
mod options;
#[cfg(feature = "screenshot")]
mod preview;
pub mod prism_import;
#[cfg(test)]
mod tests;
mod ui;

pub use choose::{Purpose as ChooseFor, open as choose_instance};
#[cfg(feature = "screenshot")]
pub use details::Tab;
use details::{Back, Details};

/// What came last into the list.
enum New {
    /// What a spinner stood for.
    All,
    /// The instances with these ids.
    Some(Vec<String>),
}

/// The page. Without `open` it shows the list.
pub struct InstancesPage {
    instances: Entity<Instances>,
    open: Option<(Entity<Details>, Subscription)>,
    /// The instance the last change left, until the list is in its place.
    leaving: Option<Entity<Details>>,
    /// How far an instance's page is over the list.
    over: Ramp,
    /// An instance's page on its way out of its card, or back into it. One
    /// without a card in sight comes up over the list instead.
    flight: Option<Flight>,
    /// The cards on screen as the list was drawn last, and whether that was
    /// since the open page last covered it.
    seen: Rc<RefCell<HashSet<CardId>>>,
    uncovered: bool,
    /// The ids of the instances in the list, once they were read.
    listed: Option<Vec<String>>,
    /// Whether a frame showed that they are being read.
    waited: bool,
    entrance: Entrance,
    coming: Coming<New>,
    scroll: ScrollHandle,
    width: WidthProbe,
    /// A menu was open when the mouse was pressed last, so that press closes it
    /// and does nothing to the card under it.
    closes_a_menu: bool,
}

impl InstancesPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        cx.observe(&instances, |this, _, cx| this.follow(cx))
            .detach();
        InFlight::<Op>::follow(cx);
        Self {
            instances,
            open: None,
            leaving: None,
            over: Ramp::default(),
            flight: None,
            seen: Rc::default(),
            uncovered: false,
            listed: None,
            waited: false,
            entrance: Entrance::default(),
            coming: Coming::default(),
            scroll: ScrollHandle::new(),
            width: WidthProbe::default(),
            closes_a_menu: false,
        }
    }

    /// Something else may have changed the instances meanwhile, such as
    /// `quadrantmc`.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        Instances::changed(cx);
    }

    /// Whatever is on its way is in its place when the page is shown again.
    pub fn hidden(&mut self) {
        self.leaving = None;
        self.flight = None;
        self.over = Ramp::resting(self.open.is_some());
    }

    /// Closes an instance that is gone. One that was made just now may not be in
    /// the list yet.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let gone = self.open.as_ref().is_some_and(|(details, _)| {
            let instances = self.instances.read(cx);
            let details = details.read(cx);
            instances.is_ready() && details.was_seen() && instances.get(details.id()).is_none()
        });
        if gone {
            // Its page is empty now, and its card isn't there to go back into.
            self.open = None;
            self.leaving = None;
            self.flight = None;
            self.over = Ramp::default();
        }
        cx.notify();
    }

    /// Shows the instance with this id.
    pub fn open(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.open.is_none() {
            self.fly(&id, cx);
        }
        self.leaving = None;
        let details = cx.new(|cx| Details::new(id, window, cx));
        let events = cx.subscribe(&details, |this, _, _: &Back, cx| {
            this.back(cx);
        });
        self.open = Some((details, events));
        cx.notify();
    }

    pub fn title(&self, cx: &App) -> Option<SharedString> {
        let (details, _) = self.open.as_ref()?;
        let info = self.instances.read(cx).get(details.read(cx).id())?;
        Some(info.instance.name.clone().into())
    }

    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((details, _)) = self.open.take() else {
            return false;
        };
        let id = details.read(cx).id().to_string();
        self.fly(&id, cx);
        self.uncovered = false;
        self.leaving = Some(details);
        cx.notify();
        true
    }

    /// The card of the instance `id`, if it was on screen.
    fn card_of(&self, id: &str, cx: &Context<Self>) -> Option<CardId> {
        self.seen.borrow().get(&card_id(id, cx)).cloned()
    }

    /// Has the page of `id` go between the list and its card. One turned back
    /// midway keeps the way it is on.
    fn fly(&mut self, id: &str, cx: &Context<Self>) {
        let card = self.card_of(id, cx);
        if card.as_ref() != self.flight.as_ref().map(Flight::card) {
            self.flight = card.map(Flight::out_of);
        }
    }

    /// Notices what is new in the list, before it is drawn.
    fn prepare(&mut self, cx: &App) {
        let instances = self.instances.read(cx);
        if !instances.is_ready() {
            self.waited |= self.listed.is_none();
            return;
        }
        let ids = instances.all().iter();
        let ids: Vec<_> = ids.map(|info| info.instance.id().to_string()).collect();
        match &self.listed {
            Some(before) => {
                let new = ids.iter().filter(|id| !before.contains(id));
                let new: Vec<_> = new.cloned().collect();
                if !new.is_empty() {
                    self.coming.come(New::Some(new), CARD);
                }
            }
            None if self.waited => {
                self.coming.come(New::All, PART);
                self.entrance.play(0);
            }
            None => {}
        }
        self.listed = Some(ids);
    }

    fn list(&mut self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        self.prepare(cx);
        self.seen.borrow_mut().clear();
        self.uncovered = true;
        self.entrance.frame(window, cx);
        self.coming.frame(window, cx);
        div()
            .size_full()
            .relative()
            // Before the open menu hears of the press and closes.
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.closes_a_menu = GlobalState::is_in_deferred_context(cx);
            }))
            .child(
                div()
                    .id("instances")
                    .size_full()
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .child(self.render_list(cx)),
            )
            .vertical_scrollbar(&self.scroll)
            .into_any_element()
    }
}

/// The card of the instance `id` in the list.
fn card_id(id: &str, cx: &Context<InstancesPage>) -> CardId {
    CardId::of(format!("instance:{id}"), cx)
}

impl Render for InstancesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // As a modpack's mods on the Apply page: an instance's page grows out of
        // its card and shrinks back into it, and turns back wherever it is.
        let to_list = self.open.is_none();
        let play = if self.flight.is_some() { GROW } else { PART };
        let share = self.over.toward(!to_list, play, window, cx);
        if !self.over.moving() {
            self.leaving = None;
            self.flight = None;
        }
        let open = self.open.as_ref().map(|(details, _)| details);
        let Some(details) = open.or(self.leaving.as_ref()).cloned() else {
            return self.list(window, cx);
        };
        // By now the card may be off screen or gone.
        if self.uncovered && self.card_of(details.read(cx).id(), cx).is_none() {
            self.flight = None;
        }
        if !self.over.moving() {
            return details.into_any_element();
        }
        if let Some(flight) = &self.flight {
            flight.moves(share, to_list);
        }
        let list = self.list(window, cx);
        let layer = || div().absolute().inset_0();
        // Hides the list. Without a color that could, that fades instead.
        let cover = theme::page_cover();
        let covers = layer()
            .occlude()
            .when_some(cover, |this, cover| this.bg(cover));
        let page = match &self.flight {
            Some(flight) => {
                let page = GROW
                    .at(1.)
                    .reachable(!to_list)
                    .apply(layer().child(details));
                layer().child(flight.page(page)).into_any_element()
            }
            None => {
                let place = PART.at(share).reachable(!to_list);
                place.apply(layer().child(details)).into_any_element()
            }
        };
        div()
            .size_full()
            .relative()
            .child(
                layer()
                    .when(cover.is_none(), |this| this.opacity(1. - share.min(1.)))
                    .child(list),
            )
            .child(FADE.at(share).reachable(!to_list).apply(covers))
            .child(page)
            .into_any_element()
    }
}
