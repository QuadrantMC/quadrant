# AGENTS.md

The GPUI app that Quadrant releases, once called Quadrant-Native. It lives in `src-gpui/` of the quadrant repository and is a Cargo workspace with the shared crates (`crates/quadrant-core`, `quadrant-host`, `quadrant-cli`), which the Tauri app takes from here. Run cargo from `src-gpui/`. Nothing in it may depend on `../src`, `../src-tauri` or the root's JavaScript tooling: CI deletes them first (`scripts/remove-tauri.sh`). The Tauri app beside it is retired and frozen (see `../AGENTS.md`), so nothing gets ported in either direction. Where the code or this file names "the desktop app" or one of its files, it says where a behaviour or a look came from.

This file holds rules and commands. How a module works is in its own `//!` docs, and how the app behaves for its users and packagers is in `README.md`. Read those before you change a module, and describe it there, not here.

## Commands

| Task | Command |
|---|---|
| Build, test | `cargo build`, `cargo test --workspace` (CurseForge is on by default and needs `ETERNAL_API_TOKEN` set; any value compiles, `--no-default-features` does without) |
| Lint, format | `cargo clippy --workspace --all-targets` with no features, `--no-default-features`, `--features updater`, `screenshot`, `screenshot,updater` and `perf`; `cargo fmt --all` |
| Fixture folders | `scripts\sandbox.ps1` (writes `%TEMP%\quadrant-gpui-sandbox`) |
| Visual check | `cargo run --features screenshot -- --data-dir <sandbox>\data --mc-folder <sandbox>\mc --screenshot <dir>` |
| Visual check on Linux | `scripts/screenshots-linux.sh <dir>` (its own folders, compositor and session; about nine minutes) |
| Published pictures (`../Screenshots`) | `scripts/store-screenshots.sh` on Linux. It needs `bwrap`, `kwin_wayland`, `spectacle` and a real `ETERNAL_API_TOKEN`. Copy the pictures to the website's `public/screenshots` too |
| Frame times | `scripts\perf.ps1 [-Scenario <name>] [-Runs <n>] [-Sandbox large\|small]` (release build with `perf`, off-screen window; see README) |
| Refresh icons | `node scripts/extract-icons.mjs` |
| Package | `bash scripts/package.sh` builds this system's release packages into `dist/` (README, "Packaging") |
| Update end to end | `scripts\update-e2e.ps1` (installs for this user, then uninstalls; README, "Updates") |

Never run the app or the op test against real data. Without `--data-dir` and `--mc-folder` the app uses the Tauri app's data folder and Minecraft folder, and apply, create and delete change them. Installing a mod or updating one also writes the host's shared download cache under the real user cache folder (`%LOCALAPPDATA%\mrquantumoff.dev\QuadrantNextCache`), whatever `--data-dir` says, so verification doesn't install; searching, update checks and registering are fine. Don't capture the screen for visual checks either: the user's other windows end up in the picture. Use `--screenshot`, which renders the window's own frames.

Builds embed `QUADRANT_OAUTH2_CLIENT_ID`, `QUADRANT_OAUTH2_CLIENT_SECRET` and `QUADRANT_API_KEY` whenever the environment sets them, and this machine's does. So a normal sandbox run can really sign in (the browser may complete it without a click), share and sync. A `--data-dir` keeps its own keyring entry, so the sandbox never sees the user's account, but don't press Sign in, Share or Sync there. `--screenshot` drops the credentials, and like `--perf` it refuses to start without `--data-dir` and `--mc-folder`. With Prism Launcher support on (the default) and no `prismLauncherFolder`, the host finds the real Prism Launcher install; `scripts\sandbox.ps1` points it into the sandbox.

Worktrees share `refs/stash`, so `git stash pop` can take another agent's work. Use WIP commits on your branch instead.

## Architecture rules

- **Every run starts the same way** (`startup.rs`). A global or a listener the views need goes into `startup::Services`; what only the user's run has goes into `UserRun` in `main.rs`.
- **`Backend::run` is the only way to tokio and to the host.** Nothing else spawns on tokio or calls the host directly, except `Backend::http_client`. A save nobody awaits goes through `Backend::run_logged`.
- **Host events arrive in `events.rs` alone.** Its `show` decides what the user is told of each. Views follow them with `cx.subscribe(&HostEvents::global(cx), ...)`.
- **`Loadable<T>` for every fetched datum**, never an `is_loading` flag beside an `Option<T>` and an error string.
- **Feedback goes through `snackbar::show(cx, kind, message)`**: `Success` after a finished action, `Error` with `i18n::describe` text for a failure. Don't use gpui-component's `push_notification`, which draws its own toast.
- **A page is a `Route` variant and a `pages::Page` variant**, built once and kept. `Page::shown` is where it reads its data again.
- **What several pages show has one store**, a global they observe: `LocalPacks`, `Installs`, `MinecraftVersions`, `ModCatalog`, `Session`. No page reads or keeps its own copy; each store's module says how to use it. Whatever changes a modpack calls `LocalPacks::changed(cx)`.
- **One change at a time per target, never per page** (`ops.rs`). `InFlight<O>` is the only thing that runs an `Op`. Make its button with `ops::op_button` or `ops::opener`, and never disable or grey a button for another target's op. Two exceptions: Settings keeps the last change asked for and runs it after the one in flight, and the upload panel (`mod_uploads.rs`) disables all its actions while one runs. Test ops against a temp folder (see `ops_change_the_modpacks_folder`).
- **A pack's mods are one `ModCards`** (`pages/mod_cards.rs`), and grids of mod cards take their columns from `pages::mod_grid`.
- **One way in and out.** Closing goes through `tray.rs`; links arrive through `app::open_links` and are parsed by `quadrant_core::links`; what a notification says and whom it is for is core's `account::notice` to decide. Test a link by passing it to a sandboxed run, never by registering a scheme on this machine.
- **Anything clickable in the title bar sits inside `clickable`** (`app.rs`).
- **Nothing is installed whose minisign signature doesn't check out** against `updates::PUBKEY`. The updater itself is quadrant-host's `updates`, shared with the Tauri app; `updater.rs` is its gpui side.

## Releases and updates

- Don't change the app's identity, taken over from the Tauri app: product `Quadrant`, bundle identifier `dev.mrquantumoff.mcmodpackmanager`, binary `quadrant_next` (`quadrantmc` beside it), Linux package `quadrant`, Wayland app id and desktop file `quadrant_next` (in the Flatpak the bundle identifier, see `desktop_id()`). Installers, package upgrades, login items, link handlers and taskbar pins all key on them.
- Versions are `YY.MM.REVISION-stable` or `YY.MM.REVISION-preview.<n>` in `Cargo.toml`; the release tag is `v` plus that version, and CI refuses a tag that doesn't match. A stable version never gets a number, since no store takes a second package of the same `YY.MM.REVISION`: raise `REVISION`.
- Packages must install over the Tauri app's without new dependencies (its updater runs `dpkg -i`, `rpm -U` or the NSIS setup with `/P /R /UPDATE`). After touching packaging, run `scripts/package.sh` on Ubuntu 24.04 (a container does; the packages need the glibc they were built with), then `scripts/takeover-linux.sh dist`; CI's `native-takeover.yml` covers Windows and macOS.
- Never call the production `add_updates` endpoint, create tags or releases, or set secrets by hand (README, "Releasing"). Only the user tags releases. GETs to the production updates endpoint are harmless.
- Test updates with `scripts\update-e2e.ps1`, never against production.
- Set `QUADRANT_NATIVE_NO_DIALOG` whenever a test or script starts the app, run the Windows exe through a pipe or redirection (`console.rs` says why), and never start it with bad arguments just to see the error dialog.
- A window that only needs to exist in a test must not take the user's focus or screen: set `QUADRANT_NATIVE_BACKGROUND`, hide the console and move it off-screen, as `scripts\update-e2e.ps1` does.

## Look

- All visual tokens live in `theme.rs`. Views read `theme::palette().<role>` at render, never a hex value or a stored color, so a theme switch repaints everything. Labels on colored fills take `on_accent`, not `text`, which turns dark in a light theme. Only the providers' brand dots and the switch knob are fixed. A new role means a `palette!` field and its value in every built-in theme (`assets/themes`).
- The app's own widgets are in `widgets/`, and `theme.rs` depends on none of them. One that belongs to some page is with that page. A new shade of an existing button is a `Tone`, not another function. Read `widgets.rs` before you use one of gpui-component's.
- A setting is declared once, in core's `settings.rs`, and read with `host.setting(&settings::NAME)`, so its key and default aren't repeated here. One that is on or off gets a row of `toggles!` in `pages/settings.rs`.
- Icons are `MdIcon`. Add one by listing it in `scripts/extract-icons.mjs` and the `md_icons!` table in `assets.rs`.
- Durations, springs and curves live in `motion.rs`. A transition that a view draws frame by frame is timed by a `motion::Clock`.
- A dialog is a `dialog::Ask`.
- The spinners are `widgets::circular_progress` for a page, `widgets::spinner` for a line of text, and gpui-component's only in a button.
- Strings go through `i18n::t`, `t_with` and `t_count`, and a new key goes into all of `locales/{en,uk,tr}.json`. A string kept across frames (an input's placeholder) observes `Prefs` to follow a language change; a fixed select choice is `Choice::translated`.
- Addresses from provider data, the news feed and shared packs aren't trusted. A remote image is `remote_images::img(url, cx)`, never a bare `img(url)`, with a placeholder where it returns `None`. An address opened in the browser goes through `web::open_external`, never `cx.open_url`.

## Screenshots, tests and frame times

- A check that doesn't need a real window is a `#[gpui::test]` on `test_app`, since CI doesn't run the harnesses. How to add a picture is in `harness/screenshot`.
- On Linux take pictures with `scripts/screenshots-linux.sh`; a bare `--screenshot` fails there.
- The target is a frame every refresh, at least 120 a second. `scripts\perf.ps1` is the ruler, and its scenarios, durations and dropped-frame rule are frozen. Read `harness/perf.rs` before you measure or judge a change by it.
- Don't use `-Placement visible` without asking the user first: it takes over their screen.
- No view may be `cached()`: the harness would miss its frames.
