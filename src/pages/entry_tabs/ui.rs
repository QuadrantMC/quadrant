//! What the tabs are drawn with.

use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui::{
    App, Div, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Rems,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Icon, WindowExt as _,
    dialog::DialogId,
    h_flex,
    input::{Input, InputState},
    menu::PopupMenuItem,
    v_flex,
};
use quadrant_host::launcher::InstanceState;

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::t,
    instances::{self, Instances},
    launcher,
    ops::InFlight,
    pages::pack_ui::muted,
    theme, widgets,
};

pub use crate::pages::modpacks::menu::{button as menu_button, danger_entry};

/// How long a name may be, as the host has it for worlds.
pub const MAX_NAME: usize = 100;

/// `typed` as a name, if it can be one.
pub fn name(typed: &str) -> Option<String> {
    let name = typed.trim();
    let fits = !name.is_empty() && name.chars().count() <= MAX_NAME;
    (fits && !name.contains(char::is_control)).then(|| name.to_string())
}

/// Whether the files of the instance `id` can't be changed now: its game runs or
/// is installed, or something else is done to it.
pub fn is_busy(id: &str, cx: &mut App) -> bool {
    let instances = Instances::global(cx);
    let state = instances.read(cx).get(id).map(|info| info.state.clone());
    state != Some(InstanceState::Idle)
        || InFlight::<instances::Op>::is_any(cx, |op| op.instance() == Some(id))
}

pub fn is_running(id: &str, cx: &mut App) -> bool {
    let instances = Instances::global(cx);
    let info = instances.read(cx).get(id);
    info.is_some_and(|info| matches!(info.state, InstanceState::Running { .. }))
}

/// A slice of a card whose parts are items of a list, with the card's top or
/// bottom if it is the `first` or the `last` one.
pub fn slice(first: bool, last: bool, content: impl IntoElement) -> Div {
    let card = div()
        .mx_4()
        .px_4()
        .bg(theme::palette().surface)
        .when(first, |this| this.pt_4().rounded_t(theme::radius_card()))
        .when(last, |this| this.pb_4().rounded_b(theme::radius_card()))
        .child(content);
    // Flex items keep their margins inside the item.
    v_flex().w_full().when(last, |this| this.pb_4()).child(card)
}

/// A part's heading, with what is done to all of it at the right.
pub fn head(title: SharedString, actions: impl IntoIterator<Item = impl IntoElement>) -> Div {
    h_flex()
        .w_full()
        .min_h_10()
        .flex_wrap()
        .gap_2()
        .mb_2()
        .child(
            widgets::heading(title)
                .flex_1()
                .min_w_0()
                .text_lg()
                .font_weight(FontWeight::EXTRA_BOLD),
        )
        .children(actions)
}

/// One of the things listed on a card.
pub fn row(selector: String) -> Div {
    h_flex()
        .debug_selector(move || selector)
        .w_full()
        .gap_3()
        .my_1()
        .px_3()
        .py_2p5()
        .rounded(theme::radius_card())
        .map(theme::card)
}

/// What a row says: the name, and what is known of it under that.
pub fn about(name: SharedString, line: impl IntoElement) -> Div {
    v_flex()
        .flex_1()
        .min_w_0()
        .gap_0p5()
        .child(
            div()
                .w_full()
                .truncate()
                .font_weight(FontWeight::BOLD)
                .child(name),
        )
        .child(line)
}

/// A line under a name that is cut where the row ends.
pub fn line(text: impl Into<SharedString>) -> Div {
    muted(text.into()).w_full().truncate()
}

/// What a card says when it has nothing to list.
pub fn nothing(text: SharedString) -> Div {
    muted(text).w_full().py_3()
}

/// An entry of a ⋯ menu, with a `hint` under its label if it needs one.
pub fn entry(
    name: &'static str,
    label: SharedString,
    hint: Option<SharedString>,
    icon: impl Into<Icon>,
    press: impl Fn(&mut Window, &mut App) + 'static,
) -> PopupMenuItem {
    let shown = label.clone();
    PopupMenuItem::element(move |_, _| {
        v_flex()
            .debug_selector(|| name.into())
            .when(hint.is_some(), |this| this.py_1())
            .child(shown.clone())
            .children(hint.clone().map(|hint| {
                div()
                    .text_xs()
                    .text_color(theme::palette().text_muted)
                    .child(hint)
            }))
    })
    .accessibility_label(label)
    .icon(icon.into())
    .on_click(move |_, window, cx| press(window, cx))
}

/// A text field of a dialog, called `name` in the tests, under its label.
pub fn text_field(name: &'static str, label: SharedString, state: &Entity<InputState>) -> Div {
    let input = Input::new(state)
        .aria_label(label.clone())
        .appearance(false)
        .h_10()
        .rounded(theme::radius_pill());
    let field = div()
        .debug_selector(move || name.into())
        .child(theme::field(input));
    labelled(label, field)
}

/// A field to search in, called `name` in the tests.
pub fn search_field(name: &'static str, state: &Entity<InputState>) -> Div {
    let icon = Icon::new(MdIcon::Search)
        .size_4()
        .text_color(theme::palette().text_muted);
    let input = Input::new(state)
        .aria_label(t("search"))
        .appearance(false)
        .prefix(icon)
        .h_10()
        .rounded(theme::radius_pill());
    div()
        .debug_selector(move || name.into())
        .child(theme::field(input))
}

/// `control` under its bold label.
pub fn labelled(label: SharedString, control: impl IntoElement) -> Div {
    v_flex()
        .min_w_0()
        .gap_2()
        .child(div().font_weight(FontWeight::BOLD).child(label))
        .child(control)
}

/// Opens what `find` makes of the game's folder.
pub fn open_folder(
    id: String,
    find: impl FnOnce(PathBuf) -> anyhow::Result<PathBuf> + Send + 'static,
    cx: &mut App,
) {
    let task = Backend::global(cx).run(cx, move |host| async move {
        let folder = find(host.launcher().game_folder(&id)?)?;
        std::fs::create_dir_all(&folder)?;
        Ok(folder)
    });
    cx.spawn(async move |cx| {
        let folder = task.await;
        cx.update(|cx| match folder {
            Ok(folder) => cx.open_with_system(&folder),
            Err(error) => instances::fail(error, cx),
        });
    })
    .detach();
}

/// Opens a dialog that asks nothing, only to look at or pick from its `body`,
/// at most `width` wide. Like all about the launcher it closes when that is
/// hidden.
pub fn show_dialog<B: IntoElement>(
    title: Option<SharedString>,
    width: Rems,
    body: impl Fn(&mut Window, &mut App) -> B + 'static,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let id = Rc::new(Cell::new(None));
    let end = {
        let id = id.clone();
        launcher::on_hidden(window, cx, move |window, cx| {
            if let Some(id) = id.take() {
                window.close_dialog_by_id(id, cx);
            }
        })
    };
    let opened = window.open_dialog(cx, move |dialog, window, cx| {
        // Lives as long as the dialog.
        let _ = &end;
        let rem = window.rem_size();
        let room = window.viewport_size().width - rems(2.) * rem;
        dialog
            .bg(theme::palette().surface)
            .border_0()
            .p_6()
            // One without a title has its own.
            .close_button(title.is_some())
            .w((width * rem).min(room.max(px(0.))))
            .when_some(title.clone(), |this, title| {
                let title = widgets::heading(title).text_xl();
                this.title(title.font_weight(FontWeight::BLACK))
            })
            .child(body(window, cx))
            // Enter presses what has the focus and closes nothing.
            .on_ok(|_, _, _| false)
    });
    id.set(Some(opened));
    opened
}
