//! The list's cards: what a modpack is, where it is and what can be done with
//! it, after the desktop app's `LocalModpack` and `SyncedModpack`.

use std::{rc::Rc, sync::Arc};

use chrono::{DateTime, Local, Utc};
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, Styled as _, div, prelude::FluentBuilder as _,
};
use gpui_component::{Disableable as _, button::Button, h_flex, v_flex};
use quadrant_core::{
    account::quadrant_sync::{CloudLink, Modpack},
    models::{InstalledModpack, LocalModpack},
};

use super::{
    Pack,
    cloud::{CloudList, CloudPack},
    form::Editor,
    install::Installer,
    list::ModpackList,
    op::Op,
    prism::PrismMenus,
    sync_panel::SyncPanels,
};
use crate::{
    assets::MdIcon,
    i18n::{describe, t, t_with},
    ops::{InFlight, op_button, opener, start},
    pages::{
        dialog_choice,
        modpack_view::{changeable, unreadable_notice},
    },
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

/// A card's Details button was pressed.
pub enum OpenMods {
    Local(Arc<LocalModpack>),
    Cloud(Rc<InstalledModpack>, CloudLink),
}

pub struct Cards {
    cloud: Entity<CloudList>,
    editor: Entity<Editor>,
    installer: Entity<Installer>,
    pub(super) prism: Entity<PrismMenus>,
    pub(super) panels: Entity<SyncPanels>,
}

impl Cards {
    pub fn new(
        cloud: Entity<CloudList>,
        editor: Entity<Editor>,
        installer: Entity<Installer>,
        cx: &mut App,
    ) -> Self {
        Self {
            prism: cx.new(PrismMenus::new),
            panels: cx.new(|cx| SyncPanels::new(cloud.clone(), installer.clone(), cx)),
            cloud,
            editor,
            installer,
        }
    }

    /// The card of `pack`, whose buttons `place` tells from the other cards'.
    pub fn render(&self, place: usize, pack: &Pack, cx: &mut Context<ModpackList>) -> AnyElement {
        match pack {
            Modpack::Local(local) => self.local(place, local, None, cx),
            Modpack::Both(local, cloud) => self.local(place, local, Some(cloud), cx),
            Modpack::Cloud(cloud) => self.cloud_only(place, cloud, cx),
        }
    }

    fn local(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let badge = widgets::badge(
            t("badgeLocal"),
            Some(MdIcon::Computer),
            theme::palette().control,
            theme::palette().text_badge,
        );
        let mut facts = metadata_line(modpack);
        if let Some(cloud) = cloud {
            facts.push_str(" | ");
            facts.push_str(&cloud_date(cloud));
        }
        let panel = cloud.map(|cloud| {
            self.panels.update(cx, |panels, cx| {
                panels.render(cloud, Some(&modpack.name), cx)
            })
        });
        card(&modpack.name, badge, cloud.is_some(), facts)
            .children(unreadable_notice(modpack).map(|notice| div().my_2().child(notice)))
            .children(cloud.and_then(unreadable_cloud))
            .children(self.prism.read(cx).applied_line(&modpack.name))
            .child(self.local_actions(place, modpack, cx))
            .children(panel)
            .into_any_element()
    }

    fn local_actions(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let name = &modpack.name;
        let broken = !changeable(modpack);
        let apply = if modpack.is_applied {
            button("apply", place, Tone::Done, "applied", MdIcon::Check, cx)
        } else {
            let button = button("apply", place, Tone::Positive, "apply", MdIcon::Check, cx);
            op_button(button, Op::Apply(name.clone()), start, cx)
        };
        let prism = (!broken)
            .then(|| PrismMenus::menu(&self.prism, name, cx))
            .flatten();
        let share = {
            let button = button("share", place, Tone::Primary, "share", MdIcon::Share, cx);
            op_button(button.disabled(broken), Op::Share(name.clone()), start, cx)
        };
        let sync = self.cloud.read(cx).account().is_some().then(|| {
            let button = button("sync", place, Tone::Positive, "sync", MdIcon::Sync, cx);
            let op = Op::Sync {
                modpack: modpack.clone(),
                overwrite: false,
            };
            op_button(button.disabled(broken), op, start, cx)
        });
        let update = {
            let button = button("update", place, Tone::Primary, "update", MdIcon::Edit, cx);
            let (editor, modpack) = (self.editor.clone(), modpack.clone());
            opener(
                button.disabled(broken),
                |op| matches!(op, Op::Update { from, .. } if from == name),
                move |_: &mut ModpackList, window, cx| {
                    let modpack = modpack.clone();
                    editor.update(cx, |editor, cx| editor.edit(modpack, window, cx))
                },
                cx,
            )
        };
        let export = {
            let button = button(
                "export",
                place,
                Tone::Neutral,
                "export",
                MdIcon::Archive,
                cx,
            );
            let modpack = name.clone();
            opener(
                button,
                |op| matches!(op, Op::Export { name: running, .. } if running == name),
                move |_: &mut ModpackList, _, cx| export(modpack.clone(), cx),
                cx,
            )
        };
        let delete = {
            let button = button(
                "delete",
                place,
                Tone::Destructive,
                "delete",
                MdIcon::Delete,
                cx,
            );
            let title = t_with("confirmDeleteModpack", &[("name", name)]);
            op_button(
                button,
                Op::Delete(name.clone()),
                move |_: &mut ModpackList, op: Op, window, cx| {
                    let text = t("confirmDeleteModpackText");
                    op.confirm(title.clone(), text, t("delete"), window, cx)
                },
                cx,
            )
        };
        let details = {
            let modpack = modpack.clone();
            button("details", place, Tone::Neutral, "details", MdIcon::Info, cx)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenMods::Local(modpack.clone()))))
        };
        actions()
            .child(apply)
            .children(prism)
            .child(share)
            .children(sync)
            .child(update)
            .child(export)
            .child(delete)
            .child(details)
    }

    /// The card of a Quadrant Sync pack that isn't installed here.
    fn cloud_only(
        &self,
        place: usize,
        pack: &CloudPack,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let badge = widgets::badge(
            t("badgeCloud"),
            Some(MdIcon::Cloud),
            theme::palette().cloud_badge_fill,
            theme::palette().cloud_badge_text,
        );
        let mut facts = vec![
            pack.record.minecraft_version.clone(),
            pack.record.mod_loader.to_string(),
        ];
        if let Ok(modpack) = &pack.manifest {
            facts.push(mod_count(modpack.mods.len()));
        }
        facts.push(cloud_date(pack));
        // Nothing can be done with a pack whose mods can't be read.
        let actions = pack
            .manifest
            .as_ref()
            .ok()
            .map(|modpack| self.cloud_actions(place, pack, modpack, cx));
        let panel = self
            .panels
            .update(cx, |panels, cx| panels.render(pack, None, cx));
        card(&pack.record.name, badge, true, facts.join(" | "))
            .children(unreadable_cloud(pack))
            .children(actions)
            .child(panel)
            .into_any_element()
    }

    fn cloud_actions(
        &self,
        place: usize,
        pack: &CloudPack,
        modpack: &Rc<InstalledModpack>,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let link = pack.record.link();
        let download = Installer::button(
            &self.installer,
            ("cloud-download", place),
            t("download"),
            modpack.clone(),
            &modpack.name,
            Some(link.clone()),
            cx,
        )
        .debug_selector(|| "cloud-download".into());
        let share = {
            let button = button(
                "cloud-share",
                place,
                Tone::Primary,
                "share",
                MdIcon::Share,
                cx,
            );
            // The op holds every mod, so it is only made by the press.
            let shared = modpack.clone();
            opener(
                button,
                |op| matches!(op, Op::ShareRaw(running) if running.name == modpack.name),
                move |_: &mut ModpackList, _, cx| {
                    InFlight::start(Op::ShareRaw(Box::new((*shared).clone())), cx);
                },
                cx,
            )
        };
        let details = {
            let modpack = modpack.clone();
            button(
                "cloud-details",
                place,
                Tone::Neutral,
                "details",
                MdIcon::Info,
                cx,
            )
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(OpenMods::Cloud(modpack.clone(), link.clone()))
            }))
        };
        actions().child(download).child(share).child(details)
    }
}

/// A card with its heading and the facts under it.
fn card(name: &str, badge: impl IntoElement, synced: bool, facts: String) -> Div {
    let heading = div()
        .min_w_0()
        .text_2xl()
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(name.to_string());
    v_flex()
        .mx_5()
        .p_4()
        .rounded(theme::radius_card())
        .bg(theme::palette().page)
        .child(
            h_flex()
                .flex_wrap()
                .gap_3()
                .items_center()
                .child(heading)
                .child(badge)
                .when(synced, |this| {
                    this.child(widgets::synced_badge(t("badgeSynced")))
                }),
        )
        .child(div().text_color(theme::palette().text_muted).child(facts))
}

/// The row of a card's buttons.
fn actions() -> Div {
    h_flex().my_2().flex_wrap().gap_4()
}

fn button(
    what: &'static str,
    place: usize,
    tone: Tone,
    label: &'static str,
    icon: MdIcon,
    cx: &App,
) -> Button {
    widgets::pill_button((what, place), tone, t(label), Some(icon), cx)
        .debug_selector(|| format!("{what}-{place}"))
}

/// Why a cloud pack can't be installed or shared, when its mod list can't be
/// read.
fn unreadable_cloud(pack: &CloudPack) -> Option<impl IntoElement + use<>> {
    let error: SharedString = pack.manifest.as_ref().err()?.clone();
    Some(
        div()
            .my_2()
            .debug_selector(|| "cloud-unreadable".into())
            .child(widgets::warning_box(error)),
    )
}

/// "1.21.1 | Fabric | 3 Mod(s)", plus the local sync date once there is one.
fn metadata_line(modpack: &LocalModpack) -> String {
    let mut line = format!(
        "{} | {} | {}",
        modpack.version,
        modpack.mod_loader,
        mod_count(modpack.mods.len())
    );
    if let Some(at) = modpack.synced_at() {
        line.push_str(" | ");
        line.push_str(&t_with("localSyncDate", &[("date", &sync_date(at))]));
    }
    line
}

fn mod_count(mods: usize) -> String {
    t_with("modCount", &[("amount", &mods.to_string())]).to_string()
}

fn cloud_date(pack: &CloudPack) -> String {
    let date = sync_date(pack.record.synced_at());
    t_with("cloudSyncDate", &[("date", &date)]).to_string()
}

/// "Saturday, 09/19/26, 14:11", on this computer's clock.
fn sync_date(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%A, %D, %H:%M").to_string()
}

/// Asks where to save the export of the modpack `name`, then exports there.
fn export(name: String, cx: &mut App) {
    let folder = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder, Some(&format!("{name}.quadrantExport.zip")));
    cx.spawn(async move |cx| match dialog_choice(chosen.await) {
        Ok(Some(to)) => {
            cx.update(|cx| InFlight::start(Op::Export { name, to }, cx));
        }
        Ok(None) => {}
        Err(error) => cx.update(|cx| {
            snackbar::show(cx, SnackbarKind::Error, describe(error));
        }),
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use quadrant_core::models::{InstalledMod, ModLoader, ModSource};

    #[test]
    fn metadata_line_counts_mods_and_hides_unsynced_dates() {
        let mut pack = LocalModpack {
            name: "Alpha Pack".into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::Fabric,
            mods: vec![InstalledMod::minimal(
                "id".into(),
                ModSource::Modrinth,
                "https://cdn.modrinth.com/x.jar".into(),
            )],
            unknown_mods: false,
            is_applied: false,
            last_synced: 0,
            modpack_id: None,
            manifest_error: None,
        };
        assert_eq!(metadata_line(&pack), "1.21.1 | Fabric | 1 Mod(s)");
        pack.last_synced = 1_700_000_000_000;
        assert!(metadata_line(&pack).contains("| Local version: "));
    }
}
