//! Copies of whole instances, which take minutes and can be given up.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{bail, ensure};
use quadrant_core::Result;

use super::{Launcher, lock};

const GIVEN_UP: &str = "it was given up";

/// Gives a copy up. All copies of this are the same.
#[derive(Debug, Clone, Default)]
pub struct GiveUp(Arc<AtomicBool>);

impl GiveUp {
    pub fn now(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_asked(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    /// Fails once it is asked for.
    pub(super) fn check(&self) -> Result<()> {
        ensure!(!self.is_asked(), GIVEN_UP);
        Ok(())
    }

    /// What `other` has, or a failure soon after this is asked for: a server can
    /// take a minute to answer.
    pub(super) async fn or<T>(&self, other: impl Future<Output = Result<T>>) -> Result<T> {
        let asked = async {
            while !self.is_asked() {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        };
        tokio::select! {
            biased;
            () = asked => bail!(GIVEN_UP),
            result = other => result,
        }
    }
}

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
        let is_other = |other: &GiveUp| !Arc::ptr_eq(&other.0, &self.give_up.0);
        lock(&self.launcher.inner.copies).retain(is_other);
        // It may have been all that the launcher was still shown for.
        self.launcher.decide();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn what_never_ends_can_be_given_up() {
        let give_up = GiveUp::default();
        assert_eq!(give_up.or(async { Ok(1) }).await.unwrap(), 1);
        let asked = give_up.clone();
        let (result, ()) = tokio::join!(
            give_up.or(std::future::pending::<Result<()>>()),
            async move { asked.now() }
        );
        assert_eq!(result.unwrap_err().to_string(), GIVEN_UP);
    }
}
