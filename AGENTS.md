# AGENTS.md

> Quadrant — a desktop app to manage Minecraft mods and modpacks.
> `CLAUDE.md` is a symlink to this file. Keep both audiences (Claude + humans) in mind when editing.

## The app is in `src-gpui/`

Read `src-gpui/AGENTS.md` before you work there. The app Quadrant was before 27.1.0, built with Tauri and React, is gone from this branch. Its last stable release is on the branch `tauri-26.12`, and installed copies of it still update to this app.

## Repository layout

```
src-gpui/                The app: a Cargo workspace with its own AGENTS.md
  crates/                The shared Rust crates (see below)
  packaging/             Flathub, AUR, Microsoft Store and installer files
Screenshots/, public/    Pictures and logos that released versions, the API and the websites load
.github/workflows/       release.yml and the stores' flatpak.yml, aur.yml, winget.yml and msstore.yml;
                         native-validate.yml checks src-gpui, and native-takeover.yml
                         that it installs over the Tauri app
```

## Shared crates (`src-gpui/crates`)

Members of the `src-gpui` workspace. Business logic belongs here. Layered:
- **`quadrant-core`** — backend/domain logic, whatever the frontend. Owns `settings` (one declaration per setting: key, type, default, settings sync), `models`, `events`, `ports` (host-provided interfaces: `SettingsStore`, `SecretStore`, `EventSink`), `modpacks`, `pack_dir` (one modpack's files on disk), `game_dir` (the Minecraft folder or an instance's, and the link that applies a modpack), `providers` (Modrinth + CurseForge providers, fingerprint/identify), `install` (a mod, a content pack or a whole modpack), `download` and `cache` (what may be downloaded, and the files kept), `prism` (Prism Launcher instances), `content` (installed resource/shader packs), `links` (what the links Quadrant answers ask for), `search` (which providers a search asks and how their answers merge), `install_defaults` (what an install is for when nobody said), `unknown_mods` (the jars a modpack's manifest doesn't name), `account` (id/oauth, sync, share, mod uploads, settings-sync), `rss`, `telemetry`. `lib.rs` lists the modules from the bottom up; `tests/layers.rs` fails when two depend on each other or a file passes 450 lines without its tests. Does **not** own windows, tray, dialogs, or transport.
- **`quadrant-host`** — embeds `quadrant-core` and keeps its state in a type per module, which `QuadrantHost` only holds and puts to work: `config_store` (config.json), `keyring`, `events`, `prism`, `content` (installed packs), `pack_pushes` and `pack_updates` (Quadrant Sync, up and down), `notifications` (the socket and how far the history was read) and `session` (signing in and out, and the background work in between). Each keeps its fields and locks to itself. New state goes into the module it belongs to, not into `QuadrantHost`. What the host does with mods, installing included, is in `mods.rs`, and with modpacks in `modpacks.rs`. `host.account()` is core's `AccountClient`, which sends every account request; where the host has a method of the same name, call that one. `sign_in` is the browser sign-in the app and the CLI use, with typed failures each words itself. The app and the CLI share it. It also owns `updates` (finding, verifying and installing a release), `single_instance` (one running app per data folder, a Tauri app still installed included) and `app_paths` (each install records its path in `appPaths`). The socket and network parts sit behind the `single-instance` and `updates` features.
- **`quadrant-cli`** — the `quadrantmc` command, which the packages carry beside the app.

## Compile-time credentials

Builds read `QUADRANT_API_KEY`, `QUADRANT_OAUTH2_CLIENT_ID`, `QUADRANT_OAUTH2_CLIENT_SECRET` and `ETERNAL_API_TOKEN` from the environment and compile them in. Only `ETERNAL_API_TOKEN` is needed to compile, for the default `curseforge` feature; any value does.

## Tests

See **[TESTING.md](TESTING.md)** for the full strategy. Quick reference:

- **Rust**: `#[cfg(test)]` modules live next to the code. Run `ETERNAL_API_TOKEN=dev cargo test --workspace` from `src-gpui/` (`quadrant-core` alone compiles credential-free). DI is via `&impl SettingsStore/SecretStore/EventSink` port params, so tests pass hand-rolled fakes; I/O uses `tempfile`; HTTP uses `httpmock` against the test-only `QUADRANT_TEST_*_API_BASE` / runtime `QUADRANT_API_BASE_URL` seams (provider tests start a `ProviderServer`, account tests lock their module's test mutex).

When you change something, run the tests and add coverage for new logic — don't consider a change verified by a successful build alone.

## Versioning
`YY.MM.REVISION-<channel>` (e.g. `26.6.0-stable`, `27.1.0-preview.8`). A tag is `v` plus the version; `v*-stable` and `v*-preview*` tags release the app. Only previews are numbered; the next stable release raises `REVISION`. The version lives in `src-gpui/Cargo.toml`, with its notes in `dev.mrquantumoff.mcmodpackmanager.metainfo.xml`.

## Agent skills

### Issue tracker

Issues live as GitHub issues on `QuadrantMC/quadrant` (upstream — `origin` has issues disabled, so always pass `-R`). See `docs/agents/issue-tracker.md`.

### Triage labels

The five canonical triage labels, unrenamed: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `CONTEXT.md` + `docs/adr/` at the repo root (neither exists yet; created lazily). See `docs/agents/domain.md`.
