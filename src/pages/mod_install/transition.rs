//! How an install page comes and goes.

use gpui::{AnyElement, App, IntoElement, Window};

use super::OpenedFrom;
use crate::motion::{self, CardId, Flight, GROW, PAGE, Placed, Ramp};

/// A page opened from a card grows out of it, turns back into it as it closes
/// and may turn around anywhere on the way. Any other comes in as a page switch
/// does and leaves at once.
pub struct Transition {
    card: Option<CardId>,
    /// While the page is on its way.
    flight: Option<Flight>,
    shown: Ramp,
    closing: bool,
}

impl Transition {
    pub fn new(from: &OpenedFrom) -> Self {
        let card = match from {
            OpenedFrom::Card(card) => Some(card.clone()),
            OpenedFrom::Link { .. } => None,
        };
        Self {
            flight: card.clone().map(Flight::out_of),
            card,
            shown: Ramp::default(),
            closing: false,
        }
    }

    /// Moves the page on, before it is drawn, and answers where it is.
    pub fn frame(&mut self, window: &Window, cx: &App) -> Placed {
        if self.card.is_none() {
            return PAGE.at(self.shown.toward(true, PAGE, window, cx));
        }
        let share = self.shown.toward(!self.closing, GROW, window, cx);
        if !self.closing && !self.shown.moving() {
            self.flight = None;
        }
        if let Some(flight) = &self.flight {
            flight.moves(share, self.closing);
        }
        Placed::THERE.reachable(!self.closing)
    }

    /// `page` as far as it is out of its card.
    pub fn draw(&self, page: impl IntoElement) -> AnyElement {
        match &self.flight {
            Some(flight) => flight.page(page).into_any_element(),
            None => page.into_any_element(),
        }
    }

    pub fn closing(&self) -> bool {
        self.closing
    }

    /// Whether the page is still on its way out of its card this frame. Ask
    /// [`Self::beneath`] first, which finds out where it is.
    pub fn growing(&self) -> bool {
        self.flight.is_some() && !self.closing && self.shown.moving()
    }

    /// How opaque what the page lies over is this frame, for what is drawn
    /// before the page.
    pub fn beneath(&mut self, cx: &App) -> f32 {
        match self.card {
            Some(_) => motion::beneath(self.shown.ahead(!self.closing, GROW, cx)),
            None => 1.,
        }
    }

    /// Whether the page is back in its card, and so to be taken away.
    pub fn over(&self) -> bool {
        self.closing && !self.shown.moving()
    }

    /// Sends the page back into its card from where it is. Answers whether it has
    /// any way to go: not without a card, nor before a frame showed it.
    pub fn close(&mut self, cx: &App) -> bool {
        self.closing = self.card.is_some() && self.shown.send(false, GROW, cx);
        if self.closing && self.flight.is_none() {
            self.flight = self.card.clone().map(Flight::out_of);
        }
        self.closing
    }

    /// Turns a page around that closes into `from`, and answers whether it did.
    pub fn reopen(&mut self, from: &OpenedFrom) -> bool {
        let same = matches!(from, OpenedFrom::Card(card) if self.card.as_ref() == Some(card));
        let turns = self.closing && same;
        self.closing &= !turns;
        turns
    }
}
