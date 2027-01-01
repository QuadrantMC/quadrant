//! The tabs of an entry's page, each a view of its own. The page gives one all
//! the room under its row of tabs, and it scrolls by itself.

#[cfg(feature = "launcher")]
mod dates;
#[cfg(feature = "launcher")]
mod log;
pub mod mods;
pub mod pinned;
#[cfg(all(feature = "launcher", any(test, feature = "screenshot")))]
pub mod samples;
#[cfg(feature = "launcher")]
mod screenshots;
#[cfg(feature = "launcher")]
mod server_fields;
#[cfg(all(feature = "launcher", test))]
mod tests;
#[cfg(feature = "launcher")]
mod ui;
#[cfg(feature = "launcher")]
mod worlds;

#[cfg(feature = "launcher")]
pub use {
    log::LogTab, screenshots::Screenshots, server_fields::ServerFields, ui::name, worlds::Worlds,
};
