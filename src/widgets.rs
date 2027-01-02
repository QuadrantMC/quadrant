//! The app's own widgets, drawn from `theme`'s tokens. One that belongs to some
//! page is with that page.
//!
//! What to know before using gpui-component's, checked with 1.1.0:
//!
//! - A `ButtonCustomVariant` paints its resting color at 20% strength. Build
//!   buttons through this module, which sets the background itself.
//! - `Button::icon` draws the icon in the button's size, whatever size the icon
//!   has. For another size, add the `Icon` as a child.
//! - A `Button` sets its label's text size from its `Size`, overriding a text
//!   size on the button itself. Set the size on the child you pass in.
//! - `Input` and `Select` draw their own border and background unless
//!   `.appearance(false)`.
//! - Its `push_notification` draws its own toast; use `snackbar::show`.

mod badge;
mod button;
mod empty;
mod heading;
#[cfg(feature = "launcher")]
mod log_text;
mod menu;
mod notice;
mod panel;
mod picker;
mod progress;
mod toggle;

pub use badge::{badge, synced_badge};
#[cfg(feature = "launcher")]
pub use button::block_button;
pub use button::{
    Button, Glow, Round, cancel_button, clear_search, colored, dialog_button, disabled_when,
    filled, filled_light, glow, panel_button, pill_button, round_button, search_button,
    small_pill_button, wide_button,
};
pub use empty::empty_state;
pub use heading::heading;
#[cfg(feature = "launcher")]
pub use log_text::LogText;
pub use notice::{
    Inside, Joins, failed_state, hint, note, note_of_names, note_with, panel_slice, strip,
    strip_above, strip_below, try_again,
};
pub use panel::{fold_arrow, panel};
pub use picker::{Choice, Picker};
pub use progress::{circular_progress, progress_bar, spinner};
pub use toggle::{checkbox, radio, radio_row, setting_switch, small_switch, tick, tick_row};
