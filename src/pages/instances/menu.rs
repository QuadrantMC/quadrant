//! What is rarely done with an instance, as entries of the ⋯ menus.

use gpui::App;
use gpui_component::menu::{PopupMenu, PopupMenuItem};
use quadrant_core::error::ErrorCode;
use quadrant_host::{
    app_paths,
    launcher::{AppStart, InstanceInfo, InstanceState, Place},
};

use super::dialogs;
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::t_with,
    instances::{self, Op, play},
    ops::InFlight,
    pages::{
        Target,
        modpacks::menu::{danger_entry_unless, entry},
    },
    sign_in,
    snackbar::{self, SnackbarKind},
};

/// Whether something that the menu started keeps the instance.
pub fn is_busy(info: &InstanceInfo, cx: &App) -> bool {
    InFlight::<Op>::is_any(cx, |op| {
        let does = matches!(
            op,
            Op::Duplicate { .. } | Op::PlayApart { .. } | Op::Delete(_) | Op::ApplyModpack { .. }
        );
        does && op.instance() == Some(info.instance.id())
    })
}

/// Whether nothing holds its files.
pub fn is_idle(info: &InstanceInfo, cx: &App) -> bool {
    let id = info.instance.id();
    let exports = InFlight::<Op>::is_any(
        cx,
        |op| matches!(op, Op::Export { id: exported, .. } if exported == id),
    );
    info.state == InstanceState::Idle && !exports
}

/// What can be done with the files of the instance.
pub fn entries(menu: PopupMenu, info: &InstanceInfo, cx: &mut App) -> PopupMenu {
    let id = info.instance.id().to_string();
    let idle = is_idle(info, cx);
    let (folder, demo, repair) = (id.clone(), id.clone(), id);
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
            "menu-repair",
            "repairFiles",
            MdIcon::Build,
            move |window, cx| {
                if !sign_in::asks_first(window, cx) {
                    InFlight::start(Op::Repair(repair.clone()), cx);
                }
            },
        )
        .disabled(!idle),
    )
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

/// Puts something on the desktop that plays `target`.
pub fn shortcut_entry(target: Target) -> PopupMenuItem {
    entry(
        "menu-shortcut",
        "addShortcut",
        MdIcon::InstallDesktop,
        move |window, cx| {
            // What it does needs one, and a modpack may get an instance first.
            if !sign_in::asks_first(window, cx) {
                add_shortcut(target.clone(), cx);
            }
        },
    )
}

fn add_shortcut(target: Target, cx: &mut App) {
    let name = target.name().to_string();
    let task = Backend::global(cx).run(cx, move |host| async move {
        let program = app_paths::current_executable().ok_or(ErrorCode::ShortcutUnavailable)?;
        let app = AppStart::new(program, &host)?;
        let id = match (target.instance(), target.modpack()) {
            (None, Some(modpack)) => {
                let instance = host.launcher().for_modpack(modpack)?;
                instance.id().to_string()
            }
            (id, _) => id.unwrap_or_default().to_string(),
        };
        host.launcher().make_shortcut(&id, Place::Desktop, app)
    });
    cx.spawn(async move |cx| {
        let made = task.await;
        cx.update(|cx| match made {
            Ok(_) => {
                let text = t_with("shortcutAdded", &[("name", &name)]);
                snackbar::show(cx, SnackbarKind::Success, text);
                instances::Instances::changed(cx);
            }
            Err(error) => instances::fail(error, cx),
        });
    })
    .detach();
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
