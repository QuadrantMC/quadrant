//! Telling work that takes minutes that nobody waits for it any more.

use std::{
    sync::{
        Arc, PoisonError, RwLock, RwLockReadGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{bail, ensure};

use crate::Result;

const GIVEN_UP: &str = "it was given up";

/// Gives work up. All copies of this are the same.
#[derive(Debug, Clone, Default)]
pub struct GiveUp(Arc<GivenUp>);

#[derive(Debug, Default)]
struct GivenUp {
    is_so: AtomicBool,
    /// Read by whoever writes files.
    writing: RwLock<()>,
}

impl GiveUp {
    pub fn now(&self) {
        self.0.is_so.store(true, Ordering::SeqCst);
    }

    pub fn is_asked(&self) -> bool {
        self.0.is_so.load(Ordering::SeqCst)
    }

    pub fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Fails once it is asked for.
    pub fn check(&self) -> Result<()> {
        ensure!(!self.is_asked(), GIVEN_UP);
        Ok(())
    }

    /// What `other` has, or a failure soon after this is asked for: a server can
    /// take a minute to answer.
    pub async fn or<T>(&self, other: impl Future<Output = Result<T>>) -> Result<T> {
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

    /// Hold the result while writing files, and [`Self::check`] often.
    pub(crate) fn writing(&self) -> Result<RwLockReadGuard<'_, ()>> {
        let writing = self.0.writing.read();
        self.check()?;
        Ok(writing.unwrap_or_else(PoisonError::into_inner))
    }

    /// Gives up when the result is dropped, as the future is that waits for a
    /// thread's work. Nothing is written any more after that, so the folder
    /// can be deleted.
    pub fn when_dropped(&self) -> GivesUp {
        GivesUp(self.clone())
    }
}

/// See [`GiveUp::when_dropped`].
pub struct GivesUp(GiveUp);

impl Drop for GivesUp {
    fn drop(&mut self) {
        self.0.now();
        drop(self.0.0.writing.write());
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
        assert!(give_up.writing().is_err());
    }
}
