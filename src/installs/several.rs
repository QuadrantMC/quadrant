//! Adding several mods, resource packs and shaders to a modpack at once.

use std::sync::Arc;

use gpui::{App, SharedString};
use quadrant_core::{
    install::plan::{InstallPlan, Wish},
    providers::Project,
};
use quadrant_host::QuadrantHost;

use super::{installed, offer_undo};
use crate::{
    i18n::t_count,
    local_packs::LocalPacks,
    ops::Op,
    pages::is_installing,
    snackbar::{self, SnackbarKind},
};

/// What was ticked when they were sent.
#[derive(Clone)]
pub struct Chosen {
    /// Which time of choosing it was, for the page to tell it from a later one.
    pub round: usize,
    pub projects: Vec<Arc<Project>>,
}

/// Adds `wishes`, which the modpack can have and doesn't.
#[derive(Clone)]
pub struct AddSeveral {
    pub modpack: String,
    pub wishes: Vec<Wish>,
    pub chosen: Chosen,
}

impl Op for AddSeveral {
    type Done = InstallPlan;

    fn waits_for(&self, running: &Self) -> bool {
        self.modpack == running.modpack
    }

    fn blocked(&self, cx: &App) -> bool {
        is_installing(&self.modpack, cx)
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<InstallPlan> {
        host.install_with_needed(&self.modpack, &self.wishes).await
    }

    fn ended(&self, result: &Result<InstallPlan, SharedString>, cx: &mut App) {
        LocalPacks::changed(cx);
        match result {
            Ok(plan) => {
                let to = [("modpack", self.modpack.as_str())];
                let done = t_count("severalAdded", self.wishes.len(), &to);
                offer_undo(&self.modpack, plan, installed(plan, done), "seeModpack", cx);
            }
            Err(error) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
        }
    }
}
