//! What an instance does, also when another Quadrant process started its game:
//! the command line, or the app before it was closed.

use std::time::{Duration, Instant, SystemTime};

use quadrant_core::{
    Result,
    events::{GameEnd, InstanceChange},
};

use super::{InstanceState, Launcher, Stop, lock, record::Record, run::PATIENCE};

/// How often it is looked whether another process is done.
pub(super) const LOOK_AGAIN: Duration = Duration::from_secs(1);

/// After this long with the game of another process, this is no command that
/// only looks at it.
const SETTLED: Duration = Duration::from_secs(5);

impl Launcher {
    pub fn state(&self, id: &str) -> Result<InstanceState> {
        let job = lock(&self.inner.jobs).get(id).cloned();
        if let Some(job) = job {
            return Ok(lock(&job.state).clone());
        }
        let Some(record) = Record::read(&self.inner.instances.run_folder(id)?) else {
            return Ok(InstanceState::Idle);
        };
        if record.is_running() {
            self.watch(id, &record);
            return Ok(InstanceState::Running { game: record.game });
        }
        self.settle_unless_locked(id, None)?;
        Ok(InstanceState::Idle)
    }

    /// Tells of the end of a game that another process started. It can't be
    /// waited for as a child, so it is looked for now and then.
    fn watch(&self, id: &str, record: &Record) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if !lock(&self.inner.watched).insert(id.to_string()) {
            return;
        }
        let (launcher, id, record) = (self.clone(), id.to_string(), record.clone());
        runtime.spawn(async move {
            let (since, mut is_shown) = (Instant::now(), false);
            while record.is_running() {
                tokio::time::sleep(LOOK_AGAIN).await;
                if !is_shown && since.elapsed() > SETTLED {
                    is_shown = true;
                    launcher.show_in_discord(&id, &record.game);
                }
            }
            lock(&launcher.inner.watched).remove(&id);
            let folder = launcher.inner.instances.run_folder(&id);
            let stopped = folder.is_ok_and(|folder| record.was_stopped(&folder));
            let before = launcher.inner.instances.get(&id);
            if let Err(error) = launcher.settle_unless_locked(&id, Some(SystemTime::now())) {
                log::warn!("Couldn't count the last game of {id:?}: {error:#}");
            }
            let after = launcher.inner.instances.get(&id);
            let seconds = match (before, after) {
                (Ok(before), Ok(after)) => after.seconds_played - before.seconds_played,
                _ => 0,
            };
            launcher.tell(
                &id,
                InstanceChange::Ended(GameEnd {
                    exit_code: None,
                    stopped,
                    crash_report: None,
                    seconds_played: seconds,
                }),
            );
        });
    }

    /// Ends what the instance does, an install included, and returns when it is
    /// over. A game gets 20 seconds to save the world, unless it is stopped by
    /// force or [`Stop::ByForce`] is asked for meanwhile. Nothing to stop is no
    /// error.
    pub async fn stop(&self, id: &str, how: Stop) -> Result<()> {
        let job = lock(&self.inner.jobs).get(id).cloned();
        if let Some(job) = job {
            job.stop(how);
            job.over().await;
            return Ok(());
        }
        let folder = self.inner.instances.run_folder(id)?;
        let Some(record) = Record::read(&folder).filter(Record::is_running) else {
            return Ok(());
        };
        log::info!("Stopping {id:?}, which another process started");
        record.mark_stopped(&folder);
        record.process.end(how);
        let mut deadline = Some(Instant::now() + PATIENCE);
        while record.is_running() {
            if deadline.is_some_and(|deadline| Instant::now() > deadline) {
                record.process.end(Stop::ByForce);
                deadline = None;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
        self.settle_unless_locked(id, Some(SystemTime::now()))
    }

    /// Waits until what this process does with the instance is over. Returns
    /// how its game ended, or `None` when it had none.
    pub async fn over(&self, id: &str) -> Option<GameEnd> {
        let job = lock(&self.inner.jobs).get(id).cloned()?;
        job.over().await
    }
}
