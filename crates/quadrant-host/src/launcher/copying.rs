//! Copies of whole instances, which take minutes and can be given up.

use quadrant_core::give_up::GiveUp;

use super::{Launcher, lock};

/// A copy that is under way until this is dropped.
pub(super) struct Copying {
    launcher: Launcher,
    give_up: GiveUp,
}

impl Launcher {
    pub(super) fn copying(&self, give_up: &GiveUp) -> Copying {
        lock(&self.inner.copies).push(give_up.clone());
        Copying {
            launcher: self.clone(),
            give_up: give_up.clone(),
        }
    }

    pub(super) fn is_copying(&self) -> bool {
        !lock(&self.inner.copies).is_empty()
    }

    /// Gives up every copy, since the process doesn't end before they do.
    pub fn give_up_copies(&self) {
        lock(&self.inner.copies).iter().for_each(GiveUp::now);
    }
}

impl Drop for Copying {
    fn drop(&mut self) {
        lock(&self.launcher.inner.copies).retain(|other| !other.is_same(&self.give_up));
        // It may have been all that the launcher was still shown for.
        self.launcher.decide();
    }
}
