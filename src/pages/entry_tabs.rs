//! The tabs of an entry's page, each a view of its own. The page gives one all
//! the room under its row of tabs, and it scrolls by itself.

#[cfg(feature = "launcher")]
mod dates;
pub mod mods;
#[cfg(all(feature = "launcher", any(test, feature = "screenshot")))]
pub mod samples;
#[cfg(feature = "launcher")]
mod screenshots;
#[cfg(all(feature = "launcher", test))]
mod tests;
#[cfg(feature = "launcher")]
mod ui;
#[cfg(feature = "launcher")]
mod worlds;

#[cfg(feature = "launcher")]
#[cfg_attr(not(feature = "screenshot"), expect(unused_imports))]
pub use {screenshots::Screenshots, worlds::Worlds};
