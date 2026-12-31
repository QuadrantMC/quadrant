//! What is done to the data packs of a world.

use std::path::PathBuf;

use gpui::{App, SharedString};
use quadrant_core::{
    install::ProjectRef, loose::LooseFile, models::ModSource, recently_deleted::DeletedItem,
    rules::Rules,
};
use quadrant_host::QuadrantHost;

use crate::{
    i18n::t_with,
    instances,
    ops::{self, InFlight},
    pages::recently_deleted,
    snackbar::{self, SnackbarKind},
};

/// Something about the `world` of the instance `of`.
#[derive(Clone, Debug, PartialEq)]
pub struct Op {
    pub of: String,
    pub world: String,
    pub act: Act,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    Switch {
        file: String,
        on: bool,
    },
    /// Copies one in from this computer.
    Add(PathBuf),
    /// Downloads the newest one of a project.
    Install {
        project: ProjectRef,
        called: String,
    },
    Update(Box<LooseFile>),
    SetRules {
        project: (ModSource, String),
        rules: Rules,
    },
    Delete {
        file: String,
        called: String,
    },
}

impl Act {
    /// The file this does something to.
    pub fn file(&self) -> Option<&str> {
        match self {
            Self::Switch { file, .. } | Self::Delete { file, .. } => Some(file),
            Self::Update(file) => Some(&file.file_name),
            Self::Add(_) | Self::Install { .. } | Self::SetRules { .. } => None,
        }
    }
}

/// Whether something is done to a world of the instance `id`.
pub fn is_any(id: &str, cx: &App) -> bool {
    InFlight::<Op>::is_any(cx, |op| op.of == id)
}

impl ops::Op for Op {
    type Done = Vec<DeletedItem>;

    /// The host allows one thing at a time per instance.
    fn waits_for(&self, running: &Self) -> bool {
        self.of == running.of
    }

    fn blocked(&self, cx: &App) -> bool {
        InFlight::<instances::Op>::is_any(cx, |op| op.instance() == Some(&self.of))
            || super::super::op::is_any(&self.of, cx)
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Vec<DeletedItem>> {
        let (launcher, id, world) = (host.launcher(), self.of.as_str(), self.world.as_str());
        match self.act {
            Act::Switch { file, on } => {
                let files = vec![file];
                launcher.switch_data_packs(id, world, files, on).await?;
            }
            Act::Add(file) => drop(launcher.add_data_pack(id, world, file).await?),
            Act::Install { project, .. } => {
                let install = launcher.install_data_pack(id, world, &project, None);
                install.await?;
            }
            Act::Update(file) => drop(launcher.update_data_pack(id, world, &file).await?),
            Act::SetRules {
                project: (source, project),
                rules,
            } => launcher.set_data_pack_rules(id, world, (&source, &project), rules)?,
            Act::Delete { file, .. } => {
                let deleted = launcher.delete_data_packs(id, world, vec![file]);
                return deleted.await?.whole();
            }
        }
        Ok(Vec::new())
    }

    fn ended(&self, result: &Result<Vec<DeletedItem>, SharedString>, cx: &mut App) {
        match (result, &self.act) {
            (Err(error), _) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
            (Ok(_), Act::Install { called, .. }) => {
                let text = t_with("dataPackAdded", &[("name", called)]);
                snackbar::show(cx, SnackbarKind::Success, text);
            }
            (Ok(deleted), Act::Delete { called, .. }) => {
                let text = t_with("dataPackDeleted", &[("name", called)]);
                recently_deleted::offer_undo(text, deleted.clone(), cx);
            }
            // The list shows these.
            _ => {}
        }
    }
}
