//! How an install page comes and goes.

use gpui::{Bounds, Pixels, Window};

use super::OpenedFrom;
use crate::motion::{self, Clock, HeroFrame};

/// A page opened from a card grows out of it and shrinks back into it as it
/// closes, as `ModInstallPage`'s `expanded` page does. Any other enters as a
/// page switch does, `initial {y: 24, opacity: 0}`, and leaves at once.
pub struct Transition {
    card: Option<Bounds<Pixels>>,
    closing: bool,
    clock: Clock,
}

/// Where a frame of the transition puts the page.
#[derive(Clone, Copy)]
pub enum Frame {
    /// The whole page this far below its place, and this opaque.
    Entering(Pixels, f32),
    /// The details between the card and their place, the other panels around
    /// them.
    Hero(Bounds<Pixels>, HeroFrame),
}

impl Transition {
    pub fn new(from: &OpenedFrom) -> Self {
        Self {
            card: match from {
                OpenedFrom::Card(bounds) => Some(*bounds),
                OpenedFrom::Link { .. } => None,
            },
            closing: false,
            clock: Clock::Pending,
        }
    }

    /// This frame of the transition, `None` at rest.
    pub fn frame(&mut self, window: &mut Window) -> Option<Frame> {
        let Some(card) = self.card else {
            let elapsed = self.clock.elapsed(motion::ENTER, window)?;
            let (offset, opacity) = motion::enter(elapsed, false);
            return Some(Frame::Entering(offset, opacity));
        };
        let frame = if self.closing {
            // Held at the card until the page is taken away.
            let elapsed = self.clock.elapsed(motion::HERO_COLLAPSE, window);
            motion::hero_close(elapsed.unwrap_or(motion::HERO_COLLAPSE))
        } else {
            motion::hero_open(self.clock.elapsed(motion::HERO_OPEN, window)?)
        };
        Some(Frame::Hero(card, frame))
    }

    pub fn closing(&self) -> bool {
        self.closing
    }

    /// Starts to shrink into the card, unless there is none or the page still
    /// grows out of it. Answers whether it does.
    pub fn shrink(&mut self) -> bool {
        if self.card.is_none() || !matches!(self.clock, Clock::Rest) {
            return false;
        }
        self.closing = true;
        self.clock.restart();
        true
    }

    /// Ends the entrance, which takes as long in a test as it does on screen.
    #[cfg(test)]
    pub fn finish(&mut self) {
        self.clock = Clock::Rest;
    }
}
