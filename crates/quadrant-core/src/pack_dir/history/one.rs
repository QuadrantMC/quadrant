//! A change in several steps, between which the lock is free. They go back
//! together, unless somebody else changed the modpack in between: then the next
//! step keeps another point, so that what they did isn't lost.

use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{History, PackDir, Reason, Seen};

/// What everything done through one [`PackDir`] belongs to.
#[derive(Debug)]
pub(in crate::pack_dir) struct OneChange {
    reason: Reason,
    steps: Mutex<Steps>,
}

#[derive(Debug, Default)]
struct Steps {
    /// From before the first one, if that could be kept.
    point: Option<u32>,
    /// Whether one of them kept another point.
    is_split: bool,
    left: Left,
}

/// What the modpack was when the last step was done.
#[derive(Debug, Default)]
enum Left {
    #[default]
    NotStarted,
    AtWork,
    As(Seen),
    Unknown,
}

impl OneChange {
    pub fn new(reason: Reason) -> Self {
        Self {
            reason,
            steps: Mutex::default(),
        }
    }

    fn steps(&self) -> MutexGuard<'_, Steps> {
        self.steps.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The point that leads back from all of it.
    pub(super) fn point(&self) -> Option<u32> {
        let steps = self.steps();
        steps.point.filter(|_| !steps.is_split)
    }

    /// Begins a step. `keep` makes a point, if this needs one.
    pub(super) fn step(&self, history: &History<'_>, keep: impl FnOnce(Reason) -> Option<u32>) {
        let mut steps = self.steps();
        let is_alone = |left: &Seen| {
            let now = history.now(std::iter::empty());
            let last = history.numbers().ok().and_then(|mut numbers| numbers.pop());
            now.is_ok_and(|now| now.is_same(left)) && (steps.point.is_none() || steps.point == last)
        };
        match &steps.left {
            Left::AtWork => return,
            Left::As(left) if is_alone(left) => {}
            Left::NotStarted => steps.point = keep(self.reason),
            Left::As(_) | Left::Unknown => {
                steps.is_split = true;
                steps.point = keep(self.reason);
            }
        }
        steps.left = Left::AtWork;
    }
}

/// Notes what a step left, as long as nobody else can change it.
pub(in crate::pack_dir) struct Leaves(PackDir);

impl Leaves {
    pub fn of(pack: &PackDir) -> Option<Self> {
        pack.one.is_some().then(|| Self(pack.clone()))
    }
}

impl Drop for Leaves {
    fn drop(&mut self) {
        let Some(one) = &self.0.one else { return };
        let mut steps = one.steps();
        if matches!(steps.left, Left::AtWork) {
            let now = History::of(&self.0).now(std::iter::empty());
            steps.left = now.map_or(Left::Unknown, Left::As);
        }
    }
}
