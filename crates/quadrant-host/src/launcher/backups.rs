//! The worlds that are backed up before a game starts, because it is no longer
//! what they were last played with.
//!
//! Nothing here keeps the game from starting. What went wrong is told with
//! [`InstanceChange::NotBackedUp`] and is in the game's log.

use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use chrono::{DateTime, Utc};
use quadrant_core::{
    Result,
    error::ErrorCode,
    events::{InstanceChange, NotBackedUp},
    give_up::GiveUp,
    launcher::{
        instance::Instance,
        worlds::{
            self,
            backups::{self, Backup, PutBack},
            played_with::{Setup, Setups},
        },
    },
    models::{InstallProgress, LogLevel, Step, Transfer},
};

use super::{InstanceState, Launcher, lock, slot::Job, slot::Slot};

/// How often it is told how far they are.
const EVERY: Duration = Duration::from_millis(50);

/// What came of it, for whoever starts the game.
#[derive(Default)]
pub(super) struct BackedUp {
    /// What the worlds are played with from now on.
    setup: Option<Setup>,
    was_skipped: bool,
    /// What the game's log says of it.
    pub(super) notes: Vec<(LogLevel, String)>,
}

/// One world that has to be backed up.
struct Due {
    folder: String,
    size: u64,
}

/// Follows how far all of them are.
struct Meter<'a> {
    launcher: &'a Launcher,
    id: &'a str,
    job: &'a Job,
    done: Transfer,
    told: Option<Instant>,
}

impl Meter<'_> {
    fn add(&mut self, bytes: u64) {
        self.done.bytes_done += bytes;
        if self.told.is_none_or(|told| told.elapsed() >= EVERY) {
            self.told = Some(Instant::now());
            self.tell();
        }
    }

    /// A world that Minecraft or a tool changed meanwhile isn't as big as it was.
    fn finish(&mut self) {
        self.done.bytes_done = self.done.bytes;
        self.tell();
    }

    fn tell(&self) {
        let progress = InstallProgress {
            step: Step::Backup,
            transfer: self.done,
        };
        *lock(&self.job.state) = InstanceState::Installing {
            progress: Some(progress),
        };
        self.launcher
            .tell(self.id, InstanceChange::Installing(progress));
    }
}

impl Launcher {
    /// Backs up the worlds that the game would open with other mods than they
    /// were last played with, if that is `wanted`. Its progress is an install's.
    /// Nothing is left to do if the mods are as they were at the last call,
    /// which came to `before`.
    pub(super) async fn back_up_changed(
        &self,
        slot: &Slot,
        instance: &Instance,
        wanted: bool,
        before: BackedUp,
    ) -> BackedUp {
        let wanted = wanted && !before.was_skipped;
        let give_up = GiveUp::default();
        *lock(&slot.job.backups) = Some(give_up.clone());
        // Also while the start is given up, which nobody waits for.
        let _ends = give_up.when_dropped();
        let (launcher, job) = (self.clone(), slot.job.clone());
        let instance = instance.clone();
        let id = instance.id().to_string();
        let work = move || launcher.back_up_now(&instance, &job, wanted, before, &give_up);
        let done = tokio::task::spawn_blocking(work).await;
        *lock(&slot.job.backups) = None;
        done.map_err(anyhow::Error::from)
            .and_then(|done| done)
            .unwrap_or_else(|error| {
                log::warn!("Couldn't look for worlds to back up: {error:#}");
                self.tell(
                    &id,
                    InstanceChange::NotBackedUp(NotBackedUp {
                        worlds: Vec::new(),
                        no_room: false,
                    }),
                );
                BackedUp {
                    notes: vec![(
                        LogLevel::Warning,
                        format!("Worlds couldn't be backed up: {error:#}"),
                    )],
                    ..BackedUp::default()
                }
            })
    }

    fn back_up_now(
        &self,
        instance: &Instance,
        job: &Arc<Job>,
        wanted: bool,
        before: BackedUp,
        give_up: &GiveUp,
    ) -> Result<BackedUp> {
        let id = instance.id();
        let game = self.game_folder(id)?;
        let loader = instance.loader.as_ref().map(|loader| loader.kind);
        let setup = Setup::now(&game, &instance.minecraft_version, loader);
        if before.setup.as_ref() == Some(&setup) {
            return Ok(before);
        }
        let mut notes = Vec::new();
        // The search for a broken mod plays with a copy of a world.
        let due = match wanted && instance.stands_in_for().is_none() {
            true => due(&self.inner.instances.folder(id)?, &game, &setup),
            false => Vec::new(),
        };
        let meter = std::cell::RefCell::new(Meter {
            launcher: self,
            id,
            job,
            done: Transfer {
                files: due.len() as u64,
                bytes: due.iter().map(|due| due.size).sum(),
                ..Transfer::default()
            },
            told: None,
        });
        let mut failed = NotBackedUp {
            worlds: Vec::new(),
            no_room: true,
        };
        for Due { folder, .. } in due {
            let on_bytes = |bytes| meter.borrow_mut().add(bytes);
            let made = backups::back_up_automatically(&game, &folder, &on_bytes, give_up);
            meter.borrow_mut().done.files_done += 1;
            match made {
                Ok(made) => notes.push((
                    LogLevel::Info,
                    format!(
                        "The world {folder} was last played with another game or other mods, so it was backed up to {}",
                        made.display()
                    ),
                )),
                Err(_) if give_up.is_asked() => {
                    let text = "Worlds that other mods were played with weren't backed up, since that was skipped";
                    notes.push((LogLevel::Info, text.to_string()));
                    break;
                }
                Err(error) => {
                    failed.no_room &= ErrorCode::classify(&error) == Some(ErrorCode::DiskFull);
                    let text = format!("The world {folder} couldn't be backed up: {error:#}");
                    log::warn!("{text}");
                    notes.push((LogLevel::Warning, text));
                    failed.worlds.push(worlds::name_of(&game, &folder));
                }
            }
        }
        if meter.borrow().done.files > 0 && !give_up.is_asked() {
            meter.borrow_mut().finish();
        }
        if !failed.worlds.is_empty() {
            self.tell(id, InstanceChange::NotBackedUp(failed));
        }
        Ok(BackedUp {
            setup: Some(setup),
            was_skipped: before.was_skipped || give_up.is_asked(),
            notes,
        })
    }

    /// Notes what the worlds are played with since the game was `started`.
    pub(super) fn note_setup(&self, id: &str, backed_up: BackedUp, started: DateTime<Utc>) {
        let Some(setup) = backed_up.setup else {
            return;
        };
        let noted = self
            .inner
            .instances
            .folder(id)
            .and_then(|folder| Setups::note(&folder, setup, started));
        if let Err(error) = noted {
            log::warn!("Couldn't note what {id:?} is played with: {error:#}");
        }
    }

    /// Notes that the worlds aren't played with that any more.
    pub(super) fn note_end(&self, id: &str, end: DateTime<Utc>) {
        let folder = self.inner.instances.folder(id);
        if let Err(error) = folder.and_then(|folder| Setups::note_end(&folder, end)) {
            log::warn!("Couldn't note when the game of {id:?} ended: {error:#}");
        }
    }

    /// Has the game that is being started not wait for the backups of its
    /// worlds. The one under way is dropped.
    pub fn skip_backups(&self, id: &str) {
        let job = lock(&self.inner.jobs).get(id).cloned();
        if let Some(give_up) = job.and_then(|job| lock(&job.backups).clone()) {
            give_up.now();
        }
    }

    /// The backups of one world, or of all that the instance has or had. See
    /// [`backups::list`].
    pub async fn world_backups(&self, id: &str, world: Option<&str>) -> Result<Vec<Backup>> {
        let world = world.map(str::to_string);
        self.read(id, move |game| Ok(backups::list(game, world.as_deref())))
            .await
    }

    /// See [`backups::restore_as_new`].
    pub async fn restore_world_as_new(
        &self,
        id: &str,
        backup: &str,
        name: Option<&str>,
    ) -> Result<String> {
        let (backup, name) = (backup.to_string(), name.map(str::to_string));
        self.hold(id, move |held| {
            backups::restore_as_new(&held.game_folder, &backup, name.as_deref())
        })
        .await
    }

    /// See [`backups::restore_in_place`].
    pub async fn restore_world(&self, id: &str, backup: &str) -> Result<PutBack> {
        let backup = backup.to_string();
        self.hold(id, move |held| {
            backups::restore_in_place(&held.game_folder, &backup, &held.deleted)
        })
        .await
    }
}

/// The worlds that were last played with something else, unless a backup has
/// them as they are.
fn due(instance: &Path, game: &Path, setup: &Setup) -> Vec<Due> {
    let changed = Setups::read(instance).changed(game, setup);
    let due = backups::not_backed_up(game, changed).into_iter();
    due.map(|folder| Due {
        size: backups::size(game, &folder).unwrap_or_default(),
        folder,
    })
    .collect()
}
