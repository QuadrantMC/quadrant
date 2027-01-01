//! One side of playing together: what it shows, and the task behind it.

use std::{
    sync::{Mutex, MutexGuard, PoisonError},
    time::Duration,
};

use futures::future::join_all;
use quadrant_core::{
    events::{HostEvent, PlayTogetherChange},
    ports::EventSink as _,
};
use tokio::{sync::oneshot, task::JoinHandle, time::timeout};

use crate::events::Events;

/// How long [`Seat::end`] waits for the server to hear of it.
const ENDING: Duration = Duration::from_secs(4);

/// Resolves when the user wants no more of it.
pub(super) type Stopped = oneshot::Receiver<()>;

/// At most one `S` at a time. Each has a turn, so that what belongs to an
/// earlier one changes nothing.
pub(super) struct Seat<S> {
    held: Mutex<Held<S>>,
    events: Events,
    change: PlayTogetherChange,
}

struct Held<S> {
    turn: u64,
    state: Option<S>,
    /// Dropping it stops the task.
    stop: Option<oneshot::Sender<()>>,
    /// Of this turn and of those that still say goodbye.
    tasks: Vec<JoinHandle<()>>,
}

impl<S> Seat<S> {
    pub(super) fn new(events: Events, change: PlayTogetherChange) -> Self {
        Self {
            held: Mutex::new(Held {
                turn: 0,
                state: None,
                stop: None,
                tasks: Vec::new(),
            }),
            events,
            change,
        }
    }

    fn held(&self) -> MutexGuard<'_, Held<S>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn tell(&self) {
        let event = HostEvent::PlayTogether(self.change.clone());
        self.events.publish(event);
    }

    /// Replaces what there was. Needs a Tokio runtime.
    pub(super) fn begin<F>(&self, state: S, run: impl FnOnce(u64, Stopped) -> F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let (stop, stopped) = oneshot::channel();
        {
            let mut held = self.held();
            held.turn += 1;
            held.state = Some(state);
            held.stop = Some(stop);
            held.tasks.retain(|task| !task.is_finished());
            let task = tokio::spawn(run(held.turn, stopped));
            held.tasks.push(task);
        }
        self.tell();
    }

    pub(super) fn look<T>(&self, of: impl FnOnce(&S) -> T) -> Option<T> {
        self.held().state.as_ref().map(of)
    }

    /// The turn that it is, with what `of` takes from the state.
    pub(super) fn now<T>(&self, of: impl FnOnce(&S) -> Option<T>) -> Option<(u64, T)> {
        let held = self.held();
        Some((held.turn, of(held.state.as_ref()?)?))
    }

    /// Changes the state while it still is that `turn`, and tells of it.
    pub(super) fn change(&self, turn: u64, change: impl FnOnce(&mut S)) {
        {
            let mut held = self.held();
            if held.turn != turn {
                return;
            }
            let Some(state) = &mut held.state else {
                return;
            };
            change(state);
        }
        self.tell();
    }

    pub(super) fn stop(&self) {
        let had = {
            let mut held = self.held();
            held.turn += 1;
            held.stop = None;
            held.state.take()
        };
        if had.is_some() {
            self.tell();
        }
    }

    pub(super) async fn end(&self) {
        self.stop();
        let tasks = std::mem::take(&mut self.held().tasks);
        let _ = timeout(ENDING, join_all(tasks)).await;
    }
}
