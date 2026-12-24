# Quadrant Core Architecture

## Purpose

`quadrant-core` is the backend library for Quadrant. It is designed to hold reusable backend logic while the host application owns:

- transport
- UI
- desktop integrations
- runtime orchestration

The current Tauri app is one host implementation. The same crate can be embedded by another Rust desktop shell, a CLI, or a future service process.

For the higher-level docs index, see:

- [quadrant-core.md](./quadrant-core.md)

## Layering

The intended layering is:

1. `quadrant-core`
   Contains domain models, filesystem logic, HTTP logic, cache logic, sync/share logic, and typed events.
2. Host adapter
   Implements persistence, secrets, events, and shell/platform features.
3. Frontend transport
   Exposes host operations to a UI through commands, IPC, HTTP, or FFI.
4. Frontend
   Calls transport APIs and renders the UI.

## Core Modules

The modules form layers of their own, from the bottom up. Each uses only the ones before it:

1. Files, HTTP, the download cache and error codes, whatever they are used for.
2. The shared types, the events, the settings and the ports a host implements.
3. What is on disk (a modpack's folder, a game directory, Prism's instances, installed packs) and what the mod providers know.
4. What a user does with them: modpacks, installing, unknown mods, the account.

The top of `src-gpui/crates/quadrant-core/src/lib.rs` lists every module in this order, and each module's own documentation says what is in it. `tests/layers.rs` in the crate fails when two modules come to depend on each other, or when a file grows past 450 lines without its tests.

## Host Boundary

The host must provide:

### Persistent settings

Needed for:

- config defaults
- provider preferences
- telemetry flags
- Minecraft folder path
- settings sync state

### Secrets

Needed for:

- account token
- refresh token

### Event transport

Needed for:

- download progress
- install progress
- export progress
- refresh notifications
- login refresh triggers

## Service Shape

The crate is organized by capability rather than by frontend command surface.

In practice, most hosts expose these capabilities as a backend service layer:

- settings/config bootstrap
- modpack management
- mod catalog and install operations
- account and cloud operations
- content/news fetching
- telemetry submission

That service layer is where the host should:

- translate transport payloads into Rust types
- map host errors into frontend-safe responses
- perform authorization and shell-specific checks
- convert `HostEvent` into frontend event names

The current Tauri app follows this shape through thin wrapper commands and the adapter in [src-tauri/src/tauri_adapter.rs](Q:/quadrant/src-tauri/src/tauri_adapter.rs).

## What Still Belongs Outside Core

Even after extraction, these are host concerns:

- window management
- tray behavior
- updater lifecycle
- deep-link registration
- clipboard writes
- native dialogs
- native notifications
- process lifecycle
- frontend command transport

## Current Host: Tauri

The current Tauri host provides the adapter implementation in:

- [src-tauri/src/tauri_adapter.rs](Q:/quadrant/src-tauri/src/tauri_adapter.rs)

That file maps Tauri store, keyring, event emission, notifications, dialogs, and runtime state into the `quadrant-core` traits.

## Stability Rules

The extracted backend still preserves the current app contract documented in:

- [backend-compatibility.md](./backend-compatibility.md)

The practical meaning is:

- frontend command names remain unchanged
- event names remain unchanged
- config keys remain unchanged
- on-disk modpack layout remains unchanged

## Recommended Future Shape

If a non-Tauri frontend is added, the cleanest structure is:

1. Keep `quadrant-core` as the domain/backend library.
2. Add a host process that implements the ports.
3. Add a transport layer that exposes stable frontend operations.
4. Make the frontend depend only on that transport layer, not directly on Tauri APIs.

## Deployment Models

### In-process desktop host

This is the lowest-friction option. The host and backend run in the same process, and the frontend communicates with host commands directly.

### Out-of-process local backend

This is the cleanest option for a non-Rust frontend. A local service embeds `quadrant-core`, and the frontend talks to it over HTTP, JSON-RPC, or another IPC mechanism.

### Shared backend across multiple shells

If Quadrant later needs multiple frontends, `quadrant-core` should remain the shared source of truth while each shell keeps only transport and platform-specific behavior.
