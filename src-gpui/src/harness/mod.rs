//! The modes that drive the app's own window instead of a user: pictures of
//! every page (`--screenshot`) and frame times (`--perf`). Neither is in a
//! release build.

#[cfg(feature = "perf")]
pub mod perf;
#[cfg(feature = "screenshot")]
pub mod screenshot;
mod stage;
