//! What is rarely done with an instance, as entries of the ⋯ menus.

use gpui::{Anchor, App, InteractiveElement as _, IntoElement};
use gpui_component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use quadrant_host::launcher::{GiveUp, InstanceInfo, InstanceState};

use super::{dialogs, export};
use crate::{
    assets::MdIcon,
    backend::Backend,
    instances::{self, Op, play},
    ops::InFlight,
    pages::modpacks::menu::{button as menu_button, danger_entry_unless, entry},
    theme::Tone,
};

/// Whether something that the menu started keeps the instance.
pub fn is_busy(info: &InstanceInfo, cx: &App) -> bool {
    InFlight::<Op>::is_any(cx, |op| {
        let does = matches!(
            op,
            Op::Duplicate { .. } | Op::Delete(_) | Op::ApplyModpack { .. }
        );
        does && op.instance() == Some(info.instance.id())
    })
}

/// How to end the export of the instance, while one runs.
fn exporting(info: &InstanceInfo, cx: &mut App) -> Option<GiveUp> {
    let ops = InFlight::<Op>::global(cx);
    let mut running = ops.read(cx).iter();
    running.find_map(|op| match op {
        Op::Export { id, give_up, .. } if id == info.instance.id() => Some(give_up.clone()),
        _ => None,
    })
}

fn is_idle(info: &InstanceInfo, cx: &mut App) -> bool {
    info.state == InstanceState::Idle && exporting(info, cx).is_none()
}

/// The ⋯ menu on the instance's page.
pub fn button(info: &InstanceInfo, cx: &mut App) -> impl IntoElement + use<> {
    let (name, busy) = (&info.instance.name, is_busy(info, cx));
    let button = menu_button("more-open", Tone::Control, Some(name), busy, cx)
        .debug_selector(|| "more-open".into());
    let info = info.clone();
    button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
        let menu = menu.item(rename_entry(&info)).separator();
        entries(menu, &info, None, cx)
            .separator()
            .item(delete_entry(&info, None, cx))
    })
}

pub fn rename_entry(info: &InstanceInfo) -> PopupMenuItem {
    let instance = info.instance.clone();
    entry("menu-rename", "rename", MdIcon::Edit, move |window, cx| {
        dialogs::rename(&instance, window, cx)
    })
}

/// What can be done with the instance, which the modpack `pack` is played with
/// if the menu is that one's.
pub fn entries(
    menu: PopupMenu,
    info: &InstanceInfo,
    pack: Option<&str>,
    cx: &mut App,
) -> PopupMenu {
    let id = info.instance.id().to_string();
    let exporting = exporting(info, cx);
    let idle = is_idle(info, cx);
    let (folder, demo, repair) = (id.clone(), id.clone(), id);
    let (copied, exported) = (info.instance.clone(), info.instance.clone());
    let duplicate = match pack {
        Some(_) => "duplicateWorlds",
        None => "duplicate",
    };
    menu.item(entry(
        "menu-folder",
        "openGameFolder",
        MdIcon::Folder,
        move |_, cx| open_folder(folder.clone(), cx),
    ))
    .item(
        entry(
            "menu-demo",
            "playDemo",
            MdIcon::PlayArrow,
            move |window, cx| play::play(demo.clone(), true, window, cx),
        )
        .disabled(!idle),
    )
    .item(
        entry(
            "menu-duplicate",
            duplicate,
            MdIcon::ContentCopy,
            move |window, cx| dialogs::duplicate(&copied, window, cx),
        )
        .disabled(!idle),
    )
    .item(
        entry("menu-repair", "repairFiles", MdIcon::Build, move |_, cx| {
            InFlight::start(Op::Repair(repair.clone()), cx);
        })
        .disabled(!idle),
    )
    .item(match exporting {
        Some(give_up) => entry("menu-export", "cancelExport", MdIcon::Close, move |_, _| {
            give_up.now()
        }),
        None => entry(
            "menu-export",
            "exportForPrism",
            MdIcon::Archive,
            move |window, cx| export::open(&exported, window, cx),
        )
        .disabled(!idle),
    })
}

/// Deletes the instance, which are the worlds of the modpack `pack` if the menu
/// is that one's.
pub fn delete_entry(info: &InstanceInfo, pack: Option<&str>, cx: &mut App) -> PopupMenuItem {
    let (name, label) = match pack {
        Some(_) => ("menu-delete-worlds", "deleteWorlds"),
        None => ("menu-delete", "delete"),
    };
    let (deleted, pack) = (info.clone(), pack.map(str::to_string));
    danger_entry_unless(!is_idle(info, cx), name, label, move |window, cx| {
        dialogs::delete(&deleted, pack.clone(), window, cx)
    })
}

/// Shows the folder the game runs in, which is there from the start.
pub fn open_folder(id: String, cx: &mut App) {
    let task = Backend::global(cx).run(cx, |host| async move { host.launcher().game_folder(&id) });
    cx.spawn(async move |cx| {
        let folder = task.await;
        cx.update(|cx| match folder {
            Ok(folder) => cx.open_with_system(&folder),
            Err(error) => instances::fail(error, cx),
        });
    })
    .detach();
}
