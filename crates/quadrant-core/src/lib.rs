//! `quadrant-core` is Quadrant's backend crate, whatever the frontend.
//!
//! It contains the reusable backend and domain logic that can be embedded by
//! a desktop shell, a CLI, or a service process. The crate intentionally does
//! not own window management, tray behavior, dialogs, or frontend transport.
//! Those concerns remain in the host application.
//!
//! # Module Overview
//!
//! From the bottom up: a module uses only modules that come before it here.
//! `tests/layers.rs` fails when two come to depend on each other.
//!
//! The computer and the network, whatever they are used for:
//!
//! - [`config`]: where Minecraft's folder is by default
//! - [`error`]: stable error codes a host translates for the user
//! - [`fs`]: locking, writing, hashing and naming files
//! - [`give_up`]: telling work that nobody waits for it any more
//! - [`language`]: the language Quadrant speaks
//! - [`proxy`]: the proxy that requests go out through
//! - [`http`]: the HTTP clients and the address of the Quadrant API
//! - [`cache`]: the downloads kept for the next install of the same file
//! - [`archive`]: zip archives that nobody vouches for, read, unpacked and written
//!
//! What the rest and its hosts talk to each other with:
//!
//! - [`models`]: shared serialization-friendly types
//! - [`events`]: typed backend event payloads
//! - [`settings`]: every setting's key, type, default and place in settings sync
//! - [`ports`]: host-provided interfaces such as settings, secrets, and events
//! - [`links`]: what the links Quadrant answers ask for
//! - [`entries`]: the order, the groups and the icons in the list of modpacks
//!
//! What is on disk, and what is on the web:
//!
//! - [`on_off`]: files that are turned off by their name, and where a file is now
//! - [`rules`]: which updates of a mod or pack the user wants to be offered
//! - [`identify`]: what a file is that somebody picked or dropped
//! - [`pack_dir`]: one modpack's folder, manifest and sync metadata on disk,
//!   with what it was before each change
//! - [`recently_deleted`]: what was deleted, kept for 30 days to be put back
//! - [`game_dir`]: a folder Minecraft runs from and what applying a modpack puts there
//! - [`prism`]: Prism Launcher instance discovery and modpack application
//! - `placing`: putting a file somewhere without losing one that is there
//! - [`providers`]: what Modrinth and CurseForge know about mods and jars
//! - [`search`]: which providers a search asks and how their results are ordered
//! - [`rss`]: Quadrant news feed fetching
//!
//! What a user does with them:
//!
//! - [`twins`]: a mod that both providers have, and which one the user prefers
//! - [`favorites`]: the mods and packs the user likes
//! - [`install_defaults`]: the modpack, game version and loader a mod is installed for
//! - [`modpacks`]: listing, applying, editing and exporting the local modpacks, and
//!   going back in their history
//! - [`pack_file`]: modpacks as one file, from Modrinth, CurseForge or Quadrant
//! - [`export_parts`]: what of a game's folder can be in an export, and what never is
//! - [`pack_export`]: a modpack as a file for Modrinth's and CurseForge's launchers
//! - [`missing_files`]: what an imported modpack needs and only the player can get
//! - [`install`]: installing a mod, a resource or shader pack, or a whole modpack, and
//!   moving one to another version
//! - [`compare`]: what another modpack has that one doesn't, wherever it is
//! - [`loose`]: whose a pack is that no manifest lists, and its newer files
//! - [`content`]: installed resource packs and shader packs per game directory
//! - [`local_files`]: adding files from this computer to a modpack or a game
//! - [`unknown_mods`]: the files in a modpack that its manifest doesn't name
//! - [`account`]: account, sync, share, mod uploads, and settings-sync logic
//! - `launcher`: with the feature of that name, instances and what they need to start
//! - [`telemetry`]: telemetry payload construction and submission
//!
//! # Host Responsibilities
//!
//! A host embedding `quadrant-core` typically provides:
//!
//! - a [`ports::SettingsStore`] for persisted config values
//! - a [`ports::SecretStore`] for tokens and other secrets
//! - a [`ports::EventSink`] for progress and refresh events
//! - transport that exposes backend operations to a UI or caller
//! - optional shell integrations such as notifications, dialogs, or clipboard
//!
//! # Quick Start
//!
//! ```no_run
//! use quadrant_core::{
//!     Result,
//!     events::HostEvent,
//!     ports::{EventSink, SettingsStore},
//!     settings::{self, Values},
//! };
//! use serde_json::Value;
//! use std::cell::RefCell;
//!
//! #[derive(Default)]
//! struct MemoryStore(RefCell<Values>);
//!
//! impl SettingsStore for MemoryStore {
//!     fn get_value(&self, key: &str) -> Result<Option<Value>> {
//!         Ok(self.0.borrow().get(key).cloned())
//!     }
//!
//!     fn entries(&self) -> Result<Values> {
//!         Ok(self.0.borrow().clone())
//!     }
//!
//!     fn edit(&self, change: impl FnOnce(&mut Values)) -> Result<()> {
//!         change(&mut self.0.borrow_mut());
//!         Ok(())
//!     }
//! }
//!
//! struct NoopEvents;
//!
//! impl EventSink for NoopEvents {
//!     fn publish(&self, _event: HostEvent) {}
//! }
//!
//! let store = MemoryStore::default();
//! let _events = NoopEvents;
//! store.initialize()?;
//! assert!(store.get(&settings::MODRINTH)?);
//! # Ok::<(), quadrant_core::Error>(())
//! ```
//!
//! See the repository docs for a fuller guide:
//!
//! - `docs/quadrant-core.md`
//! - `docs/quadrant-core-architecture.md`
//! - `docs/creating-a-quadrant-frontend.md`
// Tests hold a plain mutex across awaits to keep the environment to
// themselves; each runs on a runtime of its own.
#![cfg_attr(
    test,
    allow(clippy::await_holding_lock, clippy::cloned_ref_to_slice_refs)
)]

pub mod account;
pub mod archive;
pub mod cache;
pub mod compare;
pub mod config;
pub mod content;
pub mod download;
pub mod entries;
pub mod error;
pub mod events;
pub mod export_parts;
pub mod favorites;
pub mod fs;
pub mod game_dir;
pub mod give_up;
pub mod http;
pub mod identify;
pub mod install;
pub mod install_defaults;
mod jar;
pub mod language;
#[cfg(feature = "launcher")]
pub mod launcher;
pub mod links;
pub mod local_files;
pub mod loose;
pub mod missing_files;
pub mod models;
pub mod modpacks;
pub mod on_off;
pub mod pack_dir;
pub mod pack_export;
pub mod pack_file;
mod placing;
pub mod ports;
pub mod prism;
pub mod providers;
pub mod proxy;
pub mod recently_deleted;
pub mod rss;
pub mod rules;
pub mod search;
pub mod settings;
pub mod telemetry;
#[cfg(test)]
mod test_support;
pub mod twins;
pub mod unknown_mods;

pub use anyhow::{Error, Result};
