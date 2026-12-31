//! The parts of an entry that are about its game: the page of an instance
//! (`details`), the dialogs that make one (`create`) and choose which one a
//! modpack is played with (`choose`), and the entries of its menu (`menu`). How
//! it starts is in the `options`, which the Settings page has too, for what every
//! instance follows.
//!
//! The instances and what is done to them are in [`crate::instances`].

mod choose;
mod create;
pub mod defaults;
mod details;
mod dialogs;
mod export;
mod game;
mod log_view;
pub mod menu;
mod options;
pub mod prism_import;
#[cfg(test)]
mod tests;
mod ui;

pub use choose::open as choose_worlds;
pub use create::open as create;
#[cfg(any(test, feature = "screenshot"))]
pub use details::Tab;
pub use details::{Back, Details};
pub use ui::last_played;
#[cfg(feature = "screenshot")]
pub use {dialogs::delete, export::open as export};
