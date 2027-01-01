//! What is done to a search, and with what it found.

use gpui::{App, SharedString};
use quadrant_core::launcher::broken_mod::Answer;
use quadrant_host::{QuadrantHost, launcher::SearchInfo, pack_repairs::Repaired};

use crate::{
    game_crash::{self, ModRepair},
    i18n::{t_count, t_with},
    instances::Instances,
    local_packs::LocalPacks,
    ops,
    pages::is_installing,
    snackbar::{self, SnackbarKind},
};

/// All about the search among the mods of the instance `id`. A `place` is one
/// among its suspects.
#[derive(Clone, Debug)]
pub enum Op {
    /// Begins it, with a copy of this world to play in.
    Start {
        id: String,
        world: Option<String>,
    },
    Answer {
        id: String,
        answer: Answer,
    },
    Undo(String),
    End(String),
    /// The other two end it too, unless it can be another mod. The mods are those of the modpack `pack`, or of
    /// the instance itself.
    TurnOff {
        id: String,
        place: usize,
        pack: Option<String>,
    },
    OtherVersion {
        id: String,
        place: usize,
        repair: Box<ModRepair>,
    },
}

pub enum Done {
    /// It goes on from here.
    Searching(Box<SearchInfo>),
    Ended,
    /// The mods with these names are off now. The search goes on if there is one.
    TurnedOff(Vec<String>, Option<Box<SearchInfo>>),
    Changed(Repaired, Option<Box<SearchInfo>>),
}

impl Op {
    pub fn id(&self) -> &str {
        match self {
            Self::Start { id, .. }
            | Self::Answer { id, .. }
            | Self::Undo(id)
            | Self::End(id)
            | Self::TurnOff { id, .. }
            | Self::OtherVersion { id, .. } => id,
        }
    }

    /// The modpack that it changes.
    fn pack(&self) -> Option<&str> {
        match self {
            Self::TurnOff { pack, .. } => pack.as_deref(),
            Self::OtherVersion { repair, .. } => Some(&repair.pack),
            _ => None,
        }
    }
}

impl ops::Op for Op {
    type Done = Done;

    fn waits_for(&self, running: &Self) -> bool {
        self.id() == running.id()
    }

    fn blocked(&self, cx: &App) -> bool {
        self.pack()
            .is_some_and(|pack| is_installing(pack, cx) || game_crash::is_repairing(pack, cx))
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Done> {
        let launcher = host.launcher();
        let goes_on = |id: &str| Ok::<_, anyhow::Error>(launcher.search_of(id)?.map(Box::new));
        let search = match self {
            Self::Start { id, world } => launcher.start_search(&id, world).await?,
            Self::Answer { id, answer } => launcher.answer_round(&id, answer).await?,
            Self::Undo(id) => launcher.undo_answer(&id).await?,
            Self::End(id) => {
                launcher.end_search(&id).await?;
                return Ok(Done::Ended);
            }
            Self::TurnOff { id, place, .. } => {
                let names = host.turn_off_found(&id, place).await?;
                return Ok(Done::TurnedOff(names, goes_on(&id)?));
            }
            Self::OtherVersion { id, place, .. } => {
                let repaired = host.replace_found(&id, place).await?;
                return Ok(Done::Changed(repaired, goes_on(&id)?));
            }
        };
        Ok(Done::Searching(Box::new(search)))
    }

    fn ended(&self, result: &Result<Done, SharedString>, cx: &mut App) {
        if self.pack().is_some() {
            LocalPacks::changed(cx);
        }
        let now = match result {
            Ok(Done::Searching(search)) => Some((**search).clone()),
            Ok(Done::TurnedOff(_, search)) => search.as_deref().cloned(),
            Ok(Done::Ended) => None,
            Ok(Done::Changed(..)) | Err(_) => {
                Instances::changed(cx);
                let (kind, text) = match (self, result) {
                    (Self::OtherVersion { repair, .. }, Ok(Done::Changed(done, _))) => {
                        game_crash::how_repaired(repair, done)
                    }
                    (_, Err(error)) => (SnackbarKind::Error, error.clone()),
                    _ => return,
                };
                return snackbar::show(cx, kind, text);
            }
        };
        Instances::global(cx).update(cx, |it, cx| it.searched(self.id(), now, cx));
        if let Ok(Done::TurnedOff(names, _)) = result {
            let text = match names.as_slice() {
                [name] => t_with("crashTurnedOff", &[("name", name)]),
                names => t_count("modsTurnedOff", names.len(), &[]),
            };
            snackbar::show(cx, SnackbarKind::Success, text);
        }
    }
}
