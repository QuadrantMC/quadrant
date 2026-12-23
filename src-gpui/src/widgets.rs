//! The app's own widgets, drawn from `theme`'s tokens after the desktop app's
//! components. One that belongs to some page is with that page.

mod badge;
mod button;
mod panel;
mod picker;
mod progress;
mod toggle;

pub use badge::{badge, synced_badge, title_pill};
pub use button::{
    Round, block_button, cancel_button, filled, filled_light, panel_button, pill_button,
    rail_button, resting_light, round_button, search_button, small_pill_button, wide_button,
};
pub use panel::{fold_arrow, panel, warning_box, warning_note};
pub use picker::{Choice, Picker};
pub use progress::{circular_progress, progress_bar, spinner};
pub use toggle::{checkbox, setting_switch};
