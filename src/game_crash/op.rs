//! Turning mods off to see whether the crash goes with them, and on again.

use gpui::{App, SharedString};
use quadrant_core::modpacks::{items::PackItem, needs::RelatedMod};
use quadrant_host::QuadrantHost;

use super::Crashes;
use crate::{
    i18n::t_with,
    local_packs::LocalPacks,
    ops,
    snackbar::{self, SnackbarKind},
};

/// A jar in the mods folder of a modpack.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct Jar {
    pub pack: String,
    pub file: String,
}

/// Both have the name of the mod in the jar.
#[derive(Clone, Debug)]
pub enum Op {
    TurnOff {
        jar: Jar,
        name: String,
        /// The mods that need it, once the user knows of them.
        with: Option<Vec<PackItem>>,
    },
    TurnOn {
        jar: Jar,
        name: String,
        items: Vec<PackItem>,
    },
}

#[derive(Debug)]
pub enum Done {
    Switched(Vec<PackItem>),
    /// Nothing yet, since these mods don't work without it.
    NeededBy(Vec<RelatedMod>),
}

impl Op {
    pub fn jar(&self) -> &Jar {
        match self {
            Self::TurnOff { jar, .. } | Self::TurnOn { jar, .. } => jar,
        }
    }
}

impl ops::Op for Op {
    type Done = Done;

    fn waits_for(&self, running: &Self) -> bool {
        self.jar().pack == running.jar().pack
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Done> {
        match self {
            Self::TurnOff { jar, with, .. } => {
                let entry = host.mod_in_file(&jar.pack, &jar.file)?;
                let item = entry.map_or(PackItem::File(jar.file), |entry| PackItem::of(&entry));
                let mut items = vec![item];
                match with {
                    Some(with) => items.extend(with),
                    None => {
                        let needing = host.mod_needs(&jar.pack).await?.needing(&items);
                        if !needing.is_empty() {
                            return Ok(Done::NeededBy(needing));
                        }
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
        let items = match result {
            Err(error) => return snackbar::show(cx, SnackbarKind::Error, error.clone()),
            Ok(Done::NeededBy(_)) => return,
            Ok(Done::Switched(items)) => items.clone(),
        };
        LocalPacks::changed(cx);
        let (key, name) = match self {
            Self::TurnOff { name, .. } => ("crashTurnedOff", name),
            Self::TurnOn { name, .. } => ("crashTurnedOn", name),
        };
        Crashes::global(cx).update(cx, |crashes, cx| {
            match self {
                Self::TurnOff { jar, .. } => crashes.turned_off.insert(jar.clone(), items),
                Self::TurnOn { jar, .. } => crashes.turned_off.remove(jar),
            };
            cx.notify();
        });
        snackbar::show(cx, SnackbarKind::Success, t_with(key, &[("name", name)]));
    }
}
