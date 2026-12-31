//! Repairing the mods of a modpack whose game crashed (feature `launcher`).

use quadrant_core::{
    Result,
    install::{FileChoice, plan::InstallPlan},
    launcher::repair::{self, Lack, Remedy, Repair},
    modpacks::items::PackItem,
    settings,
};

use crate::QuadrantHost;

/// How a repair went.
pub enum Repaired {
    Installed {
        plan: Box<InstallPlan>,
        version: String,
        /// The ids of the file that came and of the one it took the place of.
        /// Both were tried now.
        tried: Vec<String>,
    },
    TurnedOn(Vec<PackItem>),
    /// There was nothing left to do.
    Already,
    /// Nothing helps, and nothing was changed.
    Lacks(Lack),
}

impl QuadrantHost {
    /// Does `repair` in the pack, without the files with the ids in `tried`.
    /// [`repair::find`] says where it takes mods from.
    pub async fn repair_mod(
        &self,
        modpack: &str,
        repair: &Repair,
        tried: &[String],
    ) -> Result<Repaired> {
        self.require_stopped(modpack)?;
        let pack = self.pack_dir(modpack)?;
        let prereleases = self.setting(&settings::MOD_PRERELEASES)?;
        Ok(
            match repair::find(repair, tried, &pack, prereleases).await? {
                Remedy::Install {
                    wish,
                    version,
                    replaces,
                } => {
                    let mut tried = Vec::from_iter(replaces);
                    if let FileChoice::Exact(id) = &wish.file {
                        tried.push(id.clone());
                    }
                    let plan = self.install_with_needed(modpack, &[wish]).await?;
                    Repaired::Installed {
                        plan: Box::new(plan),
                        version,
                        tried,
                    }
                }
                Remedy::TurnOn(items) => {
                    self.switch_mods(modpack, items.clone(), true).await?;
                    Repaired::TurnedOn(items)
                }
                Remedy::Nothing => Repaired::Already,
                Remedy::None(lack) => Repaired::Lacks(lack),
            },
        )
    }
}
