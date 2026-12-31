//! How a pack's mods, or the page of an entry, come over the list and go back
//! into it.

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement, MouseDownEvent, ParentElement as _,
    Render, Styled as _, Window, div, prelude::FluentBuilder as _,
};

use super::{ModpacksPage, View};
use crate::{
    motion::{self, FADE, GROW, PART},
    theme,
};

impl Render for ModpacksPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layers = self.layers(window, cx);
        div()
            .size_full()
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if this.opened_by_press && event.click_count > 1 {
                    cx.stop_propagation();
                } else {
                    this.opened_by_press = false;
                }
            }))
            .child(layers)
    }
}

impl ModpacksPage {
    fn layers(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        for modpack in self.sync_conflicts.drain(..) {
            let page = cx.entity();
            window.defer(cx, move |window, cx| {
                page.update(cx, |page, cx| page.confirm_sync_anyway(modpack, window, cx))
            });
        }
        // A pack's mods grow out of its card over the list and shrink back into
        // it, and turn back wherever they are.
        let to_list = matches!(self.view, View::List);
        let play = if self.flight.is_some() { GROW } else { PART };
        let share = self.over.toward(!to_list, play, window, cx);
        if !self.over.moving() {
            self.leaving = None;
            self.flight = None;
        }
        let pack = match &self.leaving {
            Some(leaving) if to_list => leaving,
            _ => &self.view,
        };
        // By now the card may be off screen or gone.
        if self.flight.is_some() && self.list.read(cx).cards.were_drawn() {
            let shown = pack.card(cx);
            let card = self.list.update(cx, |list, cx| {
                shown.and_then(|shown| list.card_of(&shown, cx))
            });
            self.flight = self
                .flight
                .take()
                .filter(|it| Some(it.card()) == card.as_ref());
        }
        if let Some(flight) = &self.flight {
            flight.moves(share, to_list);
        }
        let current = self.view.element(&self.list);
        let Some(leaving) = &self.leaving else {
            return current;
        };
        let leaving = leaving.element(&self.list);
        let (under, over) = match to_list {
            true => (current, leaving),
            false => (leaving, current),
        };
        let layer = || div().absolute().inset_0();
        // Hides what is under. Without a color that could, that fades instead.
        let cover = theme::page_cover();
        let beneath = match self.flight {
            Some(_) => motion::beneath(share),
            None => 1. - share.min(1.),
        };
        let covers = layer()
            .occlude()
            .when_some(cover, |this, cover| this.bg(cover));
        let over = match &self.flight {
            Some(flight) => {
                let page = GROW.at(1.).reachable(!to_list).apply(layer().child(over));
                layer().child(flight.page(page)).into_any_element()
            }
            None => {
                let place = PART.at(share).reachable(!to_list);
                place.apply(layer().child(over)).into_any_element()
            }
        };
        div()
            .size_full()
            .relative()
            .child(
                layer()
                    .when(cover.is_none(), |this| this.opacity(beneath))
                    .child(under),
            )
            .child(FADE.at(share).reachable(!to_list).apply(covers))
            .child(over)
            .into_any_element()
    }
}
