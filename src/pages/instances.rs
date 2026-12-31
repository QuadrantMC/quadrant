//! The parts of an entry that are about its game: the tabs of its page with its
//! worlds (`worlds`), how it starts (`game_page`) and what it prints
//! (`log_view`), the dialogs that make an instance (`create`) and choose which
//! one a modpack is played with (`choose`), and the entries of its menu
//! (`menu`). The `options` are on the Settings page too, for what every instance
//! follows.
//!
//! The instances and what is done to them are in [`crate::instances`].

mod choose;
mod create;
pub mod defaults;
mod dialogs;
mod export;
mod game;
mod game_page;
mod log_view;
pub mod menu;
mod options;
mod performance;
mod player;
pub mod prism_import;
#[cfg(test)]
mod tests;
pub mod ui;
mod worlds;

pub use choose::open as choose_worlds;
pub use create::open as create;
pub use game_page::GamePage;
pub use log_view::LogView;
pub use ui::last_played;
pub use worlds::Worlds;
#[cfg(feature = "screenshot")]
pub use {dialogs::delete, export::open as export, options::preview_cards};
