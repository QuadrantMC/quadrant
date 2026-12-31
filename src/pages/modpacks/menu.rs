//! The ⋯ menus of the Apply and Instances pages, which hold what is rarely done
//! with a pack or an instance.

use std::sync::Arc;

use gpui::{
    Anchor, App, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{
    Icon,
    menu::{DropdownMenu as _, PopupMenuItem},
};
use quadrant_core::models::LocalModpack;

use super::{
    cards::{Cards, OpenMods, id},
    cloud::CloudPack,
    form,
    list::ModpackList,
    op::Op,
    sync_panel,
};
use crate::{
    assets::MdIcon,
    i18n::{describe, t, t_with},
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{dialog_choice, pack_ui::changeable},
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Button},
};

/// The round button that opens such a menu. While something its menu started
/// runs, `busy`, it is a spinner and opens nothing. Screen readers say which
/// `pack` it is for.
pub fn button(
    id: impl Into<ElementId>,
    tone: Tone,
    pack: Option<&str>,
    busy: bool,
    cx: &App,
) -> Button {
    let label = match pack {
        Some(name) => t_with("moreActionsFor", &[("name", name)]),
        None => t("moreActions"),
    };
    widgets::filled(id, tone, cx)
        .size_10()
        .loading(busy)
        .when(!busy, |this| {
            this.child(Icon::new(MdIcon::MoreHoriz).size_5())
        })
        .accessibility_label(label)
        .tooltip(t("moreActions"))
}

/// The entry `name`, called `label` in the locales.
pub fn entry(
    name: &'static str,
    label: &'static str,
    icon: MdIcon,
    press: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    item(name, label, icon, false, press)
}

/// [`entry`] for what deletes something.
pub fn danger_entry(
    name: &'static str,
    label: &'static str,
    press: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    item(name, label, MdIcon::Delete, true, press)
}

fn item(
    name: &'static str,
    label: &'static str,
    icon: MdIcon,
    danger: bool,
    press: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    // Lighter than the danger text, or darker in a light theme: a highlighted
    // entry's fill is close to it.
    let p = theme::palette();
    let color = danger.then(|| theme::mix(p.text_danger, p.text, 0.35));
    let icon = Icon::new(icon).when_some(color, |icon, color| icon.text_color(color));
    PopupMenuItem::element(move |_, _| {
        div()
            .debug_selector(|| name.into())
            .when_some(color, |this, color| this.text_color(color))
            .child(t(label))
    })
    .accessibility_label(t(label))
    .icon(icon)
    .on_click(move |_, window, cx| press(window, cx))
}

impl Cards {
    /// The ⋯ menu of a modpack on this computer, without what its row or, if
    /// it is `applied`, its card has as a button.
    pub(super) fn local_menu(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        applied: bool,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let name = &modpack.name;
        let first_sync = self.offers_first_sync(modpack, cloud, cx);
        let busy = InFlight::<Op>::is_any(cx, |op| match op {
            Op::Update { from: running, .. } | Op::Export { name: running, .. } => running == name,
            Op::Delete(running) => running == name,
            Op::Share(running) => !applied && running == name,
            Op::Sync { modpack, .. } => !first_sync && modpack.name == *name,
            _ => false,
        });
        let button = button(id("more", name), Tone::Neutral, Some(name), busy, cx)
            .debug_selector(move || format!("more-{place}"));
        let list = cx.entity();
        let modpack = modpack.clone();
        let syncs = !first_sync && self.cloud.read(cx).account().is_some();
        button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
            let broken = !changeable(&modpack);
            #[cfg(feature = "launcher")]
            let menu = instance_entries(menu, &modpack.name, broken, cx);
            #[cfg(not(feature = "launcher"))]
            let _ = &cx;
            menu.when(!applied, |menu| {
                let (list, modpack) = (list.clone(), modpack.clone());
                menu.item(entry("menu-details", "details", MdIcon::Info, {
                    move |_, cx| {
                        let open = OpenMods::Local(as_it_is_now(&modpack, cx));
                        list.update(cx, |_, cx| cx.emit(open));
                    }
                }))
            })
            .item({
                let modpack = modpack.clone();
                entry(
                    "menu-edit",
                    "editModpack",
                    MdIcon::Edit,
                    move |window, cx| form::edit(as_it_is_now(&modpack, cx), window, cx),
                )
                .disabled(broken)
            })
            .when(syncs, |menu| {
                let modpack = modpack.clone();
                let sync = entry("menu-sync", "syncNow", MdIcon::Sync, move |_, cx| {
                    let op = Op::Sync {
                        modpack: as_it_is_now(&modpack, cx),
                        overwrite: false,
                    };
                    InFlight::start(op, cx);
                });
                menu.item(sync.disabled(broken))
            })
            .when(!applied, |menu| {
                let op = Op::Share(modpack.name.clone());
                let share = entry("menu-share", "share", MdIcon::Share, move |_, cx| {
                    InFlight::start(op.clone(), cx);
                });
                menu.item(share.disabled(broken))
            })
            .item({
                let name = modpack.name.clone();
                entry("menu-export", "export", MdIcon::Archive, move |_, cx| {
                    export(name.clone(), cx)
                })
            })
            .separator()
            .item({
                let name = modpack.name.clone();
                danger_entry("menu-delete", "deleteFromComputer", move |window, cx| {
                    let title = t_with("confirmDeleteModpack", &[("name", &name)]);
                    let text = t("confirmDeleteModpackText");
                    Op::Delete(name.clone()).confirm(title, text, t("delete"), window, cx)
                })
            })
        })
    }

    pub(super) fn cloud_menu(
        &self,
        place: usize,
        pack: &CloudPack,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let record = &pack.record;
        let busy = InFlight::<Op>::is_any(cx, |op| match op {
            Op::ShareRaw(running) => running.name == record.name,
            Op::DeleteSynced(running) => *running == record.modpack_id,
            Op::Invite { modpack_id, .. } => *modpack_id == record.modpack_id,
            _ => false,
        });
        let id = id("cloud-more", &record.modpack_id);
        let button = button(id, Tone::Neutral, Some(&record.name), busy, cx)
            .debug_selector(move || format!("more-{place}"));
        let list = cx.entity();
        let pack = pack.clone();
        button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let record = pack.record.clone();
            menu.when_some(pack.manifest.as_ref().ok(), |menu, modpack| {
                let (list, link) = (list.clone(), record.link());
                let (opened, shared) = (modpack.clone(), modpack.clone());
                menu.item(entry("menu-details", "details", MdIcon::Info, {
                    move |_, cx| {
                        let open = OpenMods::Cloud(opened.clone(), link.clone());
                        list.update(cx, |_, cx| cx.emit(open));
                    }
                }))
                // The op holds every mod, so it is only made by the press.
                .item(entry("menu-share", "share", MdIcon::Share, {
                    move |_, cx| {
                        InFlight::start(Op::ShareRaw(Box::new((*shared).clone())), cx);
                    }
                }))
            })
            .item(entry("menu-invite", "invite", MdIcon::PersonAdd, {
                let id = record.modpack_id.clone();
                move |window, cx| sync_panel::ask_invite(id.clone(), window, cx)
            }))
            .separator()
            .item(danger_entry(
                "menu-delete-synced",
                "deleteFromSync",
                move |window, cx| sync_panel::ask_delete(&record, window, cx),
            ))
        })
    }
}

/// The menu entries for the instance the modpack is played with, while the
/// launcher is shown. A `broken` one says no game that an instance could have.
#[cfg(feature = "launcher")]
fn instance_entries(
    menu: gpui_component::menu::PopupMenu,
    pack: &str,
    broken: bool,
    cx: &mut App,
) -> gpui_component::menu::PopupMenu {
    use crate::{
        instances::{Instances, Op},
        pages::{ChooseFor, choose_instance},
    };
    if !crate::launcher::is_shown(cx) {
        return menu;
    }
    let instances = Instances::global(cx);
    let is_bound = instances.read(cx).played_with(pack);
    let is_bound = is_bound.is_some_and(|info| info.instance.is_bound_to(pack));
    let choose = |purpose| {
        let pack = pack.to_string();
        move |window: &mut gpui::Window, cx: &mut App| {
            choose_instance(pack.clone(), purpose, window, cx)
        }
    };
    let play = entry(
        "menu-play-with",
        "playWithInstance",
        MdIcon::PlayArrow,
        choose(ChooseFor::Play),
    );
    let bind = entry(
        "menu-bind",
        "bindModpack",
        MdIcon::SportsEsports,
        choose(ChooseFor::Bind),
    );
    menu.item(play.disabled(broken))
        .item(bind.disabled(broken))
        .when(is_bound, |menu| {
            let pack = pack.to_string();
            menu.item(entry(
                "menu-unbind",
                "unbindModpack",
                MdIcon::Close,
                move |_, cx| {
                    let pack = pack.clone();
                    InFlight::start(Op::Bind { pack, to: None }, cx);
                },
            ))
        })
        .separator()
}

/// `modpack` as it was read last. A menu keeps the one it was opened with.
fn as_it_is_now(modpack: &Arc<LocalModpack>, cx: &mut App) -> Arc<LocalModpack> {
    let packs = LocalPacks::global(cx);
    packs
        .read(cx)
        .named(&modpack.name)
        .unwrap_or(modpack)
        .clone()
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
