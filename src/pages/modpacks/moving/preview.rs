//! What only screenshot mode asks of the dialog.

use std::sync::Arc;

use gpui::{App, Context, Window};
use quadrant_core::{
    install::plan::{Clash, Unavailable},
    models::LocalModpack,
    modpacks::{items::PackItem, needs::RelatedMod},
    providers::ReleaseType,
};

use super::{
    MoveForm,
    found::{Found, Group, Line},
};
use crate::{i18n::t, loadable::Loadable, pages::modpacks::form};

impl MoveForm {
    /// Shows something in every group in place of what was found.
    pub fn preview_lines(&mut self, cx: &mut Context<Self>) {
        let line = |group, name: &str, says: &str, release_type| Line {
            group,
            name: name.to_string(),
            icon_url: String::new(),
            says: says.to_string().into(),
            release_type,
            is_off: name == "Dynamic Lights",
            is_absent: name == "Litematica",
        };
        let release = ReleaseType::Release;
        let link = t("moveLink");
        let mut lines = vec![
            line(Group::NotYet, "Xaero's Minimap", "", release),
            line(Group::NotYet, "Dynamic Lights", "", release),
            line(Group::NotYet, "Litematica", "", release),
            line(Group::Unknown, "Home-made", &link, release),
            line(
                Group::Prerelease,
                "Distant Horizons: a level of detail mod with a long name",
                "2.3.0-b-1.21.4",
                ReleaseType::Beta,
            ),
            line(
                Group::Elsewhere,
                "Just Enough Items",
                "CurseForge · 20.1.0",
                release,
            ),
            line(Group::Needed, "Cloth Config", "Sodium Extra", release),
        ];
        for at in 1..90 {
            lines.push(line(Group::Ready, &format!("Mod {at}"), "1.4.2", release));
        }
        if let Loadable::Ready(found) = &mut self.found {
            found.preview(lines);
        }
        cx.notify();
    }

    /// Says all that files can say about each other.
    pub fn preview_notes(&mut self, cx: &mut Context<Self>) {
        let Some(plan) = self.plan() else { return };
        let mut plan = (**plan).clone();
        let related = |name: &str, because_of: &str| RelatedMod {
            item: PackItem::File(name.to_string()),
            name: name.to_string(),
            because_of: vec![because_of.to_string()],
        };
        let missing = |name: &str, reason: &str| Unavailable {
            name: name.to_string(),
            url: String::new(),
            needed_by: vec!["Xaero's Minimap".to_string()],
            reason: reason.to_string(),
        };
        plan.needed_off = vec![related("Cloth Config", "Sodium Extra")];
        plan.missing = vec![
            missing("Architectury", "noVersion"),
            missing("Terralith", "unsupportedDownload"),
        ];
        plan.clashes = vec![Clash {
            name: "Iris".to_string(),
            with: "OptiFabric".to_string(),
        }];
        plan.unchecked = vec!["Just Enough Items".to_string()];
        plan.beyond = 12;
        plan.not_there_yet = 2;
        self.found = Loadable::Ready(Found::new(Arc::new(plan)));
        cx.notify();
    }

    /// Shows the copy as half made, without making one.
    pub fn preview_making(&mut self, cx: &mut Context<Self>) {
        if self.start(cx).is_some() {
            self.progress = Some(42);
        }
    }
}

/// The edit dialog with a version in it that `pack` isn't for.
pub fn edit_other(pack: &LocalModpack, window: &mut Window, cx: &mut App) {
    let pack = LocalModpack {
        version: String::new(),
        ..pack.clone()
    };
    form::edit(Arc::new(pack), window, cx);
}
