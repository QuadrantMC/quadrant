//! What is asked before mods are turned off or on with others that have to do
//! with them, and before they are deleted.

use gpui::{
    Context, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::modpacks::{
    items::PackItem,
    needs::{Lacking, RelatedMod},
};

use super::{ModsTab, text};
use crate::{
    dialog::{self, Ask},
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

/// `key` in its form for one mod, named, or for several.
fn of(key: &str, names: &[SharedString]) -> SharedString {
    match names {
        [name] => t_with(&format!("{key}Named"), &[("name", name)]),
        _ => t_count(key, names.len(), &[]),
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
    let words = Words {
        title: of("turnOffMods", &names),
        text,
        all: t_count("turnOffAll", turned.len() + needing.len(), &[]),
        only: of("onlyMods", &names),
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
    let words = Words {
        title: of("turnOnMods", &names),
        text,
        all: t_count("turnOnAll", turned.len() + lacking.off.len(), &[]),
        only: of("onlyMods", &names),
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
    let body = move |_: &mut Window, _: &mut gpui::App| {
        let (tab, turned) = alone.clone();
        let only = widgets::block_button("only-these", Tone::Control, words.only.clone(), None)
            .w_auto()
            .max_w_full()
            .px_4()
            .min_h_10()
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
    let mut says = Vec::new();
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
    if deleted.len() > 1 {
        let all = text::names(names.iter().map(|name| name.as_ref()));
        says.push(format!("{all}.").into());
    }
    says.push(t_count("modsDeleteText", deleted.len(), &[]));
    let tab = cx.weak_entity();
    Ask::destructive(of("deleteMods", &names), t("delete")).open(
        dialog::text(says.join(" ")),
        move |_, cx| {
            let _ = tab.update(cx, |tab, cx| tab.delete_now(deleted, cx));
        },
        window,
        cx,
    );
}
