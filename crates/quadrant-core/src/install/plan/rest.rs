//! What is left to install once the updates that can't be had are given up, so
//! that one of them doesn't hold back the others.

use futures::{StreamExt as _, stream};

use super::{
    FailedUpdate, InstallPlan, LOOKUPS_AT_ONCE, PlannedFile, Wish, ask, needed_target,
    planner::{Held, Planner},
};
use crate::{
    Error, Result,
    error::{is_temporary, user_facing},
    install::FileChoice,
    models::InstalledModpack,
    modpacks::needs::PackNeeds,
    pack_dir::PackDir,
    ports::SettingsStore,
};

pub(super) struct Rest<'a> {
    pack: &'a PackDir,
    manifest: InstalledModpack,
    wishes: Vec<Wish>,
    /// Whether there was only one from the start. Its error is the install's.
    is_single: bool,
    /// Whether a new mod that has no file is given up like an update.
    only_what_exists: bool,
    failed: Vec<FailedUpdate>,
}

impl<'a> Rest<'a> {
    pub fn of(wishes: &[Wish], pack: &'a PackDir) -> Result<Self> {
        Ok(Self {
            pack,
            manifest: pack.manifest_or_empty()?,
            wishes: wishes.to_vec(),
            is_single: wishes.len() == 1,
            only_what_exists: false,
            failed: Vec::new(),
        })
    }

    pub fn of_what_exists(wishes: &[Wish], pack: &'a PackDir) -> Result<Self> {
        Ok(Self {
            is_single: false,
            only_what_exists: true,
            ..Self::of(wishes, pack)?
        })
    }

    pub async fn plan(&mut self, settings: &impl SettingsStore) -> Result<InstallPlan> {
        loop {
            let asked = self.ask_all(settings).await?;
            let target = needed_target(&self.wishes, &self.manifest, &asked);
            let mods = self.manifest.mods.clone();
            let mut planner = Planner::new(self.pack, mods, target, asked, settings)?;
            planner.needs = PackNeeds::read(self.pack).await?;
            match planner.follow_all(settings).await {
                Ok(()) => {
                    let mut plan = planner.finish();
                    plan.files.reverse();
                    plan.failed.clone_from(&self.failed);
                    return Ok(plan);
                }
                Err(held) => self.give_up(planner.files(), held)?,
            }
        }
    }

    async fn ask_all(&mut self, settings: &impl SettingsStore) -> Result<Vec<PlannedFile>> {
        let (mods, pack) = (&self.manifest.mods, self.pack);
        let lookups: Vec<_> = self
            .wishes
            .iter()
            .map(|wish| async move {
                let asked = ask(wish, mods, pack, settings).await;
                asked.map_err(|error| (wish.project.id.clone(), error))
            })
            .collect();
        let answers: Vec<_> = stream::iter(lookups)
            .buffered(LOOKUPS_AT_ONCE)
            .collect()
            .await;
        let mut asked = Vec::new();
        for answer in answers {
            match answer {
                Ok(file) => asked.push(file),
                Err((id, error)) => self.give_up_wishes(&[id], error)?,
            }
        }
        Ok(asked)
    }

    /// Gives up the updates among `files` that `held` holds back. Returns its
    /// error if they aren't all updates, or it is the only one.
    pub fn give_up(&mut self, files: &[PlannedFile], held: Held) -> Result<()> {
        let Held {
            mods: mut names,
            error,
        } = held;
        let mut ids = Vec::new();
        let mut next = 0;
        while let Some(name) = names.get(next).cloned() {
            next += 1;
            for file in files.iter().filter(|file| file.details.name == name) {
                // Only what was asked for came along for nobody.
                if file.needed_by.is_empty() {
                    ids.push(file.progress_id.clone());
                }
                for name in &file.needed_by {
                    if !names.contains(name) {
                        names.push(name.clone());
                    }
                }
            }
        }
        self.give_up_wishes(&ids, error)
    }

    fn give_up_wishes(&mut self, ids: &[String], error: Error) -> Result<()> {
        let (held, rest): (Vec<_>, _) = std::mem::take(&mut self.wishes)
            .into_iter()
            .partition(|wish| ids.contains(&wish.project.id));
        let can_give_up = match self.only_what_exists {
            true => !is_temporary(&error),
            false => !self.is_single && held.iter().all(Wish::is_update),
        };
        if !can_give_up {
            return Err(error);
        }
        self.wishes = rest;
        let reason = format!("{:#}", user_facing(error));
        for Wish { project, file } in held {
            let mut mods = self.manifest.mods.iter();
            let entry = mods.find(|entry| entry.id == project.id);
            let name = match (&file, entry) {
                (
                    FileChoice::Newest {
                        record: Some(record),
                        ..
                    },
                    _,
                ) => &record.name,
                (_, Some(entry)) => entry.display_name(),
                (_, None) => &project.id,
            };
            log::warn!("Leaving out {name}: {reason}");
            self.failed.push(FailedUpdate {
                name: name.to_string(),
                id: project.id,
                reason: reason.clone(),
            });
        }
        Ok(())
    }
}
