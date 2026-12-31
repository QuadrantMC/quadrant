//! Adding jars from this computer to a modpack.

use std::path::PathBuf;

use gpui::{App, PathPromptOptions, SharedString, Window};
use quadrant_core::{
    identify::FileKind,
    local_files::{Already, FoundFile, Misfit},
};

use super::text;
use crate::{
    backend::Backend,
    dialog::{self, Ask},
    i18n::{describe, t, t_count, t_with},
    local_packs::LocalPacks,
    pages::dialog_choice,
    snackbar::{self, SnackbarKind},
};

/// Has the user choose files and adds them to `modpack`.
pub fn pick(modpack: String, window: &mut Window, cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: None,
    });
    window
        .spawn(cx, async move |cx| {
            let chosen = dialog_choice(chosen.await);
            let _ = cx.update(|window, cx| match chosen {
                Ok(Some(paths)) => look(modpack, paths, window, cx),
                Ok(None) => {}
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
        })
        .detach();
}

/// Looks at the files at `paths` first, and asks if one of them may not be what
/// the user wants.
pub fn look(modpack: String, paths: Vec<PathBuf>, window: &mut Window, cx: &mut App) {
    let into = modpack.clone();
    let task = Backend::global(cx).run(cx, |host| async move {
        host.look_at_files(paths, Some(&into), None).await
    });
    window
        .spawn(cx, async move |cx| {
            let found = task.await;
            let _ = cx.update(|window, cx| match found {
                Ok(found) => check(modpack, found, window, cx),
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
        })
        .detach();
}

fn check(modpack: String, found: Vec<FoundFile>, window: &mut Window, cx: &mut App) {
    let (added, refused): (Vec<_>, Vec<_>) = found
        .into_iter()
        .partition(|file| file.kind == FileKind::Mod && file.can_be_added());
    if added.is_empty() {
        let text = match refused.first() {
            Some(file) if file.already == Some(Already::Same) => {
                t_with("fileIsThere", &[("name", &file.name)])
            }
            _ => t("noModAmongFiles"),
        };
        return snackbar::show(cx, SnackbarKind::Neutral, text);
    }
    let doubts: Vec<_> = added.iter().filter_map(doubt).collect();
    if doubts.is_empty() {
        return add(modpack, added, cx);
    }
    let title = t_count("addFilesTitle", added.len(), &[("modpack", &modpack)]);
    Ask::new(title, t("addThem")).open(
        dialog::text(doubts.join(" ")),
        move |_, cx| add(modpack, added, cx),
        window,
        cx,
    );
}

/// What speaks against adding `file`.
fn doubt(file: &FoundFile) -> Option<SharedString> {
    let name = ("name", file.name.as_str());
    match (&file.misfit, &file.already) {
        (Some(Misfit::Loader(loaders)), _) => {
            let loaders: Vec<_> = loaders.iter().map(ToString::to_string).collect();
            Some(t_with(
                "fileForOther",
                &[name, ("what", &loaders.join(", "))],
            ))
        }
        (Some(Misfit::Minecraft(versions)), _) => {
            let versions = format!("Minecraft {versions}");
            Some(t_with("fileForOther", &[name, ("what", &versions)]))
        }
        (None, Some(Already::OtherVersion(_))) if file.replaces() => {
            Some(t_with("fileReplaces", &[name]))
        }
        _ => None,
    }
}

fn add(modpack: String, files: Vec<FoundFile>, cx: &mut App) {
    let names: Vec<_> = files.iter().map(|file| file.name.clone()).collect();
    let task = Backend::global(cx).run(cx, |host| async move {
        host.add_files(files, Some(&modpack), None).await
    });
    cx.spawn(async move |cx| {
        let added = task.await;
        cx.update(|cx| {
            LocalPacks::changed(cx);
            let failed = match added {
                Ok(added) => added.into_iter().find_map(|file| file.result.err()),
                Err(error) => Some(error),
            };
            let (kind, said) = match failed {
                None => {
                    let names = text::names(names.iter().map(String::as_str));
                    let said = t_with("filesAdded", &[("names", &names)]);
                    (SnackbarKind::Success, said)
                }
                Some(error) => (SnackbarKind::Error, describe(error)),
            };
            snackbar::show(cx, kind, said);
        });
    })
    .detach();
}
