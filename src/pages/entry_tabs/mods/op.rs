//! What is changed about several mods of a modpack at once.

use gpui::{App, SharedString};
use quadrant_core::{
    install::plan::{InstallPlan, Wish},
    modpacks::items::{PackItem, RulesChange},
};
use quadrant_host::QuadrantHost;

use crate::{
    i18n::{t, t_count},
    installs::{self, ModOp},
    local_packs::LocalPacks,
    ops::{InFlight, Op},
    pages::is_installing,
    snackbar::{self, SnackbarKind},
};

use super::text;

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Switch(bool),
    Delete,
    Rules(RulesChange),
    /// Installs the update of each.
    Update(Vec<Wish>),
}

/// A change to these mods of a modpack.
#[derive(Clone, Debug, PartialEq)]
pub struct PackOp {
    pub modpack: String,
    pub items: Vec<PackItem>,
    pub change: Change,
}

impl PackOp {
    pub fn changes(&self, modpack: &str, item: &PackItem) -> bool {
        self.modpack == modpack && self.items.contains(item)
    }
}

impl Op for PackOp {
    /// What an update brought along.
    type Done = Option<InstallPlan>;

    fn waits_for(&self, running: &Self) -> bool {
        self.modpack == running.modpack
            && self.items.iter().any(|item| running.items.contains(item))
    }

    fn blocked(&self, cx: &App) -> bool {
        let is_one = |id: &str| {
            let mut items = self.items.iter();
            items.any(|item| matches!(item, PackItem::Mod { id: other, .. } if other == id))
        };
        is_installing(&self.modpack, cx)
            || InFlight::<ModOp>::is_any(cx, |op| {
                op.modpack() == Some(&self.modpack) && is_one(op.id())
            })
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Option<InstallPlan>> {
        let Self {
            modpack,
            items,
            change,
        } = self;
        match change {
            Change::Switch(on) => {
                host.switch_mods(&modpack, items, on).await?;
            }
            Change::Delete => host.delete_mods(&modpack, items).await?,
            Change::Rules(rules) => host.set_mod_rules(&modpack, &items, rules)?,
            Change::Update(wishes) => {
                return host.install_with_needed(&modpack, &wishes).await.map(Some);
            }
        }
        Ok(None)
    }

    fn ended(&self, result: &Result<Option<InstallPlan>, SharedString>, cx: &mut App) {
        LocalPacks::changed(cx);
        let count = self.items.len();
        let said = match (result, &self.change) {
            (Err(error), _) => Some((SnackbarKind::Error, error.clone())),
            (Ok(Some(plan)), _) => Some(updated(plan)),
            // The row shows it.
            (Ok(None), Change::Switch(_)) if count == 1 => None,
            (Ok(None), Change::Switch(true)) => {
                Some((SnackbarKind::Success, t_count("modsTurnedOn", count, &[])))
            }
            (Ok(None), Change::Switch(false)) => {
                Some((SnackbarKind::Success, t_count("modsTurnedOff", count, &[])))
            }
            (Ok(None), Change::Delete) => Some((
                SnackbarKind::Success,
                match count {
                    1 => t("modDeleted"),
                    _ => t_count("modsDeleted", count, &[]),
                },
            )),
            (Ok(None), Change::Rules(_) | Change::Update(_)) => None,
        };
        if let Some((kind, text)) = said {
            snackbar::show(cx, kind, text);
        }
    }
}

/// How the updates of `plan` went.
fn updated(plan: &InstallPlan) -> (SnackbarKind, SharedString) {
    let failed = (!plan.failed.is_empty()).then(|| {
        let names = text::names(plan.failed.iter().map(|it| it.name.as_str()));
        let reason = text::reason(&plan.failed[0].reason);
        let values = [("names", names.as_str()), ("error", &reason)];
        t_count("modsNotUpdated", plan.failed.len(), &values)
    });
    if plan.files.is_empty() {
        return (
            SnackbarKind::Error,
            failed.unwrap_or_else(|| t("noVersion")),
        );
    }
    let count = plan.files.len() - plan.came_along().count();
    let (kind, done) = installs::installed(plan, t_count("modsUpdated", count, &[]));
    match failed {
        Some(failed) => {
            let done = format!("{}. {failed}", done.trim_end_matches('.'));
            (SnackbarKind::Warning, done.into())
        }
        None => (kind, done),
    }
}
