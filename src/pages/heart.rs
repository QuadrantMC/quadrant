//! The heart on a mod or a pack, which makes it a favorite.

use std::sync::Arc;

use gpui::{App, ElementId, InteractiveElement as _, ParentElement as _, Styled as _};
use gpui_component::Icon;
use quadrant_core::providers::Project;

use crate::{
    assets::MdIcon,
    favorites::FavoriteStore,
    i18n::t,
    theme::{self, Colors, Tone},
    widgets::{self, Button},
};

/// `button` with the heart of what `records` are, one for each provider it is
/// known from. None for a file of the user's own, which no provider has.
/// Whoever shows it [follows](FavoriteStore::follow) the favorites.
pub fn heart(button: Button, records: Vec<Arc<Project>>, cx: &mut App) -> Option<Button> {
    let id = records
        .iter()
        .find(|it| it.source.site().is_some())?
        .id
        .clone();
    let is_favorite = FavoriteStore::global(cx).read(cx).has(records.iter());
    let icon = match is_favorite {
        true => Icon::new(MdIcon::Favorite).text_color(theme::palette().text_danger),
        false => Icon::new(MdIcon::FavoriteBorder),
    };
    let label = t(match is_favorite {
        true => "favoriteRemove",
        false => "favoriteAdd",
    });
    let button = button
        .debug_selector(move || format!("heart-{id}"))
        .child(icon.size_5())
        .accessibility_label(label.clone())
        .tooltip(label)
        .on_click(move |_, _, cx| FavoriteStore::toggle(&records, cx));
    Some(button)
}

/// [`heart`] in a row, where it stands back.
pub fn in_row(id: ElementId, records: Vec<Arc<Project>>, cx: &mut App) -> Option<Button> {
    let p = theme::palette();
    let colors = Colors {
        hover_label: p.text,
        ..Colors::new(p.card, p.control, p.text_muted)
    };
    let button = widgets::colored(id, colors, cx);
    heart(button.flex_none().size_8().p_0(), records, cx)
}

/// [`heart`] as large as it is beside the name on the page of a mod or a pack.
pub fn beside_name(records: Vec<Arc<Project>>, cx: &mut App) -> Option<Button> {
    let button = widgets::filled("heart", Tone::Control, cx);
    heart(button.flex_none().size_10(), records, cx)
}
