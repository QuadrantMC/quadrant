//! The Instances page: Quadrant's own Minecraft instances (`list`), or one of
//! them (`details`). A dialog makes one (`create`) with the same fields that
//! change its Minecraft version and loader (`game`). How it starts is in the
//! `options`, which the Settings page has too, for what every instance follows.
//!
//! The instances and what is done to them are in [`crate::instances`].

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Window, div,
};
use gpui_component::{GlobalState, scroll::ScrollableElement as _};

use crate::{
    instances::{Instances, Op},
    motion,
    ops::InFlight,
    pages::mod_grid::WidthProbe,
};

mod choose;
mod create;
pub mod defaults;
mod details;
mod dialogs;
mod game;
mod list;
mod log_view;
mod menu;
mod options;
#[cfg(feature = "screenshot")]
mod preview;
#[cfg(test)]
mod tests;
mod ui;

pub use choose::{Purpose as ChooseFor, open as choose_instance};
#[cfg(feature = "screenshot")]
pub use details::Tab;
use details::{Back, Details};

/// The page. Without `open` it shows the list.
pub struct InstancesPage {
    instances: Entity<Instances>,
    open: Option<(Entity<Details>, Subscription)>,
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
            width: WidthProbe::default(),
            closes_a_menu: false,
        }
    }

    /// Something else may have changed the instances meanwhile, such as
    /// `quadrantmc`.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        Instances::changed(cx);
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
            self.open = None;
        }
        cx.notify();
    }

    /// Shows the instance with this id.
    pub fn open(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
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
        cx.notify();
        self.open.take().is_some()
    }
}

impl Render for InstancesPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((details, _)) = &self.open {
            let id = SharedString::from(format!("instance:{}", details.read(cx).id()));
            let details = div().size_full().child(details.clone());
            return motion::entering(details, id, motion::PAGE).into_any_element();
        }
        div()
            .id("instances")
            .size_full()
            // Before the open menu hears of the press and closes.
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.closes_a_menu = GlobalState::is_in_deferred_context(cx);
            }))
            .overflow_y_scrollbar()
            .child(self.render_list(cx))
            .into_any_element()
    }
}
