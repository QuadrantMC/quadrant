//! What the list shows of each modpack: the applied one in a large card, any
//! other in a short row. Pressing a row opens its Details, and what is rarely
//! done with a pack is in its ⋯ menu.

use std::{rc::Rc, sync::Arc};

use gpui::{
    Anchor, AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Stateful,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, button::Button, h_flex, menu::DropdownMenu as _, v_flex};
use quadrant_core::{
    account::quadrant_sync::Modpack,
    models::{CloudLink, InstalledModpack, LocalModpack, ModLoader},
};

use super::{
    Pack,
    cloud::{CloudList, CloudPack},
    form,
    install::Installer,
    list::ModpackList,
    menu,
    op::Op,
    prism::PrismMenus,
    sync_panel::{self, unreadable_cloud},
};
use crate::{
    assets::MdIcon,
    i18n::{describe, t, t_count, t_with},
    ops::{InFlight, op_button, start},
    pages::{
        dialog_choice,
        pack_ui::{changeable, unreadable_notice},
    },
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};

/// A pack's Details were asked for.
pub enum OpenMods {
    Local(Arc<LocalModpack>),
    Cloud(Rc<InstalledModpack>, CloudLink),
}

pub struct Cards {
    cloud: Entity<CloudList>,
    installer: Entity<Installer>,
    pub(super) prism: Entity<PrismMenus>,
}

impl Cards {
    pub fn new(cloud: Entity<CloudList>, installer: Entity<Installer>, cx: &mut App) -> Self {
        Self {
            prism: cx.new(PrismMenus::new),
            cloud,
            installer,
        }
    }

    /// The row of `pack`, whose parts `place` tells from the other rows'.
    pub fn row(&self, place: usize, pack: &Pack, cx: &mut Context<ModpackList>) -> AnyElement {
        match pack {
            Modpack::Local(local) => self.local(place, local, None, cx),
            Modpack::Both(local, cloud) => self.local(place, local, Some(cloud), cx),
            Modpack::Cloud(cloud) => self.cloud_only(place, cloud, cx),
        }
    }

    /// The large card of the applied `pack`.
    pub fn applied(&self, place: usize, pack: &Pack, cx: &mut Context<ModpackList>) -> AnyElement {
        let (modpack, cloud) = match pack {
            Modpack::Local(local) => (local, None),
            Modpack::Both(local, cloud) => (local, Some(cloud)),
            Modpack::Cloud(_) => unreachable!("only a local modpack is applied"),
        };
        let done = Tone::Done.colors();
        let applied = widgets::badge(t("applied"), Some(MdIcon::Check), done.fill, done.label);
        let runs = match self.prism.read(cx).running(&modpack.name) {
            Some(instances) => t_with("runsInMinecraftAndPrism", &[("instances", &instances)]),
            None => t("runsInMinecraft"),
        };
        let mods = {
            let modpack = modpack.clone();
            widgets::pill_button("see-mods", Tone::Primary, t("seeMods"), None, cx)
                .debug_selector(|| "see-mods".into())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenMods::Local(modpack.clone()))))
        };
        let runs_in = changeable(modpack)
            .then(|| {
                let button = widgets::pill_button(
                    "change-where",
                    Tone::Neutral,
                    t("changeWhereItRuns"),
                    Some(MdIcon::ExpandMore),
                    cx,
                );
                PrismMenus::menu(&self.prism, modpack, button, Anchor::TopLeft, cx)
            })
            .flatten();
        let share = {
            let button =
                widgets::pill_button("share", Tone::Neutral, t("share"), Some(MdIcon::Share), cx)
                    .map(widgets::disabled_when(!changeable(modpack)));
            op_button(button, Op::Share(modpack.name.clone()), start, cx)
        };
        let stop = {
            let button =
                widgets::pill_button("stop-using", Tone::Neutral, t("stopUsing"), None, cx)
                    .debug_selector(|| "stop-using".into());
            op_button(button, Op::Clear, start, cx)
        };
        v_flex()
            .debug_selector(|| "applied-pack".into())
            .mx_5()
            .p_5()
            .gap_1()
            .rounded(theme::radius_card())
            .map(theme::card)
            .border_2()
            .border_color(theme::palette().positive)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_2()
                    .child(applied)
                    .children(cloud.map(|cloud| sync_badge(modpack, cloud))),
            )
            .child(
                div()
                    .text_2xl()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(modpack.name.clone()),
            )
            .child(muted(local_facts(modpack)))
            .child(muted(runs))
            .children(notices(modpack, cloud))
            .child(
                h_flex()
                    .flex_wrap()
                    .pt_3()
                    .gap_2()
                    .child(mods)
                    .children(self.newer_copy(place, modpack, cloud, cx))
                    .children(runs_in)
                    .child(share)
                    .child(stop)
                    .child(self.local_menu(place, modpack, true, cx)),
            )
            .into_any_element()
    }

    fn local(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let buttons = buttons()
            .children(self.newer_copy(place, modpack, cloud, cx))
            .child(self.apply(place, modpack, cx))
            .child(self.local_menu(place, modpack, false, cx));
        let badge = cloud.map(|cloud| sync_badge(modpack, cloud));
        let prism = self.prism.read(cx).applied_line(&modpack.name);
        let about = about(&modpack.name, badge, local_facts(modpack)).children(prism.map(muted));
        let open = modpack.clone();
        row(place, about, buttons)
            .cursor_pointer()
            .hover(|this| this.bg(theme::palette().card_hover))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenMods::Local(open.clone()))))
            .children(notices(modpack, cloud))
            .into_any_element()
    }

    /// Apply, which puts the modpack into the Minecraft folder, joined with
    /// the menu of everywhere else it can go.
    fn apply(
        &self,
        place: usize,
        modpack: &LocalModpack,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let elsewhere = changeable(modpack)
            .then(|| {
                let button = widgets::filled(("apply-to", place), Tone::Positive, cx)
                    .h_10()
                    .px_2()
                    .rounded_l(px(0.))
                    .child(Icon::new(MdIcon::ExpandMore).size_5())
                    .accessibility_label(t("chooseWhere"))
                    .tooltip(t("chooseWhere"));
                PrismMenus::menu(&self.prism, modpack, button, Anchor::TopRight, cx)
            })
            .flatten();
        let apply = widgets::pill_button(("apply", place), Tone::Positive, t("apply"), None, cx)
            .debug_selector(move || format!("apply-{place}"))
            .when(elsewhere.is_some(), |this| this.pr_3().rounded_r(px(0.)));
        h_flex()
            .gap(px(1.))
            .child(op_button(apply, Op::Apply(modpack.name.clone()), start, cx))
            .children(elsewhere)
    }

    /// The button that takes the copy in Quadrant Sync over this one, while
    /// that one is newer.
    fn newer_copy(
        &self,
        place: usize,
        modpack: &LocalModpack,
        cloud: Option<&CloudPack>,
        cx: &mut App,
    ) -> Option<Button> {
        let cloud = cloud.filter(|cloud| is_newer(cloud, modpack))?;
        let manifest = cloud.manifest.as_ref().ok()?;
        let button = Installer::button(
            &self.installer,
            ("newer-copy", place),
            t("getNewerCopy"),
            manifest.clone(),
            &modpack.name,
            Some(cloud.record.link()),
            cx,
        );
        Some(button.debug_selector(move || format!("newer-copy-{place}")))
    }

    /// The ⋯ menu of a modpack on this computer. The applied one's card has
    /// some of it as buttons.
    fn local_menu(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        applied: bool,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let name = &modpack.name;
        let busy = InFlight::<Op>::is_any(cx, |op| match op {
            Op::Update { from: running, .. } | Op::Export { name: running, .. } => running == name,
            Op::Delete(running) => running == name,
            Op::Share(running) => !applied && running == name,
            Op::Sync { modpack, .. } => modpack.name == *name,
            _ => false,
        });
        let button = menu::button(("more", place), Tone::Neutral, busy, cx)
            .debug_selector(move || format!("more-{place}"));
        let list = cx.entity();
        let modpack = modpack.clone();
        let syncs = self.cloud.read(cx).account().is_some();
        button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let broken = !changeable(&modpack);
            let start = |op: Op| {
                move |_: &mut _, cx: &mut App| {
                    InFlight::start(op.clone(), cx);
                }
            };
            menu.when(!applied, |menu| {
                let (list, modpack) = (list.clone(), modpack.clone());
                menu.item(menu::entry("menu-details", "details", MdIcon::Info, {
                    move |_, cx| {
                        let open = OpenMods::Local(modpack.clone());
                        list.update(cx, |_, cx| cx.emit(open));
                    }
                }))
            })
            .item({
                let modpack = modpack.clone();
                let edit =
                    move |window: &mut _, cx: &mut _| form::edit(modpack.clone(), window, cx);
                menu::entry("menu-edit", "editModpack", MdIcon::Edit, edit).disabled(broken)
            })
            .when(syncs, |menu| {
                let op = Op::Sync {
                    modpack: modpack.clone(),
                    overwrite: false,
                };
                let sync = menu::entry("menu-sync", "syncNow", MdIcon::Sync, start(op));
                menu.item(sync.disabled(broken))
            })
            .when(!applied, |menu| {
                let op = Op::Share(modpack.name.clone());
                let share = menu::entry("menu-share", "share", MdIcon::Share, start(op));
                menu.item(share.disabled(broken))
            })
            .item({
                let name = modpack.name.clone();
                menu::entry("menu-export", "export", MdIcon::Archive, move |_, cx| {
                    export(name.clone(), cx)
                })
            })
            .separator()
            .item({
                let name = modpack.name.clone();
                menu::danger_entry("menu-delete", "deleteFromComputer", move |window, cx| {
                    let title = t_with("confirmDeleteModpack", &[("name", &name)]);
                    let text = t("confirmDeleteModpackText");
                    Op::Delete(name.clone()).confirm(title, text, t("delete"), window, cx)
                })
            })
        })
    }

    /// The row of a Quadrant Sync pack that isn't installed here. Nothing but
    /// deleting it can be done with one whose mods can't be read.
    fn cloud_only(
        &self,
        place: usize,
        pack: &CloudPack,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let record = &pack.record;
        let badge = widgets::badge(
            t("badgeCloud"),
            Some(MdIcon::Cloud),
            theme::palette().cloud_badge_fill,
            theme::palette().cloud_badge_text,
        );
        let manifest = pack.manifest.as_ref().ok();
        let mods = manifest.map(|modpack| modpack.mods.len());
        let facts = facts(record.mod_loader, &record.minecraft_version, mods);
        let download = manifest.map(|modpack| {
            Installer::button(
                &self.installer,
                ("cloud-download", place),
                t("download"),
                modpack.clone(),
                &modpack.name,
                Some(record.link()),
                cx,
            )
            .debug_selector(|| "cloud-download".into())
        });
        let buttons = buttons()
            .children(download)
            .child(self.cloud_menu(place, pack, cx));
        let open = manifest.cloned().map(|modpack| (modpack, record.link()));
        row(place, about(&record.name, Some(badge), facts), buttons)
            .when_some(open, |this, (modpack, link)| {
                this.cursor_pointer()
                    .hover(|this| this.bg(theme::palette().card_hover))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OpenMods::Cloud(modpack.clone(), link.clone()))
                    }))
            })
            .children(unreadable_cloud(pack))
            .into_any_element()
    }

    fn cloud_menu(
        &self,
        place: usize,
        pack: &CloudPack,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let record = &pack.record;
        let busy = InFlight::<Op>::is_any(cx, |op| match op {
            Op::ShareRaw(running) => running.name == record.name,
            Op::DeleteSynced(running) => *running == record.modpack_id,
            _ => false,
        });
        let button = menu::button(("more", place), Tone::Neutral, busy, cx)
            .debug_selector(move || format!("more-{place}"));
        let list = cx.entity();
        let pack = pack.clone();
        button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let record = pack.record.clone();
            menu.when_some(pack.manifest.as_ref().ok(), |menu, modpack| {
                let (list, link) = (list.clone(), record.link());
                let (opened, shared) = (modpack.clone(), modpack.clone());
                menu.item(menu::entry("menu-details", "details", MdIcon::Info, {
                    move |_, cx| {
                        let open = OpenMods::Cloud(opened.clone(), link.clone());
                        list.update(cx, |_, cx| cx.emit(open));
                    }
                }))
                // The op holds every mod, so it is only made by the press.
                .item(menu::entry("menu-share", "share", MdIcon::Share, {
                    move |_, cx| {
                        InFlight::start(Op::ShareRaw(Box::new((*shared).clone())), cx);
                    }
                }))
                .separator()
            })
            .item(menu::danger_entry(
                "menu-delete-synced",
                "deleteFromSync",
                move |window, cx| sync_panel::ask_delete(&record, window, cx),
            ))
        })
    }
}

/// Whether the copy in Quadrant Sync was synced after `modpack` was, as the
/// host decides when it is told of a push.
fn is_newer(cloud: &CloudPack, modpack: &LocalModpack) -> bool {
    cloud.record.synced_at().timestamp() > modpack.last_synced / 1000
}

fn sync_badge(modpack: &LocalModpack, cloud: &CloudPack) -> Div {
    if !is_newer(cloud, modpack) {
        return widgets::synced_badge(t("badgeSynced"));
    }
    let p = theme::palette();
    let icon = Some(MdIcon::Cloud);
    let badge = widgets::badge(
        t("newerInSync"),
        icon,
        p.cloud_badge_fill,
        p.cloud_badge_text,
    );
    badge.debug_selector(|| "badge-newer".into())
}

/// A pack's row: what it is, then its buttons, which move below that where
/// both don't fit side by side.
fn row(place: usize, about: Div, buttons: Div) -> Stateful<Div> {
    v_flex()
        .id(("pack", place))
        .debug_selector(move || format!("pack-{place}"))
        .mx_5()
        .py_3()
        .pl_5()
        .pr_3()
        .gap_2()
        .rounded(theme::radius_card())
        .map(theme::card)
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_2()
                .child(about.flex_1().flex_basis(rems(14.)).min_w_0())
                .child(buttons),
        )
}

/// A row's buttons. A press between them isn't one on the row.
fn buttons() -> Div {
    h_flex()
        .flex_wrap()
        .gap_2()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// A row's name with its badge, over the facts.
fn about(name: &str, badge: Option<Div>, facts: String) -> Div {
    let name = div()
        .min_w_0()
        .text_lg()
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(name.to_string());
    let heading = h_flex()
        .flex_wrap()
        .gap_x_2()
        .items_center()
        .child(name)
        .children(badge);
    v_flex().child(heading).child(muted(facts))
}

fn muted(line: impl IntoElement) -> Div {
    div()
        .text_sm()
        .text_color(theme::palette().text_muted)
        .child(line)
}

/// Why `modpack` can't be changed, or its copy in Quadrant Sync can't be
/// installed.
fn notices(modpack: &LocalModpack, cloud: Option<&CloudPack>) -> Vec<AnyElement> {
    let local = unreadable_notice(modpack).map(IntoElement::into_any_element);
    let cloud = cloud.and_then(unreadable_cloud);
    let cloud = cloud.map(IntoElement::into_any_element);
    local.into_iter().chain(cloud).collect()
}

fn local_facts(modpack: &LocalModpack) -> String {
    let mods = Some(modpack.mods.len());
    facts(modpack.mod_loader, &modpack.version, mods)
}

/// "Fabric · 1.21.1 · 3 mods", or without the mods when they can't be read.
fn facts(loader: ModLoader, version: &str, mods: Option<usize>) -> String {
    let mut line = format!("{loader} · {version}");
    if let Some(mods) = mods {
        line.push_str(" · ");
        line.push_str(&t_count("packMods", mods, &[]));
    }
    line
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

    #[test]
    fn facts_count_the_mods_that_can_be_read() {
        let line = |mods| facts(ModLoader::Fabric, "1.21.1", mods);
        assert_eq!(line(Some(0)), "Fabric · 1.21.1 · 0 mods");
        assert_eq!(line(Some(1)), "Fabric · 1.21.1 · 1 mod");
        assert_eq!(line(None), "Fabric · 1.21.1");
    }
}
