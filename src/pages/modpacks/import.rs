//! A modpack from a file that Quadrant exported: which one, and under which
//! name. Anybody can have made the file, so what is in it is said first.

use std::path::PathBuf;

use gpui::{
    App, AppContext as _, Entity, InteractiveElement as _, IntoElement as _, ParentElement as _,
    PathPromptOptions, SharedString, Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{
    WindowExt as _,
    input::{Input, InputState},
    v_flex,
};
use quadrant_core::{modpacks::FREE_MODPACK, pack_dir::clean_name};

use super::{
    form::field,
    in_page,
    op::{Op, Outcome, Packed},
    pill,
    review::{self, Review},
};
use crate::{
    dialog::{Ask, Ready},
    i18n::{describe, t, t_count, t_with},
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{
        dialog_choice,
        pack_ui::{facts, muted},
    },
    snackbar::{self, SnackbarKind},
    theme, widgets,
};

/// Has the user choose the file.
pub fn choose(window: &mut Window, cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some(t("importFile")),
    });
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let chosen = dialog_choice(chosen.await);
        let _ = handle.update(cx, |_, window, cx| match chosen {
            Ok(Some(files)) => {
                if let Some(file) = files.into_iter().next() {
                    read(file, window, cx);
                }
            }
            Ok(None) => {}
            Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
        });
    })
    .detach();
}

/// Reads `file`, then asks whether to import it.
pub fn read(file: PathBuf, window: &mut Window, cx: &mut App) {
    let handle = window.window_handle();
    let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
        if let Ok(Outcome::Packed(packed)) = result {
            let _ = handle.update(cx, |_, window, cx| ask((**packed).clone(), window, cx));
        }
    };
    InFlight::start_then(Op::ReadImport(file), then, cx);
}

/// `name`, or what comes closest to it and isn't taken.
fn free_name(name: &str, is_taken: impl Fn(&str) -> bool) -> String {
    let name = clean_name(name).unwrap_or_else(|| t("modpack").to_string());
    let numbered = (2..).map(|number| format!("{name} {number}"));
    let mut all = std::iter::once(name.clone()).chain(numbered);
    all.find(|name| !is_taken(name)).unwrap_or(name)
}

/// Whether there is a modpack of that name, which on some systems is one that
/// differs only in case.
fn is_taken(name: &str, packs: &LocalPacks) -> bool {
    let name = name.to_lowercase();
    name == FREE_MODPACK || packs.listed().any(|pack| pack.name.to_lowercase() == name)
}

/// The name that is typed, or why it can't be used.
fn typed(
    input: &Entity<InputState>,
    packs: &Entity<LocalPacks>,
    cx: &App,
) -> Result<String, &'static str> {
    let name = clean_name(&input.read(cx).value()).ok_or("modpackNameRequired")?;
    match is_taken(&name, packs.read(cx)) {
        true => Err("errorModpackExists"),
        false => Ok(name),
    }
}

pub fn ask(packed: Packed, window: &mut Window, cx: &mut App) {
    let packs = LocalPacks::global(cx);
    let Packed {
        file,
        modpack,
        own_uploads,
    } = packed;
    let manifest = modpack.manifest;
    let suggested = free_name(&manifest.name, |name| is_taken(name, packs.read(cx)));
    let name = cx.new(|cx| InputState::new(window, cx).default_value(suggested));
    let facts = facts(
        manifest.mod_loader,
        &manifest.version,
        Some(manifest.mods.len()),
    );
    let unlisted = modpack.unlisted;
    let review = Review::of(&manifest.mods, &own_uploads);
    let body = {
        let (name, packs) = (name.clone(), packs.clone());
        move |_: &mut Window, cx: &mut App| {
            let wrong = typed(&name, &packs, cx).err();
            v_flex()
                .gap_4()
                .child(
                    v_flex()
                        .gap_2()
                        .child(field(
                            t("name"),
                            pill(Input::new(&name).appearance(false)).into_any_element(),
                        ))
                        .child(muted(facts.clone()))
                        .when_some(wrong, |this, wrong| {
                            this.child(
                                div()
                                    .debug_selector(|| "import-name-wrong".into())
                                    .text_sm()
                                    .text_color(theme::palette().text_danger)
                                    .child(t(wrong)),
                            )
                        }),
                )
                .when(unlisted > 0, |this| {
                    let text = t_count("importFileUnlisted", unlisted, &[]);
                    this.child(
                        div()
                            .debug_selector(|| "import-unlisted".into())
                            .child(widgets::caution(widgets::Caution::Note, text)),
                    )
                })
                .when(!review.is_empty(), |this| {
                    this.child(review::warnings("import-review", &review))
                })
                .child(t("importFileWarning"))
        }
    };
    let ready = {
        let (name, packs) = (name.clone(), packs.clone());
        move |cx: &App| {
            if InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Import { .. })) {
                Ready::Working
            } else if typed(&name, &packs, cx).is_ok() {
                Ready::Yes
            } else {
                Ready::No
            }
        }
    };
    let title = t_with("importFileTitle", &[("name", &manifest.name)]);
    let import = move |dialog, window: &mut Window, cx: &mut App| {
        let Ok(name) = typed(&name, &packs, cx) else {
            return;
        };
        let handle = window.window_handle();
        let made = name.clone();
        let then = move |result: &Result<Outcome, SharedString>, cx: &mut App| {
            if result.is_ok() {
                let _ = handle.update(cx, |_, window, cx| {
                    window.close_dialog_by_id(dialog, cx);
                    in_page(window, cx, |page, window, cx| {
                        page.open_named(made, window, cx)
                    });
                });
            }
        };
        let file = file.clone();
        InFlight::start_then(Op::Import { file, name }, then, cx);
    };
    Ask::new(title, t("prismImportStart"))
        .of_launcher()
        .open_form(body, ready, import, window, cx);
}
