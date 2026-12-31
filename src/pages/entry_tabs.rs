//! The tabs of the page of a game that are views of their own. That page makes
//! one with the instance it is about and gives it all the room under its row of
//! tabs: each scrolls by itself.

mod dates;
#[cfg(any(test, feature = "screenshot"))]
pub mod samples;
mod screenshots;
#[cfg(test)]
mod tests;
mod ui;
mod worlds;

#[cfg_attr(not(feature = "screenshot"), expect(unused_imports))]
pub use {screenshots::Screenshots, worlds::Worlds};
