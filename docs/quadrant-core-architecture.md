# Quadrant Core Architecture

## Purpose

`quadrant-core` is the backend library for Quadrant. It is designed to hold reusable backend logic while the host application owns:

- transport
- UI
- desktop integrations
- runtime orchestration

Its host is `quadrant-host`, which the app (`src/`) and the `quadrantmc` command share. Another program can use that crate too, or implement a host of its own.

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

The top of `crates/quadrant-core/src/lib.rs` lists every module in this order, and each module's own documentation says what is in it. `tests/layers.rs` in the crate fails when two modules come to depend on each other, or when a file grows past 450 lines without its tests.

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

`QuadrantHost` is that service layer. The app and the CLI call it directly and need no transport, because they are written in Rust too.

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

## The Host: quadrant-host

[quadrant-host](../crates/quadrant-host/src/lib.rs) implements the ports of `quadrant-core`:

- settings in [config_store.rs](../crates/quadrant-host/src/config_store.rs), which keeps `config.json`
- secrets in [keyring.rs](../crates/quadrant-host/src/keyring.rs), which uses the system's keyring
- events in [events.rs](../crates/quadrant-host/src/events.rs), which hands them to every subscriber

It also runs the background work of a signed-in account, and keeps its Minecraft session in [minecraft.rs](../crates/quadrant-host/src/minecraft.rs). Windows, the tray, dialogs and native notifications belong to the program that embeds it.

## Stability Rules

Installed apps, synced settings and modpacks on disk depend on these, so they stay as they are:

- `config.json` and its keys
- the keyring service `dev.mrquantumoff.mcmodpackmanager` with its keys `accountToken`, `refreshToken`, `minecraftDataKey` and `minecraftPlayer`
- what a guest gets from the host of a world, described in [pack.rs](../crates/quadrant-host/src/play_together/pack.rs)
- the envelope that a Minecraft password locks the saved sign-in in, described in [envelope.rs](../crates/quadrant-core/src/account/minecraft/envelope.rs)
- the modpack layout in the Minecraft folder: `modpacks/<name>/modConfigV2.json` (`modConfig.json` in a pack last saved by an old version), `modpacks/<name>/quadrantSync.json` and the applied `mods` link or folder

`quadrantSync.json` holds `last_synced` in seconds. It may also hold `modpack_id`, and `contents`, a digest of what the modpack held when it was synced. A file without `contents` reads as unchanged since.

`modpacks/<name>/.quadrantMissing.json` is there while an imported modpack still needs files that only the player can download. It names them with their pages, sizes and hashes. Nothing is lost without it but the reminder.

`modpacks/<name>/.quadrantHistory/` has what the modpack was before its latest changes. Deleting it loses only the way back.

Live modpack sync comes through `/api/v3/account/notifications/get` and `/api/v3/account/notifications/ws`, with `modpack_sync=true`. `/account/info/get` is a profile endpoint and carries none of it.

## Recommended Future Shape

If a frontend that isn't written in Rust is added, the cleanest structure is:

1. Keep `quadrant-core` as the domain/backend library.
2. Embed `quadrant-host` in a host process.
3. Add a transport layer that exposes stable frontend operations.
4. Make the frontend depend only on that transport layer.

## Deployment Models

### In-process desktop host

This is the lowest-friction option. The host and backend run in the same process, and the frontend communicates with host commands directly.

### Out-of-process local backend

This is the cleanest option for a non-Rust frontend. A local service embeds `quadrant-core`, and the frontend talks to it over HTTP, JSON-RPC, or another IPC mechanism.

### Shared backend across multiple shells

If Quadrant later needs multiple frontends, `quadrant-core` should remain the shared source of truth while each shell keeps only transport and platform-specific behavior.
