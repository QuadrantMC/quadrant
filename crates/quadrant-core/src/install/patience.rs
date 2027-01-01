//! Waiting when a provider says that it is asked too much, which a whole
//! modpack's questions can come to.

use std::{
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use tokio::time::Instant;

use crate::{Result, error::ErrorCode};

/// Three of these are as long as the minute Modrinth counts requests for.
const PAUSE: Duration = if cfg!(test) {
    Duration::from_millis(20)
} else {
    Duration::from_secs(20)
};
const PAUSES: u32 = 3;

/// Shared by everything that is asked at the same time, so that all of it
/// pauses together. Copies of it are the same.
#[derive(Clone)]
pub(super) struct Patience(Arc<Mutex<Pauses>>);

struct Pauses {
    left: u32,
    until: Option<Instant>,
    /// Whether nobody is asked any more.
    is_over: bool,
}

impl Patience {
    pub fn new() -> Self {
        Self::with(PAUSES)
    }

    /// For what somebody waits for: the first refusal is the answer.
    pub fn none() -> Self {
        Self::with(0)
    }

    fn with(left: u32) -> Self {
        Self(Arc::new(Mutex::new(Pauses {
            left,
            until: None,
            is_over: false,
        })))
    }

    /// What `asks` is answered with, which is called again after a pause.
    pub async fn ask<T, F>(&self, asks: impl Fn() -> F) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        loop {
            while let Some(until) = self.paused_until() {
                tokio::time::sleep_until(until).await;
            }
            if self.pauses().is_over {
                return Err(ErrorCode::RateLimited.into());
            }
            let started = Instant::now();
            let answer = asks().await;
            let is_too_much = answer
                .as_ref()
                .is_err_and(|error| ErrorCode::classify(error) == Some(ErrorCode::RateLimited));
            if !is_too_much || !self.pause(started) {
                return answer;
            }
        }
    }

    /// Whether to ask again what was asked at `started`, after a pause.
    fn pause(&self, started: Instant) -> bool {
        let mut pauses = self.pauses();
        // Another one that was asked at the same time was told first.
        if pauses.until.is_some_and(|until| until > started) {
            return true;
        }
        if pauses.left == 0 {
            pauses.is_over = true;
            return false;
        }
        pauses.left -= 1;
        pauses.until = Some(Instant::now() + PAUSE);
        log::info!("A provider is asked too much, waiting");
        true
    }

    fn paused_until(&self) -> Option<Instant> {
        self.pauses().until.filter(|it| *it > Instant::now())
    }

    fn pauses(&self) -> MutexGuard<'_, Pauses> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[tokio::test]
    async fn who_is_asked_too_much_is_asked_again_later_and_not_forever() {
        let asked = Cell::new(0);
        let refuses = |times: u32| {
            asked.set(0);
            let asked = &asked;
            move || async move {
                asked.set(asked.get() + 1);
                match asked.get() > times {
                    true => Ok(asked.get()),
                    false => Err(ErrorCode::RateLimited.into()),
                }
            }
        };
        assert_eq!(Patience::new().ask(refuses(2)).await.unwrap(), 3);
        let patience = Patience::new();
        let error = patience.ask(refuses(99)).await.unwrap_err();
        assert!(crate::error::is_temporary(&error));
        assert_eq!(asked.get(), PAUSES + 1);
        assert!(patience.ask(refuses(0)).await.is_err());
        assert_eq!(asked.get(), 0, "the others aren't asked for any more");

        assert!(Patience::none().ask(refuses(1)).await.is_err());
        assert_eq!(asked.get(), 1);
    }
}
