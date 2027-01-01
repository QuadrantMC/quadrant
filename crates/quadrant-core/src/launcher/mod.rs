//! Playing Minecraft: instances, and everything one needs to start.
//!
//! An [`instance`] is a game folder of its own with a Minecraft version, a
//! loader and its [`options`]. What the versions need is [`shared`] by all
//! instances: [`install`] gets a version's files and [`java`] its Java. Both
//! look at what is there first, so they are also what every start of the game
//! goes through, and without missing files they need no network.
//!
//! Version files, lists, archives and `instance.json` are untrusted: a path in
//! one has to pass [`paths`], an address [`sources`], and a file its hash.
//!
//! To cancel something, drop its future.

pub mod assets;
pub mod broken_mod;
pub mod command;
pub mod crash;
pub mod destinations;
pub mod files;
pub mod graphics;
pub mod graphics_cards;
pub mod install;
pub mod instance;
pub mod java;
pub mod lan;
pub mod library;
pub mod loaders;
pub mod log_config;
pub mod logs;
pub mod manifest;
pub mod natives;
pub(crate) mod nbt;
pub mod options;
mod paths;
pub mod places;
pub mod platform;
mod png;
pub mod recording;
pub mod repair;
pub mod rules;
pub mod screenshots;
pub mod server_pack;
pub mod servers;
pub mod share;
pub mod shared;
pub mod sources;
pub mod to_prism;
pub mod version;
pub mod worlds;
