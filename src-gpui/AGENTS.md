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

- **Every run starts the same way.** A global or a listener that the views need goes into `startup::Services`, which the user's run, both harnesses and `test_app` install alike. What only the user's run has (tray, links, updater, background jobs) goes into `UserRun` in `main.rs`. `Args::interactive` and `Args::is_real` say what a run may touch.
- **`Backend::run` is the only way to tokio and to the host.** Views call `Backend::global(cx).run(cx, |host| async move { ... })` and await the gpui `Task` it returns. A save nobody awaits goes through `Backend::run_logged`. Nothing else spawns on tokio or calls the host directly, except `Backend::http_client`, which fetches gpui's remote images.
- **Host events arrive in `events.rs` alone.** Its `show` decides what the user is told of each. Views follow them with `cx.subscribe(&HostEvents::global(cx), ...)`.
- **`Loadable<T>` for every fetched datum**, never an `is_loading` flag beside an `Option<T>` and an error string.
- **Feedback goes through `snackbar::show(cx, kind, message)`**: `Success` after a finished action, `Error` with `i18n::describe` text for a failure. Don't use gpui-component's `push_notification`, which draws its own toast.
- **A page is a `Route` variant and a `pages::Page` variant**, and the compiler lists the arms both need. A page is built on its first visit and kept, so its state survives navigation; `Page::shown` is where it reads its data again.
- **What several pages show has one store**, a global they observe. No page reads or keeps its own copy.
  - `LocalPacks`: the modpacks. A page holds the `Watch` that `LocalPacks::watch(cx)` returns while it is shown, and whatever changes a modpack calls `LocalPacks::changed(cx)`. Leave the work a change makes (cards, the list's order) to the frame that draws it, so a hidden page costs next to nothing. Ask the host, not the store, what an old list must not answer, such as whether an install replaces a pack.
  - `Installs`: every mod being installed, updated, deleted or identified. Start one with `InFlight::start(ModOp::…, cx)` and draw `Installs::running` or `Installs::download` for the modpack picked, because a mod can go into two modpacks side by side.
  - `MinecraftVersions`: the releases to pick from. A page calls `MinecraftVersions::refresh(cx)` each time it is shown.
  - `ModCatalog`: what Modrinth and CurseForge say of an installed mod. Until it answers, and for a mod no provider knows, show the manifest's entry.
  - `Session`: the Quadrant ID sign-in.
- **One change at a time per target, never per page.** A change is an `ops::Op`, and `InFlight<O>` is the only thing that runs one, for the whole app. `waits_for` is its whole policy among ops of its kind: an op that would have to wait is ignored, and all others run side by side. Two kinds of op where one would take away what the other works on are `blocked` by each other, and the user is told. What only a page can do afterwards, such as opening a view, it does when it hears `Ended`. Make its button with `ops::op_button`, or with `ops::opener` when a form or a file dialog comes first, and never disable or grey a button for another target's op. Test ops against a temp folder (see `ops_change_the_modpacks_folder`). There are two exceptions: Settings keeps the last change asked for and runs it after the one in flight, and the upload panel (`mod_uploads.rs`) disables all its actions while one runs on the modpack.
- **A pack's mods are one `ModCards`** (`pages/mod_cards.rs`), held by `ModpackView`, which Current modpack and a pack's Details share, and by the page of a shared or cloud pack. What stands around the cards is the view's, through `PackView`. Grids of mod cards take their columns from `pages::mod_grid`. A virtualized `list` goes through its `HintedList` or `GridList` with the `probe` laid after it, or the wheel can't reach rows not drawn yet.
- **What a notification says and whom it is for** is core's `account::notice` to decide.
- **Closing goes through `tray.rs`**, from the title bar and from the platform alike.
- **Links arrive through one inbox**, `app::open_links`. What a link says is `quadrant_core::links`' to parse, for the app and `quadrantmc open` alike, and `deep_link::plan` turns it into what the app does. Test a link by passing it to a sandboxed run, never by registering a scheme on this machine.
- **The title bar is a drag region; its controls are not.** Anything clickable in it sits inside `clickable`, or Windows moves the window instead of pressing it.
- **`updater.rs` is only the gpui side of the updater**, behind the `updater` feature. The rest is quadrant-host's `updates`, shared with the Tauri app, where its tests live. Nothing is installed whose minisign signature doesn't check out against `updates::PUBKEY`.

## Releases and updates

- Don't change the app's identity, taken over from the Tauri app: product `Quadrant`, bundle identifier `dev.mrquantumoff.mcmodpackmanager`, binary `quadrant_next` (`quadrantmc` beside it), Linux package `quadrant`, Wayland app id and desktop file `quadrant_next` (in the Flatpak the bundle identifier, see `desktop_id()`). Installers, package upgrades, login items, link handlers and taskbar pins all key on them.
- Versions are `YY.MM.REVISION-stable` or `YY.MM.REVISION-preview.<n>` in `Cargo.toml`; the release tag is `v` plus that version, and CI refuses a tag that doesn't match. A stable version never gets a number, since no store takes a second package of the same `YY.MM.REVISION`: raise `REVISION`.
- Packages must install over the Tauri app's without new dependencies (its updater runs `dpkg -i`, `rpm -U` or the NSIS setup with `/P /R /UPDATE`). After touching packaging, run `scripts/package.sh` on Ubuntu 24.04 (a container does; the packages need the glibc they were built with), then `scripts/takeover-linux.sh dist`; CI's `native-takeover.yml` covers Windows and macOS.
- Never call the production `add_updates` endpoint, create tags or releases, or set secrets by hand; the repository's `.github/workflows/release.yml` does that from a `v*-stable` or `v*-preview*` tag, and submits to the update server on QuadrantMC/quadrant (or where the variable `SUBMIT_UPDATES` is `true`); RelMan then publishes the release. Only the user tags releases. GETs to the production updates endpoint are harmless.
- Test updates with `scripts\update-e2e.ps1`, never against production. The debug-only `QUADRANT_NATIVE_UPDATE_ENDPOINT` and `QUADRANT_NATIVE_BACKGROUND` exist for it; release builds ignore both.
- The Windows exe is GUI-subsystem: run it from scripts through a pipe or redirection, or PowerShell won't wait for it or see its output. Set `QUADRANT_NATIVE_NO_DIALOG` whenever a test or script starts it, and never start it with bad arguments just to see the error dialog; `console.rs` has unit tests for that path.
- Windows that only need to exist in a test (update runs, sandbox runs) must not take the user's focus or screen: set `QUADRANT_NATIVE_BACKGROUND`, hide the console, move the window off-screen, as the e2e script does. Use `--screenshot` for anything visual.

## Look

- All visual tokens live in `theme.rs`. Views read `theme::palette().<role>` at render, never a hex value or a stored color, so a theme switch repaints everything. Labels on colored fills take `on_accent`, not `text`, which turns dark in a light theme. Only the providers' brand dots and the switch knob are fixed. A new role means a `palette!` field and its value in every built-in theme (`assets/themes`).
- Port a React class list by using gpui's Tailwind-named helpers (`h_10`, `px_4`, `text_2xl`), which measure the same here. A length the desktop app gives in rem is `rems(..)`, or `theme::rem()` when computed, so it follows the UI scale; `px` stays for its `[..px]` classes.
- The app's own widgets are in `widgets/`, and `theme.rs` depends on none of them. One that belongs to some page is with that page: the mod cards' parts in `pages/mod_ui.rs`, a pack's header in `pages/pack_ui.rs`, the filters' and the pager's in `pages/search/controls.rs`. A new shade of an existing button is a `Tone`, not another function.
- A setting is declared once, in core's `settings.rs`, and read with `host.setting(&settings::NAME)`, so its key and default aren't repeated here. One that is on or off gets a row of `toggles!` in `pages/settings.rs`.
- Icons are `MdIcon`. Add one by listing it in `scripts/extract-icons.mjs` and the `md_icons!` table in `assets.rs`.
- Durations, springs and curves live in `motion.rs`, which says what each animation is for. All but the spinners' play once per change and then stop asking for frames. A transition that a view draws frame by frame is timed by a `motion::Clock`. A grid of mod cards has one, restarted when the grid appears, gets new results or its page is shown again.
- A dialog is a `dialog::Ask`, which owns its frame and its keyboard. `Ask::open_form` is for one that stays open while what it asked for runs.
- The spinners are `widgets::circular_progress` for a page and `widgets::spinner` for a line of text. gpui-component's `Spinner` is only for a button: `mod_ui::working_icon` on a mod card, or a `Button` that is `loading`.
- Strings go through `i18n::t`, `t_with` and `t_count`, and a new key goes into all of `locales/{en,uk,tr}.json`. A string kept across frames (an input's placeholder) observes `Prefs` to follow a language change; a fixed select choice is `Choice::translated`.
- Addresses from provider data, the news feed and shared packs aren't trusted. A remote image is `remote_images::img(url, cx)`, never a bare `img(url)`, with a placeholder where it returns `None`. An address opened in the browser goes through `web::open_external`, never `cx.open_url`.

## gpui-component

What to know before you use its widgets, checked with 1.1.0:

- A `ButtonCustomVariant` paints its resting color at 20% strength. Build buttons through `widgets`, which sets the background itself.
- `Button::icon` draws the icon in the button's size, whatever size the icon has. For another size, add the `Icon` as a child.
- A `Button` sets its label's text size from its `Size`, overriding a text size on the button itself. Set the size on the child you pass in, as `widgets` does.
- `Input` and `Select` draw their own border and background unless `.appearance(false)`.

## Screenshots and tests

- A check that doesn't need a real window is a `#[gpui::test]` on `test_app`, since CI doesn't run the harnesses.
- Both harnesses live in `src/harness` and drive the window through `harness::stage::Stage`. A picture belongs to a `Scene` in `harness/screenshot`, which starts from the default window on the list of modpacks and makes the rest of its state itself, so it can also be taken alone.
- Bring a page into a state through its ordinary methods. Only what those can't reach goes in the page's `preview.rs`, its one part behind the harnesses' features.
- The `--screenshot` window is hidden, so only the harness draws it. Work a view defers until after it renders (a dialog it opens from `render`) needs an extra `Stage::draw` before the picture.
- On Linux take pictures with `scripts/screenshots-linux.sh`: gpui can't render a window to an image there, so a bare `--screenshot` fails.

## Frame times

- The target is a frame every refresh, at least 120 a second: a budget of `1000 / max(120, Hz)` ms. `scripts\perf.ps1` is the ruler; its scenarios, durations and the dropped-frame rule are frozen, since changing them invalidates every earlier number. Compare a change against a run of the same command at its parent commit, on the same sandbox.
- Judge a change by `draw` and `over` (frames whose draw exceeded the budget). Off screen, Windows sometimes stalls `Present`, so `frame`, `dropped` and `missed` count only in a visible run.
- Runs are off screen by default and never take focus. Don't use `-Placement visible` (a maximized, focused window over the user's screen) without asking the user first; it is for a final confirmation only.
- Don't build or run anything else while it measures; other CPU load slows frames down. The summary's `load` is the cores other processes used; a run that warns about load, real input or lost focus was disturbed, so run it again or compare it only with runs under similar load.
- No view may be `cached()`: the harness counts a frame as drawn when `QuadrantApp` renders, so a cached root view would hide frames from it.
