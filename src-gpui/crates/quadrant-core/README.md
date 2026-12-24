# quadrant-core

`quadrant-core` is the Tauri-independent backend crate for Quadrant.

It contains the reusable backend logic that used to live directly inside the Tauri app:

- the settings with their defaults, and Minecraft path resolution
- modpack discovery and filesystem operations
- mod search, install, update checks, cache management, and identification
- account, sync, share, and settings-sync HTTP logic
- RSS/news fetching
- telemetry payload construction and submission

It does not create windows, show dialogs, register deep links, manage trays, or talk to a webview directly. Those concerns stay in the host application.

## Documentation Map

The API is documented in the code: run `cargo doc -p quadrant-core --no-deps --open` in `src-gpui/`.

Repository-level documentation lives in:

- `docs/quadrant-core.md`
- `docs/quadrant-core-architecture.md`
- `docs/creating-a-quadrant-frontend.md`
- `docs/backend-compatibility.md`

## What This Crate Is For

Use `quadrant-core` when you want to:

- embed Quadrant backend logic inside another Rust host
- build a non-Tauri desktop shell around the same backend
- create a CLI or background worker for Quadrant data and modpack operations
- define a backend service that another frontend can call

## What This Crate Is Not

`quadrant-core` is not a ready-made frontend API server.

Right now it is a Rust library with explicit host integration points. If your frontend is not written in Rust, you still need a transport layer such as:

- FFI bindings
- a local HTTP server
- JSON-RPC over stdio, sockets, or named pipes
- a desktop host process exposing a command bridge

## Module Map

- `config`: where Minecraft's folder is by default
- `settings`: every setting's key, type, default and place in settings sync
- `models`: shared data models used across services
- `events`: typed backend events for progress and frontend refreshes
- `ports`: host-provided abstractions such as settings, secrets, and events
- `modpacks`: local modpack filesystem logic
- `providers`: mod provider integration and mod identification
- `install`: installing a mod, a resource or shader pack, or a whole modpack
- `unknown_mods`: the jars in a modpack that its manifest doesn't name
- `account`: account, sync, share, mod uploads, and settings-sync logic
- `rss`: Quadrant news feed fetching
- `telemetry`: telemetry payload and submission logic

## Host Responsibilities

The host application is responsible for:

- providing `SettingsStore` for persisted config values
- providing `SecretStore` for account tokens and other secrets
- providing `EventSink` if it wants progress and refresh events
- choosing how results are exposed to the UI
- deciding how to schedule background work
- providing shell integrations such as dialogs, notifications, and clipboard if needed

The existing Tauri app does this through `src-tauri/src/tauri_adapter.rs`.

## Key Traits

### `SettingsStore`

Where the values of `config.json` are kept.

Required methods:

- `get_value`
- `entries`
- `edit`, which makes several changes in one write

`get` and `set` are defined on the trait. They take one of the settings declared in `settings`, so a value comes back with its type, or as its default while it is unset.

### `SecretStore`

Secret persistence for things like:

- `accountToken`
- `refreshToken`

### `EventSink`

Receives typed backend events such as:

- `ModProgress`
- `ModpackDownloadProgress`
- `ExportProgress`
- `SettingChanged`
- `ModpackSyncWarning`

## Quick Start

Add the crate as a dependency:

```toml
[dependencies]
quadrant-core = { path = "src-gpui/crates/quadrant-core" }
serde_json = "1"
```

Implement the required ports:

```rust
use quadrant_core::{
    Result,
    events::HostEvent,
    ports::{EventSink, SettingsStore},
    settings::Values,
};
use serde_json::Value;
use std::cell::RefCell;

#[derive(Default)]
struct MemoryStore(RefCell<Values>);

impl SettingsStore for MemoryStore {
    fn get_value(&self, key: &str) -> Result<Option<Value>> {
        Ok(self.0.borrow().get(key).cloned())
    }

    fn entries(&self) -> Result<Values> {
        Ok(self.0.borrow().clone())
    }

    fn edit(&self, change: impl FnOnce(&mut Values)) -> Result<()> {
        change(&mut self.0.borrow_mut());
        Ok(())
    }
}

struct NoopEvents;

impl EventSink for NoopEvents {
    fn publish(&self, _event: HostEvent) {}
}
```

Store the defaults of settings that have no value yet:

```rust
let store = MemoryStore::default();
store.initialize()?;
```

Run core operations:

```rust
use quadrant_core::modpacks;
use std::path::PathBuf;

let mc_folder = PathBuf::from("C:/Users/you/AppData/Roaming/.minecraft");
let modpacks = modpacks::get_modpacks(&mc_folder, false)?;
```

From there, the usual integration order is:

1. Implement `SettingsStore`, `SecretStore`, and `EventSink`.
2. Call `SettingsStore::initialize`.
3. Expose modpack flows.
4. Expose mod search and install flows.
5. Add account, sync, share, RSS, and telemetry surfaces.
6. Translate `HostEvent` into your frontend event system.

## Smoke Example

There is a minimal host example at:

- `examples/smoke.rs`

Run it with:

```powershell
cargo run -p quadrant-core --example smoke -- <mc-folder> list
cargo run -p quadrant-core --example smoke -- <mc-folder> apply <modpack>
cargo run -p quadrant-core --example smoke -- <mc-folder> export <modpack>
```

## Features

- `curseforge`: lets `providers::Provider` ask CurseForge, with the key `ETERNAL_API_TOKEN` holds at compile time

Without this feature, Modrinth paths still work and CurseForge-specific operations return no results or errors depending on the call.

## Current Status

The crate is reusable, but it is still shaped by the existing app contract. In particular:

- some interfaces in `ports` are broader than the currently extracted services need
- frontend/webview transport is still implemented in the Tauri app, not here
- there is no official HTTP or IPC server layer in this crate

## Additional Docs

- [Quadrant Core Overview](../../../docs/quadrant-core.md)
- [Quadrant Core Architecture](../../../docs/quadrant-core-architecture.md)
- [Creating a Quadrant Frontend](../../../docs/creating-a-quadrant-frontend.md)
