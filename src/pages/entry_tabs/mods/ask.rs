//! What is asked before mods are turned off or on with others that have to do
//! with them, and before they are deleted.

use gpui::{
    Context, InteractiveElement as _, ParentElement as _, SharedString, Styled as _, WeakEntity,
    Window, div,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::modpacks::{
    items::PackItem,
    needs::{Lacking, RelatedMod},
};

use super::{ModsTab, text};
use crate::{
    dialog::Ask,
    i18n::{t, t_count, t_with},
    snackbar::{self, SnackbarKind},
    theme::Tone,
    widgets,
};

fn related(mods: &[RelatedMod]) -> String {
    text::names(mods.iter().map(|it| it.name.as_str()))
}

fn items(mods: &[RelatedMod]) -> Vec<PackItem> {
    mods.iter().map(|it| it.item.clone()).collect()
}

/// `named` for a single one, or `several` with how many there are.
fn of(named: &str, several: &str, names: &[SharedString]) -> SharedString {
    match names {
        [name] => t_with(named, &[("name", name)]),
        _ => t_count(several, names.len(), &[]),
    }
}

/// Turns `items` off. `needing` don't work without them, so it asks what is to
/// happen to those.
pub fn turn_off(
    tab: &mut ModsTab,
    turned: Vec<PackItem>,
    needing: Vec<RelatedMod>,
    window: &mut Window,
    cx: &mut Context<ModsTab>,
) {
    if needing.is_empty() {
        return tab.switch_now(turned, Vec::new(), false, cx);
    }
    let names = tab.names(&turned);
    let text = t_count(
        if turned.len() == 1 {
            "neededBy"
        } else {
            "severalNeededBy"
        },
        needing.len(),
        &[("names", &related(&needing))],
    );
    let [title, all] = match tab.only_mods(&turned) {
        true => ["turnOffMods", "turnOffAll"],
        false => ["turnOffFiles", "turnOffAllFiles"],
    };
    let words = Words {
        title: of("turnOffModsNamed", title, &names),
        text,
        all: t_count(all, turned.len() + needing.len(), &[]),
        only: of("onlyModsNamed", "onlyMods", &names),
    };
    with_others(words, turned, items(&needing), false, window, cx);
}

/// Turns `items` on. What they need and is off comes along, unless the user
/// doesn't want that.
pub fn turn_on(
    tab: &mut ModsTab,
    turned: Vec<PackItem>,
    lacking: Lacking,
    window: &mut Window,
    cx: &mut Context<ModsTab>,
) {
    let names = tab.names(&turned);
    if let [first, ..] = lacking.missing.as_slice() {
        let ids = text::names(lacking.missing.iter().map(|it| it.id.as_str()));
        let needer = text::names(first.needed_by.iter().map(String::as_str));
        let text = t_with("needIsMissing", &[("name", &needer), ("needs", &ids)]);
        snackbar::show(cx, SnackbarKind::Warning, text);
    }
    if lacking.off.is_empty() {
        return tab.switch_now(turned, Vec::new(), true, cx);
    }
    let text = t_count(
        if turned.len() == 1 {
            "needsOff"
        } else {
            "severalNeedOff"
        },
        lacking.off.len(),
        &[("names", &related(&lacking.off))],
    );
    let [title, all] = match tab.only_mods(&turned) {
        true => ["turnOnMods", "turnOnAll"],
        false => ["turnOnFiles", "turnOnAllFiles"],
    };
    let words = Words {
        title: of("turnOnModsNamed", title, &names),
        text,
        all: t_count(all, turned.len() + lacking.off.len(), &[]),
        only: of("onlyModsNamed", "onlyMods", &names),
    };
    with_others(words, turned, items(&lacking.off), true, window, cx);
}

struct Words {
    title: SharedString,
    text: SharedString,
    all: SharedString,
    only: SharedString,
}

/// Asks whether to turn `turned` with `others` or alone.
fn with_others(
    words: Words,
    turned: Vec<PackItem>,
    others: Vec<PackItem>,
    on: bool,
    window: &mut Window,
    cx: &mut Context<ModsTab>,
) {
    let tab: WeakEntity<ModsTab> = cx.weak_entity();
    let (kept, alone) = ((tab.clone(), turned.clone()), (tab.clone(), turned.clone()));
    let body = move |_: &mut Window, cx: &mut gpui::App| {
        let (tab, turned) = alone.clone();
        let only = widgets::pill_button("only-these", Tone::Control, words.only.clone(), None, cx)
            .max_w_full()
            .debug_selector(|| "only-these".into())
            .on_click(move |_, window, cx| {
                window.close_dialog(cx);
                let turned = turned.clone();
                let _ = tab.update(cx, |tab, cx| tab.switch_now(turned, Vec::new(), on, cx));
            });
        v_flex()
            .gap_4()
            .child(div().child(words.text.clone()))
            .child(h_flex().child(only))
    };
    Ask::new(words.title, words.all)
        .on_cancel(move |_, cx| {
            let (tab, turned) = kept;
            let _ = tab.update(cx, |tab, cx| tab.keep(&turned, cx));
        })
        .open(
            body,
            move |_, cx| {
                let _ = tab.update(cx, |tab, cx| tab.switch_now(turned, others, on, cx));
            },
            window,
            cx,
        );
}

/// Asks before the files of `deleted` are gone for good.
pub fn delete(
    tab: &ModsTab,
    deleted: Vec<PackItem>,
    needing: Vec<RelatedMod>,
    window: &mut Window,
    cx: &mut Context<ModsTab>,
) {
    let names = tab.names(&deleted);
    let mut says: Vec<SharedString> = Vec::new();
    if deleted.len() > 1 {
        let all = text::names(names.iter().map(|name| name.as_ref()));
        says.push(format!("{all}.").into());
    }
    says.push(t_count("modsDeleteText", deleted.len(), &[]));
    if !needing.is_empty() {
        says.push(t_count(
            if deleted.len() == 1 {
                "neededBy"
            } else {
                "severalNeededBy"
            },
            needing.len(),
            &[("names", &related(&needing))],
        ));
    }
    let title = match tab.only_mods(&deleted) {
        true => "deleteMods",
        false => "deleteFiles",
    };
    let tab = cx.weak_entity();
    Ask::destructive(of("deleteModsNamed", title, &names), t("delete")).open(
        move |_, _| v_flex().gap_2().children(says.iter().cloned()),
        move |_, cx| {
            let _ = tab.update(cx, |tab, cx| tab.delete_now(deleted, cx));
        },
        window,
        cx,
    );
}
