//! The ⋯ menu of an instance: what is rarely done with it.

use gpui::{Anchor, App, InteractiveElement as _, IntoElement, SharedString};
use gpui_component::menu::DropdownMenu as _;
use quadrant_host::launcher::{InstanceInfo, InstanceState};

use super::{dialogs, export};
use crate::{
    assets::MdIcon,
    backend::Backend,
    instances::{self, Op, play},
    ops::InFlight,
    pages::modpacks::menu::{button as menu_button, danger_entry, entry},
    theme::Tone,
};

/// The button that opens the menu.
pub fn button(info: &InstanceInfo, cx: &mut App) -> impl IntoElement + use<> {
    let id = info.instance.id().to_string();
    let busy = InFlight::<Op>::is_any(cx, |op| {
        let does = matches!(
            op,
            Op::Duplicate { .. } | Op::Delete(_) | Op::ApplyModpack { .. }
        );
        does && op.instance() == Some(&id)
    });
    let exporting = InFlight::<Op>::global(cx);
    let mut exporting = exporting.read(cx).iter();
    let exporting = exporting.find_map(|op| match op {
        Op::Export {
            id: other, give_up, ..
        } if *other == id => Some(give_up.clone()),
        _ => None,
    });
    let idle = info.state == InstanceState::Idle && exporting.is_none();
    let selector = format!("more-{id}");
    let button = menu_button(
        SharedString::from(selector.clone()),
        Tone::Control,
        Some(&info.instance.name),
        busy,
        cx,
    )
    .debug_selector(move || selector);
    let info = info.clone();
    button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
        let instance = info.instance.clone();
        let demo = id.clone();
        let (folder, repair) = (id.clone(), id.clone());
        let (renamed, copied) = (instance.clone(), instance.clone());
        let (exported, deleted) = (instance.clone(), instance);
        let exporting = exporting.clone();
        menu.item(
            entry(
                "menu-demo",
                "playDemo",
                MdIcon::PlayArrow,
                move |window, cx| play::play(demo.clone(), true, window, cx),
            )
            .disabled(!idle),
        )
        .item(entry(
            "menu-folder",
            "openGameFolder",
            MdIcon::Folder,
            move |_, cx| open_folder(folder.clone(), cx),
        ))
        .item(entry(
            "menu-rename",
            "rename",
            MdIcon::Edit,
            move |window, cx| dialogs::rename(&renamed, window, cx),
        ))
        .item(
            entry(
                "menu-duplicate",
                "duplicate",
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
        .separator()
        .item({
            let pack = info.modpack.clone();
            danger_entry("menu-delete", "deleteInstance", move |window, cx| {
                dialogs::delete(&deleted, pack.clone(), window, cx)
            })
            .disabled(!idle)
        })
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
