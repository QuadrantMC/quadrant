//! How a person is drawn wherever friends are listed.

use std::cell::RefCell;

use gpui::{
    AnyElement, App, Div, FontWeight, Global, IntoElement, ParentElement as _, SharedString,
    Styled as _, div, rems,
};
use gpui_component::{Icon, h_flex, v_flex};
use quadrant_core::models::Person;

use crate::{
    assets::MdIcon,
    i18n::{t_count, t_with},
    pages::muted,
    prefs::Prefs,
    theme,
};

/// Everybody in the order they were first named in streamer mode, which numbers
/// them by it. So a number stays somebody's, on every page.
#[derive(Default)]
struct Met(RefCell<Vec<String>>);

impl Global for Met {}

pub fn install(cx: &mut App) {
    cx.set_global(Met::default());
}

/// What `person` is called on screen.
pub fn name(person: &Person, cx: &App) -> SharedString {
    if !Prefs::global(cx).streamer_mode {
        let name = match person.display_name.trim() {
            "" => &person.username,
            name => name,
        };
        return name.to_string().into();
    }
    let mut met = cx.global::<Met>().0.borrow_mut();
    let place = met.iter().position(|known| *known == person.username);
    let place = place.unwrap_or_else(|| {
        met.push(person.username.clone());
        met.len() - 1
    });
    t_with("hiddenPerson", &[("number", &(place + 1).to_string())])
}

/// What they are found by, where that says more than the name.
pub fn username(person: &Person, cx: &App) -> Option<SharedString> {
    let is_told = Prefs::global(cx).streamer_mode || name(person, cx) == *person.username;
    (!is_told).then(|| person.username.clone().into())
}

fn picture(person: &Person, cx: &App) -> Div {
    let letter = name(person, cx).chars().next();
    match letter.filter(|_| !Prefs::global(cx).streamer_mode) {
        Some(letter) => tile().child(letter.to_uppercase().to_string()),
        None => tile().child(Icon::new(MdIcon::Person).size_6()),
    }
}

/// What a row's picture stands on.
fn tile() -> Div {
    let p = theme::palette();
    div()
        .flex_none()
        .size(rems(2.75))
        .flex()
        .items_center()
        .justify_center()
        .rounded(theme::radius_tile())
        .bg(p.surface)
        .text_color(p.text_muted)
        .text_lg()
        .font_weight(FontWeight::EXTRA_BOLD)
}

/// `person` with a line below the name and `buttons` at the end, which move
/// below where both don't fit.
pub fn row(
    person: &Person,
    line: Option<AnyElement>,
    buttons: impl IntoIterator<Item = AnyElement>,
    cx: &App,
) -> Div {
    entry(picture(person, cx), name(person, cx), line, buttons)
}

/// [`row`] for a world.
#[cfg(feature = "launcher")]
pub fn world_row(name: &str, line: AnyElement, button: AnyElement) -> Div {
    let picture = tile().child(Icon::new(MdIcon::Public).size_6());
    entry(picture, name.to_string().into(), Some(line), [button])
}

fn entry(
    picture: Div,
    name: SharedString,
    line: Option<AnyElement>,
    buttons: impl IntoIterator<Item = AnyElement>,
) -> Div {
    let who = v_flex()
        .flex_1()
        .min_w(rems(9.))
        .child(div().truncate().font_weight(FontWeight::BOLD).child(name))
        .children(line);
    h_flex()
        .w_full()
        .flex_wrap()
        .p_3()
        .gap_3()
        .rounded(theme::radius_card())
        .bg(theme::palette().card)
        .child(picture)
        .child(who)
        .child(h_flex().gap_2().children(buttons))
}

/// A muted line for [`row`].
pub fn line(text: impl Into<SharedString>) -> AnyElement {
    muted(text.into()).into_any_element()
}

/// [`line`] behind a green dot, for what goes on now.
pub fn live_line(text: impl Into<SharedString>) -> AnyElement {
    h_flex()
        .gap_2()
        .child(
            div()
                .flex_none()
                .size_2()
                .rounded_full()
                .bg(theme::palette().positive),
        )
        .child(muted(text.into()).min_w_0())
        .into_any_element()
}

/// "Fabric · 1.21.1 · 12 mods" of a world.
pub fn world_facts(loader: &str, minecraft_version: &str, mods: u32) -> String {
    let mut facts = vec![loader.to_string(), minecraft_version.to_string()];
    if mods > 0 {
        facts.push(t_count("packMods", mods as usize, &[]).to_string());
    }
    facts.join(" · ")
}
