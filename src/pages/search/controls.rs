//! The controls of the filters sidebar and the pager.

use gpui::{
    App, Context, Div, ElementId, FocusHandle, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement as _, Styled, Window,
    accesskit::Role, div, prelude::FluentBuilder as _, px, rems, rgb,
};
use gpui_component::{Icon, h_flex};

use crate::{
    assets::MdIcon,
    i18n::t,
    motion::{self, Ride},
    theme::{self, Colors, Tone, mix},
    widgets::{self, Button, Glow},
};

/// An option is blue-600 when it is `picked` and slate-700 otherwise.
fn option_colors(picked: bool) -> Colors {
    if picked {
        return Tone::Primary.colors();
    }
    Colors {
        label: theme::palette().text_badge,
        ..Tone::Control.colors()
    }
}

/// Those of an option while the tile of the picked one rides, which covers
/// `share` of it. Only its label and what the pointer adds are its own then.
fn option_colors_under(share: f32) -> Colors {
    let (plain, picked) = (option_colors(false), option_colors(true));
    // What the pointer adds makes way for the edge of the tile.
    let hover = match 2. * share - 1. {
        over if over > 0. => picked.hover.alpha(picked.hover.a * over),
        over => plain.hover.alpha(plain.hover.a * -over),
    };
    Colors {
        fill: hover.alpha(0.),
        hover,
        label: mix(plain.label, picked.label, share),
        hover_label: mix(plain.hover_label, picked.hover_label, share),
    }
}

/// The options in a row, of which one is picked. `each` makes the one at an
/// index, in the colors it gets. The tile of the picked one rides to the next.
pub fn option_row<E: Styled + IntoElement>(
    ride: &Ride,
    picked: Option<usize>,
    count: usize,
    each: impl Fn(usize, Colors, bool) -> E,
    window: &Window,
    cx: &App,
) -> Div {
    let riding = ride.frame(picked, count, window, cx);
    let pill = |picked: bool| {
        let fill = option_colors(picked).fill;
        let pill = div().rounded(theme::radius_pill()).bg(fill);
        theme::raise(pill, fill, 0.)
    };
    let options = (0..count).map(|index| match riding.moves() {
        // As high over its lower edge as on a raised button.
        true => {
            each(index, option_colors_under(riding.share(index)), false).pb(px(theme::lip_height()))
        }
        false => each(index, option_colors(picked == Some(index)), true),
    });
    let options: Vec<_> = options.collect();
    div()
        .relative()
        .children(riding.places(|| pill(false)))
        .children(riding.tile(pill(true)))
        .child(ride.over(h_flex().flex_wrap().gap_2()).children(options))
}

/// An `h-8` option on `button`.
fn option<E: Styled + ParentElement>(
    button: E,
    label: impl Into<SharedString>,
    icon: Option<MdIcon>,
) -> E {
    button.h_8().px_3().font_weight(FontWeight::BOLD).child(
        h_flex()
            .gap_1p5()
            .text_size(rems(13. / theme::FONT_SIZE))
            .when_some(icon, |this, icon| this.child(Icon::new(icon).size_4()))
            .child(label.into()),
    )
}

/// An option as a plain element, for Search's many filter options and its
/// pager, drawn on every frame of the page. A `disabled` one neither lights up
/// nor presses; give it no click.
pub fn option_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<MdIcon>,
    picked: bool,
    disabled: bool,
) -> Glow {
    let button = widgets::filled_light(id, option_colors(picked), disabled);
    option(button, label, icon)
}

/// An [`option_chip`] of an [`option_row`], in the colors that it gets there.
pub fn option_in(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    icon: Option<MdIcon>,
    colors: Colors,
    raised: bool,
) -> Glow {
    let button = widgets::filled_light(id, colors, false);
    option(if raised { button } else { button.flat() }, label, icon)
}

/// A source toggle: a brand dot and the provider's name, outlined blue
/// while it is searched and dashed when something rules it out.
pub fn source_toggle(
    id: impl Into<ElementId>,
    label: &'static str,
    dot: u32,
    active: bool,
    disabled: bool,
) -> Stateful<Div> {
    let base = div()
        .id(id)
        .flex_1()
        .min_w_0()
        .min_h(rems(2.625))
        .px_2()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .rounded(theme::radius_pill())
        .text_size(rems(13.5 / theme::FONT_SIZE))
        .font_weight(FontWeight::EXTRA_BOLD);
    let p = theme::palette();
    let styled = if disabled {
        base.bg(p.surface)
            .border_1()
            .border_dashed()
            .border_color(p.control)
            .text_color(p.text_disabled)
    } else if active {
        base.bg(p.control)
            .border_2()
            .border_color(p.primary)
            .cursor_pointer()
    } else {
        base.bg(p.surface)
            .border_2()
            .border_color(gpui::transparent_black())
            .text_color(p.text_subtle)
            .cursor_pointer()
    };
    styled
        .child(div().size_2p5().flex_none().rounded_full().bg(rgb(dot)))
        .child(label)
}

/// A filter section's heading.
pub fn filter_label(label: impl Into<SharedString>) -> impl IntoElement {
    div()
        .mb_2p5()
        .text_size(rems(13. / theme::FONT_SIZE))
        .font_weight(FontWeight::EXTRA_BOLD)
        .text_color(theme::palette().text_muted)
        .child(label.into())
}

/// A filter checkbox: a `rounded-[7px]` square, filled blue with a check
/// when picked.
pub fn filter_checkbox(id: impl Into<ElementId>, picked: bool, disabled: bool) -> impl IntoElement {
    let p = theme::palette();
    let square = div()
        .flex_none()
        .size_5()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(7. * theme::look().corners))
        .border_1();
    let picked = f32::from(picked && !disabled);
    motion::gliding(square, id, picked, move |square, picked| {
        let border = if disabled { p.control } else { p.text_subtle };
        let square = square.border_color(mix(border, p.primary, picked));
        if picked <= 0. {
            return square;
        }
        square
            .bg(p.primary.alpha(p.primary.a * picked.min(1.)))
            .children(widgets::tick(picked, rems(0.75), p.on_primary))
    })
}

/// An on/off switch: a white knob on slate-700, or on blue-600 when on.
pub fn filter_switch(id: impl Into<ElementId>, on: bool) -> impl IntoElement {
    let p = theme::palette();
    let track = div()
        .flex_none()
        .w(rems(2.625))
        .h_6()
        .p_0p5()
        .rounded(theme::radius_pill());
    motion::gliding(track, id, f32::from(on), move |track, on| {
        // The knob stays in its track however far a theme bounces.
        let on = on.clamp(0., 1.);
        let knob = div()
            .size_5()
            .rounded(theme::radius_pill())
            .bg(rgb(0xffffff));
        let track = track.bg(mix(p.control, p.primary, on));
        if on == 1. {
            // At the very end, which rounding could put a pixel off.
            track.flex().justify_end().child(knob)
        } else {
            track.child(knob.ml(rems(1.125 * on)))
        }
    })
}

/// The tabs of a page, of which `open` is the one that is open. Each comes with
/// what the tests and the locales call it and what keeps its focus. They look as
/// [`option_chip`] does, and the keyboard reaches them.
pub fn tab_row<'a, V: 'static, T: Copy + PartialEq + 'static>(
    tabs: impl IntoIterator<Item = (T, (&'static str, &'static str), &'a FocusHandle)>,
    open: T,
    show: fn(&mut V, T, &mut Window, &mut Context<V>),
    ride: &Ride,
    window: &Window,
    cx: &mut Context<V>,
) -> Stateful<Div> {
    let tabs: Vec<_> = tabs.into_iter().collect();
    let picked = tabs.iter().position(|(tab, ..)| *tab == open);
    let each = |index: usize, colors: Colors, raised: bool| {
        let (tab, (name, label), focus) = tabs[index];
        let button = match raised {
            true => widgets::filled(name, colors, cx),
            false => widgets::colored(name, colors, cx),
        };
        option(button.tab(picked == Some(index)), t(label), None)
            .keep_focus(focus)
            .debug_selector(move || name.into())
            .on_click(cx.listener(move |view, _, window, cx| show(view, tab, window, cx)))
    };
    option_row(ride, picked, tabs.len(), each, window, cx)
        .id("tabs")
        .role(Role::TabList)
        .ml_2()
        .mr_4()
}

/// A round pager button for the first and last page.
pub fn page_icon_button(id: &'static str, icon: MdIcon, cx: &App) -> Button {
    option(
        widgets::filled(id, option_colors(false), cx),
        "",
        Some(icon),
    )
    .size_9()
    .px_0()
}

/// A pager pill for the previous and next page.
pub fn page_button(id: &'static str, label: SharedString, disabled: bool) -> Glow {
    option_chip(id, label, None, false, disabled).h_9().px_4()
}

/// How many filters are on, in a small blue badge.
pub fn count_badge(count: usize) -> impl IntoElement {
    div()
        .min_w(rems(1.375))
        .h(rems(1.375))
        .px(rems(0.4375))
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::radius_pill())
        .bg(theme::palette().primary)
        .text_color(theme::palette().on_primary)
        .text_xs()
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(count.to_string())
}
