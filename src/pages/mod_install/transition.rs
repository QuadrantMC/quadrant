//! How an install page comes and goes.

use gpui::{App, Bounds, Pixels, Window};

use super::OpenedFrom;
use crate::motion::{GROW, PAGE, Placed, Ramp};

/// How much of its way the details panel has gone when the other panels start
/// to come in. On the way back they are gone by then.
const REST_WAITS: f32 = 0.4;

/// A page opened from a card grows out of it, shrinks back into it as it closes
/// and may turn back anywhere on the way. Any other comes in as a page switch
/// does and leaves at once.
pub struct Transition {
    card: Option<Bounds<Pixels>>,
    shown: Ramp,
    closing: bool,
}

/// Where a frame of the transition puts the page.
pub struct Frame {
    pub page: Placed,
    /// The card the details are on their way from or to, and how much of the way
    /// back to it is left. `None` when they are in their place.
    pub details: Option<(Bounds<Pixels>, f32)>,
    /// The other panels.
    pub rest: Placed,
}

impl Transition {
    pub fn new(from: &OpenedFrom) -> Self {
        Self {
            card: match from {
                OpenedFrom::Card(bounds) => Some(*bounds),
                OpenedFrom::Link { .. } => None,
            },
            shown: Ramp::default(),
            closing: false,
        }
    }

    pub fn frame(&mut self, window: &Window, cx: &App) -> Frame {
        let Some(card) = self.card else {
            let share = self.shown.toward(true, PAGE, window, cx);
            return Frame {
                page: PAGE.at(share),
                details: None,
                rest: PAGE.at(1.),
            };
        };
        let share = self.shown.toward(!self.closing, GROW, window, cx);
        let moves = self.closing || self.shown.moving();
        let rest = (share - REST_WAITS) / (1. - REST_WAITS);
        Frame {
            page: GROW.at(1.).reachable(!self.closing),
            details: moves.then(|| (card, (1. - share).min(1.))),
            rest: GROW.at(rest.max(0.)),
        }
    }

    pub fn closing(&self) -> bool {
        self.closing
    }

    /// Whether the page is back in its card, and so to be taken away.
    pub fn over(&self) -> bool {
        self.closing && !self.shown.moving()
    }

    /// Sends the page back into its card from where it is. Answers whether it has
    /// any way to go: not without a card, nor before a frame showed it.
    pub fn close(&mut self, cx: &App) -> bool {
        self.closing = self.card.is_some() && self.shown.send(false, GROW, cx);
        self.closing
    }

    /// Turns a page around that closes into `from`, and answers whether it did.
    pub fn reopen(&mut self, from: &OpenedFrom) -> bool {
        let same = matches!(from, OpenedFrom::Card(card) if self.card == Some(*card));
        let turns = self.closing && same;
        self.closing &= !turns;
        turns
    }
}
