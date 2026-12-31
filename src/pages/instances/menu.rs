//! What is rarely done with an instance, as entries of the ⋯ menus.

use gpui::{App, Window};
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use quadrant_host::launcher::{GiveUp, InstanceInfo, InstanceState};

use super::{dialogs, export};
use crate::{
    assets::MdIcon,
    backend::Backend,
    instances::{self, Op, play},
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{
        modpacks::menu::{danger_entry_unless, entry},
        pack_ui::changeable,
    },
};

/// Whether something that the menu started keeps the instance.
pub fn is_busy(info: &InstanceInfo, cx: &App) -> bool {
    InFlight::<Op>::is_any(cx, |op| {
        let does = matches!(
            op,
            Op::Duplicate { .. } | Op::Delete { .. } | Op::ApplyModpack { .. }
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
    let id = info.instance.id().to_string();
    let ops = InFlight::<Op>::global(cx);
    // What the menu starts waits for the same as this.
    info.state == InstanceState::Idle && !ops.read(cx).waits(&Op::Repair(id))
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
    let packs = LocalPacks::global(cx);
    let is_broken = |pack| {
        let packs = packs.read(cx).named(pack);
        packs.is_some_and(|pack| !changeable(pack))
    };
    let is_broken = pack.is_some_and(is_broken);
    let name = pack.unwrap_or(&info.instance.name).to_string();
    let (folder, repair) = (id.clone(), id.clone());
    let (copied, copied_name) = (id.clone(), name.clone());
    let (demo, demo_pack) = (id.clone(), pack.map(str::to_string));
    // Another modpack that is played with the instance may have been last.
    let missing_pack = demo_pack
        .clone()
        .filter(|_| info.modpack.as_deref() != pack);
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
            move |window, cx| match demo_pack.clone() {
                Some(pack) => play::play_modpack(pack, Some(demo.clone()), true, window, cx),
                None => play::play(demo.clone(), true, window, cx),
            },
        )
        .disabled(!idle || is_broken),
    )
    .item(
        entry(
            "menu-duplicate",
            duplicate,
            MdIcon::ContentCopy,
            move |window, cx| dialogs::duplicate(copied.clone(), &copied_name, window, cx),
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
            move |window, cx| {
                let name = name.clone();
                match missing_pack.clone() {
                    Some(pack) => {
                        let open = move |id, window: &mut Window, cx: &mut App| {
                            export::open(id, name.clone(), window, cx)
                        };
                        play::with_modpack(pack, Some(id.clone()), open, window, cx);
                    }
                    None => export::open(id.clone(), name, window, cx),
                }
            },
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
