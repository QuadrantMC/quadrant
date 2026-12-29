//! The ⋯ menus of the Apply and Instances pages, which hold what is rarely done
//! with a pack or an instance.

use gpui::{
    App, ElementId, InteractiveElement as _, ParentElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _,
};
use gpui_component::{Icon, menu::PopupMenuItem};

use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    theme::{self, Tone},
    widgets::{self, Button},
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
