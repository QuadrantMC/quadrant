# AGENTS.md

> Quadrant — a desktop app to manage Minecraft mods and modpacks.
> `CLAUDE.md` is a symlink to this file. Keep both audiences (Claude + humans) in mind when editing.

## Two apps, one of them frozen

- **`src-gpui/` is Quadrant.** Every release and store package ships it, and it is the reference for behaviour and looks. Read `src-gpui/AGENTS.md` before you work there.
- **`src/` and `src-tauri/` are the retired Tauri app, and they are frozen.** They take only what a change to a shared crate forces: the smallest edit that keeps them compiling and behaving as they do. They get no features, no cleanup and no copy of what `src-gpui/` gains, and the JSON their commands and events exchange stays the same. What only they need, such as a compatibility layer, goes into `src-tauri/`. `src-gpui/scripts/remove-tauri.sh` deletes them after the first stable release of the GPUI app, and its header lists what goes with them.

## Repository layout

```
src-gpui/                The app: a Cargo workspace with its own AGENTS.md
  crates/                The shared Rust crates (see below)
  packaging/             Flathub, AUR, Microsoft Store and installer files
src/                     Frozen: the Tauri app's React renderer
src-tauri/               Frozen: the Tauri shell, #[tauri::command]s that delegate into the crates
scripts/                 Frozen: builds the Tauri app's quadrantmc sidecar
Screenshots/, public/    Pictures and logos that released versions, the API and the websites load
.github/workflows/       release.yml and the stores' flatpak.yml, aur.yml, winget.yml and msstore.yml;
                         native-validate.yml and native-takeover.yml check src-gpui,
                         validate-desktop.yml the Tauri app
```

## Shared crates (`src-gpui/crates`)

Members of the `src-gpui` workspace, which the Tauri app takes as path dependencies. Business logic belongs here. Layered:
- **`quadrant-core`** — Tauri-independent backend/domain logic. Owns `settings` (one declaration per setting: key, type, default, settings sync), `models`, `events`, `ports` (host-provided interfaces: `SettingsStore`, `SecretStore`, `EventSink`), `modpacks`, `pack_dir` (one modpack's files on disk), `game_dir` (the Minecraft folder or an instance's, and the link that applies a modpack), `providers` (Modrinth + CurseForge providers, fingerprint/identify), `install` (a mod, a content pack or a whole modpack), `download` and `cache` (what may be downloaded, and the files kept), `prism` (Prism Launcher instances), `content` (installed resource/shader packs), `links` (what the links Quadrant answers ask for), `search` (which providers a search asks and how their answers merge), `install_defaults` (what an install is for when nobody said), `unknown_mods` (the jars a modpack's manifest doesn't name), `account` (id/oauth, sync, share, mod uploads, settings-sync), `rss`, `telemetry`. `lib.rs` lists the modules from the bottom up; `tests/layers.rs` fails when two depend on each other or a file passes 450 lines without its tests. Does **not** own windows, tray, dialogs, or transport.
- **`quadrant-host`** — embeds `quadrant-core` and keeps its state in a type per module, which `QuadrantHost` only holds and puts to work: `config_store` (config.json), `keyring`, `events`, `prism`, `content` (installed packs), `pack_pushes` and `pack_updates` (Quadrant Sync, up and down), `notifications` (the socket and how far the history was read) and `session` (signing in and out, and the background work in between). Each keeps its fields and locks to itself. New state goes into the module it belongs to, not into `QuadrantHost`. What the host does with mods, installing included, is in `mods.rs`, and with modpacks in `modpacks.rs`. `host.account()` is core's `AccountClient`, which sends every account request; where the host has a method of the same name, call that one. `sign_in` is the browser sign-in both programs use, with typed failures each words itself. Reusable across the Tauri shell, the CLI and the GPUI app (run its checks after a crate change, see `src-gpui/AGENTS.md`). It also owns what the two desktop apps share about each other: `updates` (the `channel` setting, `stable` or `preview`; the retired `gpui-preview` and `gpui-experimental` read as `preview`), `single_instance` (one running app per data folder across both apps) and `app_paths` (each install records its path in `appPaths`). The socket and network parts sit behind the `single-instance` and `updates` features.
- **`quadrant-cli`** — the `quadrantmc` command, which the packages carry beside the app.

## Compile-time credentials

Builds read `QUADRANT_API_KEY`, `QUADRANT_OAUTH2_CLIENT_ID`, `QUADRANT_OAUTH2_CLIENT_SECRET` and `ETERNAL_API_TOKEN` from the environment and compile them in. The app needs only `ETERNAL_API_TOKEN`, for its default `curseforge` feature; the Tauri app needs all four. Any value compiles.

## Tests

See **[TESTING.md](TESTING.md)** for the full strategy. Quick reference:

- **Rust**: `#[cfg(test)]` modules live next to the code. Run `ETERNAL_API_TOKEN=dev cargo test --workspace` from `src-gpui/` (`quadrant-core` alone compiles credential-free). DI is via `&impl SettingsStore/SecretStore/EventSink` port params, so tests pass hand-rolled fakes; I/O uses `tempfile`; HTTP uses `httpmock` against the test-only `QUADRANT_TEST_*_API_BASE` / runtime `QUADRANT_API_BASE_URL` seams (provider tests start a `ProviderServer`, account tests lock their module's test mutex).
- **The Tauri app, after a crate change**, also from `src-gpui/`, for its toolchain: `QUADRANT_API_KEY=dev QUADRANT_OAUTH2_CLIENT_ID=dev QUADRANT_OAUTH2_CLIENT_SECRET=dev ETERNAL_API_TOKEN=dev cargo test --workspace --features updater --manifest-path ../src-tauri/Cargo.toml`. On Linux it needs `libsecret-1-dev` and Tauri's [prerequisites](https://tauri.app/start/prerequisites/).
- **Its renderer, if you had to touch it**: `bun install`, then `bun run lint`, `bun run build` (type-checks) and `bun run test`. Use bun (`bun@1.4.4`), never npm, yarn or pnpm.

When you change something, run the tests for the affected side and add coverage for new logic — don't consider a change verified by a successful build alone.

## Versioning
`YY.MM.REVISION-<channel>` (e.g. `26.6.0-stable`, `27.1.0-preview.8`). A tag is `v` plus the version; `v*-stable` and `v*-preview*` tags release the GPUI app. Only previews are numbered; the next stable release raises `REVISION`. The version lives in `src-gpui/Cargo.toml`, with its notes in `dev.mrquantumoff.mcmodpackmanager.metainfo.xml`. The Tauri app no longer ships, so its own version files (`src-tauri/`, `package.json`) stay as they are.

## Agent skills

### Issue tracker

Issues live as GitHub issues on `QuadrantMC/quadrant` (upstream — `origin` has issues disabled, so always pass `-R`). See `docs/agents/issue-tracker.md`.

### Triage labels

The five canonical triage labels, unrenamed: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `CONTEXT.md` + `docs/adr/` at the repo root (neither exists yet; created lazily). See `docs/agents/domain.md`.
