//! The parts of an entry that are about its game: the tab of its page with how
//! it starts (`game_page`), whose its worlds are (`whose`), the dialogs that make an instance (`create`) and choose which
//! one a modpack is played with (`choose`), and the entries of its menu
//! (`menu`). The `options` are on the Settings page too, for what every instance
//! follows.
//!
//! The instances and what is done to them are in [`crate::instances`].

mod choose;
mod create;
pub mod defaults;
mod dialogs;
mod game;
mod game_page;
pub mod menu;
mod options;
mod performance;
mod player;
pub mod prism_import;
#[cfg(test)]
mod tests;
pub mod ui;
mod whose;

pub use choose::{is_changing as is_changing_worlds, open as choose_worlds};
pub use create::open as create;
#[cfg(feature = "screenshot")]
pub use dialogs::delete;
pub use dialogs::name;
pub use game_page::GamePage;
#[cfg(feature = "screenshot")]
pub use options::preview_cards;
pub use ui::{last_played, time_played};
pub use whose::Whose;
