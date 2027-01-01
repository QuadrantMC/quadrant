//! What only screenshot mode asks of the dialog.

use std::sync::Arc;

use gpui::{App, Context, Window};
use quadrant_core::{models::LocalModpack, providers::ReleaseType};

use super::{
    MoveForm,
    found::{Group, Line},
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
        };
        let release = ReleaseType::Release;
        let link = t("moveLink");
        let mut lines = vec![
            line(Group::NotYet, "Xaero's Minimap", "", release),
            line(Group::NotYet, "Dynamic Lights", "", release),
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
        if let Loadable::Ready(found) = &self.found {
            found.update(cx, |found, cx| {
                found.preview(lines);
                cx.notify();
            });
        }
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
