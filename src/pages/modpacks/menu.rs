//! The ⋯ menus, which hold what is rarely done with a pack or an instance.

use std::sync::Arc;

#[cfg(feature = "launcher")]
use gpui::SharedString;
use gpui::{
    App, Context, ElementId, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    Icon,
    menu::{PopupMenu, PopupMenuItem},
    v_flex,
};
use quadrant_core::models::LocalModpack;
#[cfg(feature = "launcher")]
use quadrant_host::launcher::InstanceInfo;

use super::{
    cards::{At, Cards, OpenMods, id},
    cloud::{CloudList, CloudPack},
    compare, duplicate, form, groups,
    list::ModpackList,
    look::{self, Of},
    moving,
    op::Op,
    sync_panel,
};
#[cfg(feature = "launcher")]
use super::{entry::Tab, list::Shown, places::in_words, server};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    launcher,
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{
        Target, content_words, export, notes, pack_history,
        pack_ui::{changeable, muted},
    },
    theme::{self, Tone},
    widgets::{self, Button},
};
#[cfg(feature = "launcher")]
use crate::{
    instances::{
        Instances,
        entries::{Doing, Entry, doing},
    },
    pages::{
        add_files,
        instances::{self, choose_worlds, is_changing_worlds},
        pack_server,
    },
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

/// [`danger_entry`] for what ends something else.
pub fn danger_entry_with(
    icon: MdIcon,
    name: &'static str,
    label: &'static str,
    press: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    item(name, label, icon, true, press)
}

/// [`danger_entry`], which looks like any other that can't be pressed while it
/// is `off`.
pub fn danger_entry_unless(
    off: bool,
    name: &'static str,
    label: &'static str,
    press: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    item(name, label, MdIcon::Delete, !off, press).disabled(off)
}

/// [`entry`] with what it is about under it.
pub fn described(
    name: &'static str,
    label: &'static str,
    hint: &'static str,
    icon: MdIcon,
    press: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| {
        v_flex()
            .debug_selector(|| name.into())
            .py_1()
            .child(t(label))
            .child(muted(t(hint)))
    })
    .accessibility_label(t(label))
    .icon(Icon::new(icon))
    .on_click(move |_, window, cx| press(window, cx))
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
    /// The ⋯ menu of a modpack on this computer, without what there is a button
    /// for beside it. On the modpack's page it has no more than what the Manage
    /// tab doesn't, and sharing and syncing.
    pub(super) fn local_menu(
        &self,
        at: At,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let name = &modpack.name;
        let is_row = matches!(at, At::Row(_));
        let shares = !matches!(at, At::OnTop(_));
        let is_card = matches!(at, At::Row(_) | At::OnTop(_));
        let is_page = !is_card;
        let first_sync = is_card && self.offers_first_sync(modpack, cloud, cx);
        let busy = InFlight::<Op>::is_any(cx, |op| match op {
            Op::Update { from: running, .. } | Op::Duplicate { of: running, .. } => running == name,
            Op::Delete(running) => running == name,
            Op::Share { name: running, .. } => shares && running == name,
            Op::Sync { modpack, .. } => !first_sync && modpack.name == *name,
            _ => false,
        });
        // An open menu is known by its button, and goes with the launcher.
        let kind = if launcher::is_shown(cx) {
            "entry-more"
        } else {
            "more"
        };
        let button = button(id(kind, name), at.quiet(), Some(name), busy, cx)
            .debug_selector(move || format!("more-{at}"));
        let list = cx.entity();
        let modpack = modpack.clone();
        let all_synced = self.cloud.clone();
        let syncs = !first_sync && self.cloud.read(cx).account().is_some();
        button.with_menu(move |menu, window, cx| {
            let broken = !changeable(&modpack);
            let menu = fits(menu, window).when(is_row, |menu| {
                let (list, modpack) = (list.clone(), modpack.clone());
                menu.item(entry("menu-details", "details", MdIcon::Info, {
                    move |_, cx| {
                        let open = OpenMods::Local(as_it_is_now(&modpack, cx));
                        list.update(cx, |_, cx| cx.emit(open));
                    }
                }))
            });
            let menu = match is_page {
                true => menu,
                false => managing(menu, &modpack, all_synced.clone(), cx),
            };
            menu.when(shares, |menu| {
                let modpack = modpack.clone();
                let share = entry("menu-share", "share", MdIcon::Share, move |window, cx| {
                    share(&as_it_is_now(&modpack, cx), window, cx);
                });
                menu.item(share.disabled(broken))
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
            .separator()
            .map(|menu| {
                #[cfg(feature = "launcher")]
                if launcher::is_shown(cx) {
                    return worlds_entries(menu, &modpack, is_page, &list, cx);
                }
                menu
            })
            .when(!is_page, |menu| {
                let name = modpack.name.clone();
                let off = is_playing(&name, cx);
                let press =
                    move |window: &mut Window, cx: &mut App| delete(name.clone(), window, cx);
                let label = "deleteFromComputer";
                menu.item(danger_entry_unless(off, "menu-delete", label, press))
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
        button.with_menu(move |menu, _, _| {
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
                let record = record.clone();
                move |window, cx| sync_panel::ask_invite(&record, window, cx)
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

/// The menu of what else there is to make than a modpack.
#[cfg(feature = "launcher")]
pub(super) fn new_entry(button: Button) -> impl IntoElement + use<> {
    button.with_menu(|menu, _, _| {
        let modpack = described(
            "new-modpack",
            "newEntryModpack",
            "newEntryModpackHint",
            MdIcon::Extension,
            form::create,
        );
        let minecraft = described(
            "new-minecraft",
            "newEntryMinecraft",
            "newEntryMinecraftHint",
            MdIcon::SportsEsports,
            instances::create,
        );
        menu.item(modpack).item(minecraft).separator().item(entry(
            "new-import",
            "importFile",
            MdIcon::FileDownload,
            |window, cx| add_files::choose(None, window, cx),
        ))
    })
}

/// What the Manage tab of a modpack has too, but for its server.
fn managing(
    menu: PopupMenu,
    modpack: &Arc<LocalModpack>,
    all_synced: Entity<CloudList>,
    cx: &mut App,
) -> PopupMenu {
    let of = Of::Pack(modpack.clone());
    let broken = !changeable(modpack);
    let menu = arranging(menu, &of, broken).item({
        let modpack = modpack.clone();
        entry(
            "menu-edit",
            "versionAndLoaderMenu",
            MdIcon::SportsEsports,
            move |window, cx| form::edit(as_it_is_now(&modpack, cx), window, cx),
        )
        .disabled(broken)
    });
    let menu = menu.item(entry("menu-history", "historyMenu", MdIcon::History, {
        let name = modpack.name.clone();
        move |window, cx| pack_history::open(name.clone(), window, cx)
    }));
    let menu = menu.item({
        let name = modpack.name.clone();
        entry(
            "menu-note",
            "noteAndTagsMenu",
            MdIcon::Label,
            move |window, cx| notes::open(&name, None, window, cx),
        )
    });
    // Its files are copied, with those of its worlds if it has any.
    let copies = !broken && !is_held(&modpack.name, cx);
    let (moved, compared) = (modpack.clone(), modpack.clone());
    copying(menu, of, copies)
        .item(
            entry(
                "menu-move",
                "moveMenu",
                MdIcon::Update,
                move |window, cx| {
                    moving::open(as_it_is_now(&moved, cx), None, window, cx);
                },
            )
            .disabled(!copies || modpack.mods.is_empty()),
        )
        .item(
            entry("menu-compare", "compareMenu", MdIcon::ViewList, {
                move |window, cx| {
                    let synced = all_synced.read(cx).packs().to_vec();
                    compare::open(compared.name.clone(), &synced, window, cx);
                }
            })
            .disabled(broken),
        )
}

/// What an entry is called and where it is in the list.
fn arranging(menu: PopupMenu, of: &Of, broken: bool) -> PopupMenu {
    let (looks, moves) = (of.clone(), of.key());
    menu.item(
        entry(
            "menu-look",
            "nameAndIconMenu",
            MdIcon::Edit,
            move |window, cx| look::open(looks.clone(), window, cx),
        )
        .disabled(broken),
    )
    .item(entry(
        "menu-group",
        "moveToGroupMenu",
        MdIcon::Folder,
        move |window, cx| groups::choose(moves.clone(), window, cx),
    ))
}

/// Another one of an entry, here or for elsewhere.
fn copying(menu: PopupMenu, of: Of, copies: bool) -> PopupMenu {
    let copied = of.clone();
    menu.item(
        entry(
            "menu-duplicate",
            "duplicateMenu",
            MdIcon::ContentCopy,
            move |window, cx| duplicate::open(copied.clone(), window, cx),
        )
        .disabled(!copies),
    )
    .item(entry(
        "menu-export",
        "exportMenu",
        MdIcon::Archive,
        move |window, cx| {
            let target = match &of {
                Of::Pack(modpack) => Target::of_modpack(&modpack.name, cx),
                #[cfg(feature = "launcher")]
                Of::Own(instance) => Target::of_instance(instance.id(), cx),
            };
            export::open(target, window, cx);
        },
    ))
}

/// Keeps `menu` inside the window, where it scrolls if it is longer.
pub(super) fn fits(menu: PopupMenu, window: &Window) -> PopupMenu {
    let room = window.viewport_size().height - rems(1.).to_pixels(window.rem_size());
    menu.scrollable(true).max_h(room)
}

/// Whether other worlds can be chosen for the modpack `name` now.
#[cfg(feature = "launcher")]
pub fn can_change_worlds(name: &str, cx: &mut App) -> bool {
    let packs = LocalPacks::global(cx);
    let packs = packs.read(cx);
    packs.named(name).is_some_and(|pack| changeable(pack)) && !is_playing(name, cx)
}

/// Whether the game of the modpack `name` runs or is installed.
pub(super) fn is_playing(name: &str, cx: &mut App) -> bool {
    #[cfg(feature = "launcher")]
    {
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let entry = instances.entry_for(name);
        matches!(doing(&entry, instances.all()), Doing::Here(_))
    }
    #[cfg(not(feature = "launcher"))]
    {
        let _ = (name, cx);
        false
    }
}

/// Shares `modpack`. Whether the address of its server goes along is asked
/// first.
pub(super) fn share(modpack: &LocalModpack, window: &mut Window, cx: &mut App) {
    #[cfg(feature = "launcher")]
    if let Some(server) = pack_server::of(modpack, cx).cloned() {
        return server::ask_to_share(modpack.name.clone(), server, window, cx);
    }
    let _ = window;
    let op = Op::Share {
        name: modpack.name.clone(),
        with_server: false,
    };
    InFlight::start(op, cx);
}

/// Whether something is done with the worlds of the modpack `name`.
pub(super) fn is_held(name: &str, cx: &mut App) -> bool {
    #[cfg(feature = "launcher")]
    {
        let instances = Instances::global(cx);
        let info = instances.read(cx).played_with(name).cloned();
        if info.is_some_and(|info| !instances::menu::is_idle(&info, cx)) {
            return true;
        }
    }
    is_playing(name, cx)
}

/// Asks whether to delete the modpack `name`, and says what becomes of its
/// worlds.
pub(super) fn delete(name: String, window: &mut Window, cx: &mut App) {
    let title = t_with("confirmDeleteModpack", &[("name", &name)]);
    let packs = LocalPacks::global(cx);
    let pack = packs.read(cx).named(&name);
    let text = t(
        match pack.is_some_and(|pack| content_words::holds_packs(pack)) {
            true => "confirmDeleteModpackFilesText",
            false => "confirmDeleteModpackText",
        },
    );
    #[cfg(feature = "launcher")]
    let text = match worlds_stay(&name, cx) {
        Some(stay) => format!("{text}\n\n{stay}").into(),
        None => text,
    };
    Op::Delete(name).confirm(title, text, t("delete"), window, cx)
}

#[cfg(feature = "launcher")]
pub(super) fn worlds_stay(name: &str, cx: &mut App) -> Option<SharedString> {
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let info = instances.played_with(name)?;
    let Entry::Pack(entry) = instances.entry_for(name) else {
        return None;
    };
    Some(match in_words(&entry.shared_with) {
        Some(names) => t_with("worldsStayShared", &[("names", &names)]),
        None => t_with("worldsStay", &[("name", &info.instance.name)]),
    })
}

/// The entries for the instance that the modpack is played with, if it has one.
/// On its page the server is on the Manage tab.
#[cfg(feature = "launcher")]
fn worlds_entries(
    menu: PopupMenu,
    modpack: &LocalModpack,
    is_page: bool,
    list: &Entity<ModpackList>,
    cx: &mut App,
) -> PopupMenu {
    let name = &modpack.name;
    let instances = Instances::global(cx);
    let info = instances.read(cx).played_with(name).cloned();
    let share = changeable(modpack).then(|| {
        let name = name.clone();
        entry("menu-worlds", "chooseWorlds", MdIcon::ViewList, {
            move |window, cx| choose_worlds(name.clone(), window, cx)
        })
        .disabled(is_playing(&modpack.name, cx) || is_changing_worlds(&modpack.name, cx))
    });
    let server = entry("menu-server", "packServerMenu", MdIcon::Dns, {
        let name = name.clone();
        move |window, cx| {
            let packs = LocalPacks::global(cx);
            if let Some(modpack) = packs.read(cx).named(&name).cloned() {
                server::choose(&modpack, window, cx);
            }
        }
    });
    let make_server = entry("menu-make-server", "serverPackMenu", MdIcon::Archive, {
        let name = name.clone();
        move |window, cx| {
            export::open_server(&name, window, cx);
        }
    })
    .disabled(!changeable(modpack));
    let shortcut = instances::menu::shortcut_entry(Target::of_modpack(name, cx));
    menu.when(info.is_some(), |menu| {
        let shown = Shown::Local(name.clone());
        menu.item(settings_entry(shown, list))
    })
    .when_some(share, PopupMenu::item)
    .when(!is_page, |menu| {
        menu.item(server.disabled(!changeable(modpack)))
            .item(make_server)
    })
    .item(shortcut)
    .when_some(info.as_ref(), |menu, info| {
        instances::menu::entries(menu, info, Some(name), cx)
    })
    .separator()
    .when_some(info.as_ref(), |menu, info| {
        menu.item(instances::menu::delete_entry(info, Some(name), cx))
    })
}

/// Opens how the game of the entry `shown` starts.
#[cfg(feature = "launcher")]
fn settings_entry(shown: Shown, list: &Entity<ModpackList>) -> PopupMenuItem {
    let (name, label) = ("menu-game-settings", "gameSettings");
    opens_tab(
        name,
        label,
        MdIcon::Settings,
        (shown, Tab::GameSettings),
        list,
    )
}

#[cfg(feature = "launcher")]
fn opens_tab(
    name: &'static str,
    label: &'static str,
    icon: MdIcon,
    (shown, tab): (Shown, Tab),
    list: &Entity<ModpackList>,
) -> PopupMenuItem {
    let list = list.clone();
    entry(name, label, icon, move |_, cx| {
        let open = OpenMods::Entry(shown.clone(), tab);
        list.update(cx, |_, cx| cx.emit(open));
    })
}

/// The ⋯ menu of an instance without a modpack.
#[cfg(feature = "launcher")]
pub(super) fn instance_menu(
    at: At,
    info: &InstanceInfo,
    cx: &mut Context<ModpackList>,
) -> impl IntoElement + use<> {
    let name = &info.instance.name;
    let id = self::id("own-more", info.instance.id());
    let busy = instances::menu::is_busy(info, cx);
    let list = cx.entity();
    let button =
        button(id, at.quiet(), Some(name), busy, cx).debug_selector(move || format!("more-{at}"));
    let info = info.clone();
    button.with_menu(move |menu, window, cx| {
        let shown = Shown::Own(info.instance.id().to_string());
        let menu = fits(menu, window).when(matches!(at, At::Row(_)), |menu| {
            let opened = (shown.clone(), Tab::Worlds);
            let icon = MdIcon::Info;
            menu.item(opens_tab("menu-details", "details", icon, opened, &list))
        });
        let of = Of::Own(Box::new(info.instance.clone()));
        let menu = arranging(menu, &of, false);
        let menu = copying(menu, of, instances::menu::is_idle(&info, cx))
            .separator()
            .item(settings_entry(shown, &list))
            .item(instances::menu::shortcut_entry(Target::Instance {
                id: info.instance.id().to_string(),
                name: info.instance.name.clone(),
            }));
        instances::menu::entries(menu, &info, None, cx)
            .separator()
            .item(instances::menu::delete_entry(&info, None, cx))
    })
}

/// `modpack` as it was read last. A menu keeps the one it was opened with.
pub(super) fn as_it_is_now(modpack: &Arc<LocalModpack>, cx: &mut App) -> Arc<LocalModpack> {
    let packs = LocalPacks::global(cx);
    packs
        .read(cx)
        .named(&modpack.name)
        .unwrap_or(modpack)
        .clone()
}
