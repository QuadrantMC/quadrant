//! Changing the mods of a modpack to see whether the crash goes with that:
//! repairing them, turning them off and on again, and deleting them.

use gpui::{App, SharedString};
use quadrant_core::{
    launcher::repair::Repair,
    modpacks::{items::PackItem, needs::RelatedMod},
};
use quadrant_host::{QuadrantHost, pack_repairs::Repaired};

use super::{
    Crashes,
    fix::{Fix, ModRepair},
    offers::Outcome,
    words::{self, NAMED},
};
use crate::{
    i18n::{t, t_count, t_with},
    installs,
    local_packs::LocalPacks,
    ops,
    pages::is_installing,
    snackbar::{self, SnackbarKind},
};

/// A jar in the mods folder of a modpack.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Jar {
    pub pack: String,
    pub file: String,
}

/// How a mod is kept out of the game.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Way {
    Off,
    Deleted,
}

/// All of one modpack. A `name` is that of the mod in the jar.
#[derive(Clone, Debug)]
pub enum Op {
    Repair {
        repairs: Vec<ModRepair>,
        /// The files that didn't help.
        tried: Vec<String>,
    },
    BeWithout {
        way: Way,
        jar: Jar,
        name: String,
        /// The mods that need it, once the user knows of them. They are turned
        /// off.
        with: Option<Vec<PackItem>>,
    },
    TurnOn {
        jar: Jar,
        name: String,
        items: Vec<PackItem>,
    },
}

pub enum Done {
    /// How each of several went, or the only one, which didn't fail.
    Repaired(Vec<anyhow::Result<Repaired>>),
    /// What was turned off or on.
    Switched(Vec<PackItem>),
    /// Nothing yet: these mods don't work without it, or it would be for good.
    ToAsk(Vec<RelatedMod>),
}

impl Op {
    pub fn pack(&self) -> &str {
        match self {
            Self::Repair { repairs, .. } => repairs.first().map_or("", |repair| &repair.pack),
            Self::BeWithout { jar, .. } | Self::TurnOn { jar, .. } => &jar.pack,
        }
    }

    /// Whether the button of `fix` started it.
    pub fn is_of(&self, fix: &Fix) -> bool {
        match (self, fix) {
            (Self::Repair { repairs, .. }, Fix::Repair(repair)) => {
                repairs.as_slice() == std::slice::from_ref(repair)
            }
            (Self::Repair { repairs, .. }, Fix::RepairAll(all)) => repairs == all,
            (Self::BeWithout { way, jar, .. }, Fix::TurnOff { jar: of, .. }) => {
                *way == Way::Off && jar == of
            }
            (Self::BeWithout { way, jar, .. }, Fix::Delete { jar: of, .. }) => {
                *way == Way::Deleted && jar == of
            }
            (Self::TurnOn { jar, .. }, Fix::TurnOff { jar: of, .. }) => jar == of,
            _ => false,
        }
    }
}

impl ops::Op for Op {
    type Done = Done;

    fn waits_for(&self, running: &Self) -> bool {
        self.pack() == running.pack()
    }

    fn blocked(&self, cx: &App) -> bool {
        is_installing(self.pack(), cx)
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Done> {
        match self {
            Self::Repair { repairs, tried } => {
                let Some(ModRepair { pack, game, .. }) = repairs.first() else {
                    return Ok(Done::Repaired(Vec::new()));
                };
                let all: Vec<_> = repairs.iter().map(|it| it.repair.clone()).collect();
                let mut done = host.repair_mods(pack, &all, game, &tried).await;
                if let [_] = repairs.as_slice()
                    && let Some(only) = done.pop()
                {
                    return Ok(Done::Repaired(vec![Ok(only?)]));
                }
                for (repair, done) in all.iter().zip(&done) {
                    if let Err(error) = done {
                        log::warn!("Couldn't do {repair:?} in {pack}: {error:#}");
                    }
                }
                Ok(Done::Repaired(done))
            }
            Self::BeWithout { way, jar, with, .. } => {
                let entry = host.mod_in_file(&jar.pack, &jar.file)?;
                let item = entry.map_or(PackItem::File(jar.file), |entry| PackItem::of(&entry));
                let Some(mut items) = with else {
                    let items = vec![item];
                    let needing = host.mod_needs(&jar.pack).await?.needing(&items);
                    if way == Way::Deleted || !needing.is_empty() {
                        return Ok(Done::ToAsk(needing));
                    }
                    host.switch_mods(&jar.pack, items.clone(), false).await?;
                    return Ok(Done::Switched(items));
                };
                match way {
                    Way::Off => items.insert(0, item),
                    Way::Deleted => {
                        // It goes last, so that nothing is left without it.
                        host.switch_mods(&jar.pack, items.clone(), false).await?;
                        host.delete_mods(&jar.pack, vec![item]).await?;
                        return Ok(Done::Switched(items));
                    }
                }
                host.switch_mods(&jar.pack, items.clone(), false).await?;
                Ok(Done::Switched(items))
            }
            Self::TurnOn { jar, items, .. } => {
                host.switch_mods(&jar.pack, items.clone(), true).await?;
                Ok(Done::Switched(items))
            }
        }
    }

    fn ended(&self, result: &Result<Done, SharedString>, cx: &mut App) {
        let done = match result {
            Ok(Done::ToAsk(_)) => return,
            Ok(done) => done,
            Err(error) => {
                // Part of it may have been done.
                LocalPacks::changed(cx);
                return snackbar::show(cx, SnackbarKind::Error, error.clone());
            }
        };
        LocalPacks::changed(cx);
        Crashes::global(cx).update(cx, |crashes, cx| {
            self.note(done, crashes);
            cx.notify();
        });
        let (kind, text) = match (self, done) {
            (Self::Repair { repairs, .. }, Done::Repaired(done)) => told(repairs, done),
            (Self::BeWithout { way, name, .. }, _) => match way {
                Way::Off => {
                    let text = t_with("crashTurnedOff", &[("name", name)]);
                    (SnackbarKind::Success, text)
                }
                Way::Deleted => (SnackbarKind::Success, t("modDeleted")),
            },
            (Self::TurnOn { name, .. }, _) => {
                let text = t_with("crashTurnedOn", &[("name", name)]);
                (SnackbarKind::Success, text)
            }
            (Self::Repair { .. }, _) => return,
        };
        snackbar::show(cx, kind, text);
    }
}

impl Op {
    /// Has `crashes` know what was done.
    fn note(&self, done: &Done, crashes: &mut Crashes) {
        let progress = &mut crashes.progress;
        match (self, done) {
            (Self::Repair { repairs, .. }, Done::Repaired(done)) => {
                for (repair, done) in repairs.iter().zip(done) {
                    let outcome = match done {
                        Ok(Repaired::Lacks(lack)) => Outcome::Lacks(*lack),
                        Ok(_) => Outcome::Done,
                        // It can be tried again.
                        Err(_) => continue,
                    };
                    progress.repairs.insert(repair.key(), outcome);
                    if let Ok(Repaired::Installed { replaced, .. }) = done {
                        let known = crashes.tried.entry(repair.pack.clone()).or_default();
                        known.extend(replaced.clone());
                    }
                }
            }
            (Self::BeWithout { way, jar, .. }, Done::Switched(items)) => match way {
                Way::Off => {
                    progress.turned_off.insert(jar.clone(), items.clone());
                }
                Way::Deleted => {
                    progress.turned_off.remove(jar);
                    progress.deleted.insert(jar.clone());
                }
            },
            (Self::TurnOn { jar, .. }, _) => {
                progress.turned_off.remove(jar);
            }
            _ => {}
        }
    }
}

/// How to say how `repairs` went.
fn told(repairs: &[ModRepair], done: &[anyhow::Result<Repaired>]) -> (SnackbarKind, SharedString) {
    if let ([repair], [Ok(done)]) = (repairs, done) {
        return told_one(repair, done);
    }
    let is_done = |done: &anyhow::Result<Repaired>| matches!(done, Ok(it) if !matches!(it, Repaired::Lacks(_)));
    let count = done.iter().filter(|done| is_done(done)).count();
    let failed = repairs.iter().zip(done).filter(|(_, done)| !is_done(done));
    let failed: Vec<_> = failed.map(|(repair, _)| repair.name.as_str()).collect();
    let plans = done.iter().filter_map(|done| match done {
        Ok(Repaired::Installed { plan, .. }) => Some(&**plan),
        _ => None,
    });
    let (kind, repaired) = installs::all_installed(plans, t_count("crashRepaired", count, &[]));
    if failed.is_empty() {
        return (kind, repaired);
    }
    let mut names = failed
        .iter()
        .take(NAMED)
        .copied()
        .collect::<Vec<_>>()
        .join(", ");
    if failed.len() > NAMED {
        names.push('…');
    }
    let failed = t_with("crashNotRepaired", &[("names", &names)]);
    let text = match count {
        0 => failed,
        _ => format!("{}. {failed}", repaired.trim_end_matches('.')).into(),
    };
    (SnackbarKind::Warning, text)
}

/// How to say what came of `repair`.
pub fn told_one(repair: &ModRepair, done: &Repaired) -> (SnackbarKind, SharedString) {
    let name = repair.name.as_str();
    match done {
        Repaired::Installed { plan, version, .. } => {
            let text = match repair.repair {
                Repair::Install { .. } => t_with("crashInstalled", &[("name", name)]),
                Repair::Change { .. } => {
                    t_with("crashChanged", &[("name", name), ("version", version)])
                }
            };
            installs::installed(plan, text)
        }
        Repaired::TurnedOn(_) => {
            let text = t_with("crashTurnedOn", &[("name", name)]);
            (SnackbarKind::Success, text)
        }
        Repaired::Already => (SnackbarKind::Success, t_count("crashRepaired", 1, &[])),
        Repaired::Lacks(lack) => (SnackbarKind::Warning, words::lack(repair, *lack)),
    }
}
