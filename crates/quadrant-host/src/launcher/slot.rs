//! One thing at a time per instance: whoever does something to one holds its
//! [`Slot`].

use std::{
    fs::{File, TryLockError},
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use quadrant_core::{
    Result,
    error::ErrorCode,
    events::{GameEnd, InstanceChange},
    give_up::GiveUp,
};
use tokio::sync::watch;

use super::{InstanceState, Launcher, lock, record::Record};

/// How to end a game.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stop {
    /// Ask it to, which saves the world, and end it by force if that takes too
    /// long.
    Politely,
    ByForce,
}

/// What this process does with an instance.
pub(super) struct Job {
    pub(super) state: Mutex<InstanceState>,
    /// Gives up the backups that a start waits for now.
    pub(super) backups: Mutex<Option<GiveUp>>,
    stop: watch::Sender<Option<Stop>>,
    /// Set once the job is over, with how the game ended if there was one.
    over: watch::Sender<Option<Option<GameEnd>>>,
}

impl Job {
    /// Asks for the end. Asking again can only make it more forceful.
    pub(super) fn stop(&self, how: Stop) {
        self.stop.send_modify(|stop| *stop = (*stop).max(Some(how)));
    }

    /// What was asked for, as it changes.
    pub(super) fn stops(&self) -> watch::Receiver<Option<Stop>> {
        self.stop.subscribe()
    }

    pub(super) async fn asked_to_stop(&self) {
        // The sender is in `self`, so it can't be gone.
        let _ = self.stops().wait_for(Option::is_some).await;
    }

    pub(super) async fn over(&self) -> Option<GameEnd> {
        let mut over = self.over.subscribe();
        let end = over.wait_for(Option::is_some).await;
        end.ok().and_then(|end| (*end).clone().flatten())
    }
}

/// The right to do something with an instance, which ends when it is dropped.
pub(crate) struct Slot {
    launcher: Launcher,
    pub(super) id: String,
    pub(super) job: Arc<Job>,
    /// Keeps other processes away.
    file: Option<File>,
    /// Lets them know that this is an install.
    installing: Option<File>,
    /// What is told of the end, if anybody heard of the start.
    pub(super) farewell: Option<InstanceChange>,
}

impl Slot {
    pub(super) fn unlock_file(&mut self) {
        self.file = None;
    }

    /// From here until [`Self::end_install`] or the end, [`is_installing`] says
    /// so in every process.
    pub(super) fn begin_install(&mut self) -> Result<()> {
        let folder = self.launcher.inner.instances.run_folder(&self.id)?;
        let file = open_lock(&folder.join(INSTALLING))?;
        // Only somebody who looks can have it, for a moment.
        file.lock()?;
        self.installing = Some(file);
        Ok(())
    }

    /// Once the game's record is there.
    pub(super) fn end_install(&mut self) {
        self.installing = None;
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.file = None;
        self.installing = None;
        lock(&self.launcher.inner.jobs).remove(&self.id);
        let farewell = self.farewell.take();
        let end = match &farewell {
            Some(InstanceChange::Ended(end)) => Some(end.clone()),
            _ => None,
        };
        // After it is free, so that whoever hears of it can start it again.
        self.job.over.send_replace(Some(end));
        if let Some(farewell) = farewell {
            self.launcher.tell(&self.id, farewell);
        }
    }
}

/// Another process looks at a record for a moment, or has just let go.
const TRIES: usize = 10;

impl Launcher {
    /// Fails with `InstanceRunning` while anything else has the instance.
    pub(crate) async fn claim(&self, id: &str) -> Result<Slot> {
        let folder = self.inner.instances.run_folder(id)?;
        let job = Arc::new(Job {
            state: Mutex::default(),
            backups: Mutex::default(),
            stop: watch::Sender::new(None),
            over: watch::Sender::new(None),
        });
        let mut slot = {
            let mut jobs = lock(&self.inner.jobs);
            if jobs.contains_key(id) {
                return Err(ErrorCode::InstanceRunning.into());
            }
            jobs.insert(id.to_string(), job.clone());
            Slot {
                launcher: self.clone(),
                id: id.to_string(),
                job,
                file: None,
                installing: None,
                farewell: None,
            }
        };
        for _ in 0..TRIES {
            slot.file = try_lock(&folder)?;
            if slot.file.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        if slot.file.is_none() {
            return Err(ErrorCode::InstanceRunning.into());
        }
        if let Some(record) = Record::read(&folder) {
            if record.is_running() {
                return Err(ErrorCode::InstanceRunning.into());
            }
            self.settle(id, &record, None);
        }
        Ok(slot)
    }
}

/// Takes the lock of an instance's run folder, unless another process has it.
pub(super) fn try_lock(folder: &Path) -> Result<Option<File>> {
    std::fs::create_dir_all(folder)?;
    let file = open_lock(&folder.join("lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}

fn open_lock(path: &Path) -> std::io::Result<File> {
    let mut options = File::options();
    options.create(true).truncate(false).write(true).open(path)
}

/// The file in an instance's run folder that is locked while it is installed.
const INSTALLING: &str = "installing";

/// Whether any process installs the instance of this run folder.
pub(super) fn is_installing(folder: &Path) -> bool {
    File::open(folder.join(INSTALLING))
        .is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}
