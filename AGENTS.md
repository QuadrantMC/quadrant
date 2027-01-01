# AGENTS.md

> Quadrant — a desktop app to manage Minecraft mods and modpacks.
> `CLAUDE.md` is a symlink to this file. Keep both audiences (Claude + humans) in mind when editing.

The repository is one Cargo workspace. The app, built with GPUI and once called Quadrant-Native, is its root package. "The Tauri app" is what Quadrant was before 27.1.0 (branch `tauri-26.12`). Installed copies still update to this app, so what it left on a computer keeps working.

This file holds rules and commands. How a module works is in its own `//!` docs, and how the app behaves for its users and packagers is in `DEVELOP.md`. Read those before you change a module, and describe it there, not here.

## Repository layout

```
src/                     The app: windows, pages, widgets, tray, updater
crates/                  The backend and the quadrantmc command (see below)
assets/, locales/        Icons, fonts and themes; the strings in English, Ukrainian and Turkish
packaging/               Installer, Flathub, AUR and Microsoft Store files
scripts/                 Packaging, screenshots, frame times, update and takeover tests
docs/                    The CLI and the backend, for people who build on them
Screenshots/, public/    Pictures and logos that released versions, the API and the websites
                         load from the next branch: don't move or rename them
.github/workflows/       release.yml and the stores' flatpak.yml, aur.yml, winget.yml and msstore.yml;
                         validate.yml lints and tests, screenshots.yml takes the published pictures,
                         takeover.yml checks that the packages
                         install over the Tauri app
```

## Crates (`crates/`)

Business logic belongs here, not in the app. Layered:
- **`quadrant-core`** — backend/domain logic, whatever the frontend. Owns `settings` (one declaration per setting: key, type, default, settings sync), `models` (with `server`, the one a modpack is for), `events`, `ports` (host-provided interfaces: `SettingsStore`, `SecretStore`, `EventSink`), `modpacks` (with `items`, several of a pack's mods at once, <<<<<<< /tmp/tmp3a00wyrr
||||||| /tmp/tmpl4e1ms5a
and =======
`notes`, what the user wrote down about a pack and its mods, and >>>>>>> /tmp/tmpgtgfrkfn
`needs`, what its jars need of each other, and `history`, what was changed in a pack, for going back), `pack_dir` (one modpack's files on disk, its resource packs and shaders in folders of their own; whatever changes them or the manifest passes `PackDir::change` first, which keeps a point in `pack_dir::history`, and does several steps through one `PackDir::as_one`), `rules` (which updates of a mod or pack are offered on this computer, kept in `.quadrantPack.json` beside them), `on_off` (a file that is off ends in `.disabled`; ask it where a file is, never build the name), `game_dir` (the Minecraft folder or an instance's, the link that applies a modpack, and `placed`, which puts the modpack's resource packs and shaders among the player's own and takes back only those), `providers` (Modrinth + CurseForge providers, fingerprint/identify, `sides`, what they say of where a mod runs, `pick`, the one rule for which file is installed, and changelogs), `install` (a mod, a resource pack or shader, into a modpack or a game, or a whole modpack; `install::plan` first says what comes <<<<<<< /tmp/tmp3a00wyrr
along, and `install::moving` plans a modpack for another Minecraft version or loader and makes that copy), ||||||| /tmp/tmpl4e1ms5a
along), =======
along, and `install::several` which of several a modpack can have), >>>>>>> /tmp/tmpgtgfrkfn
`download` and `cache` (what may be downloaded, and the files kept), `http` and `proxy` (the one way a client is made, and how its connections go out), `language` (which the user reads, chosen or the system's), `archive` (zips from players and the web, such as a modpack's: bounded, and nothing leaves its folder), `jar` (whether a file is one, and what mods it says it is and needs: whoever asks a jar goes there), `identify` (what a picked or dropped file is), `give_up` (stopping work that takes minutes), `pack_file` (a `.mrpack`, a CurseForge zip or Quadrant's own export, read), `export_parts` (what of a game's folder any export can have, and what never is in one: accounts, logs, crashes), `pack_export` (written), `missing_files` (what an imported modpack needs and only the player can download), `local_files` (adding files from this computer), `prism` (Prism Launcher instances), `content` (installed resource/shader packs: on and off, copies, updates), `loose` (what a pack is that no manifest lists, and its newer file), `recently_deleted` (what was deleted, for 30 days; whatever the user made or chose is deleted through it), `entries` (the order of the list of modpacks and Minecrafts, its groups and their icons), `compare` (two modpacks beside each other, wherever the second one is; `modpacks::diff` finds the differences), `links` (what the links Quadrant answers ask for), `twins` (the same mod on both providers, and which of the two to use), `search` (which providers a search asks and how their answers merge), `favorites` (the mods and packs the user likes, on this computer), `install_defaults` (what an install is for when nobody said), `unknown_mods` (the files a modpack's manifest doesn't name), `account` (id/oauth, sync, share, mod uploads, settings-sync, and with the feature `launcher` the connected Minecraft accounts in `account::minecraft`, with the library of skins, which of them are synced, and what a player wears), `launcher` (with the feature of that name: instances and their options, installing a Minecraft version, its Java and mod loaders (`loaders::install` is the one way in), Zink, the command that starts the game, its logs, why it crashed (`crash`), which mods repair that (`repair`), which one of them breaks the game when nothing says so (`broken_mod`, the search alone, and `instance::stand_in`, the temporary game it is played in) and sharing a log (`share`), a modpack as a dedicated server (`server_pack`), and the worlds, servers and screenshots of a game folder; what comes from the network or a file there passes `launcher::paths` and `launcher::sources` first), `rss`, `telemetry`. `lib.rs` lists the modules from the bottom up; `tests/layers.rs` fails when two depend on each other or a file passes 450 lines without its tests. Does **not** own windows, tray, dialogs, or transport.
- **`quadrant-host`** — embeds `quadrant-core` and keeps its state in a type per module, which `QuadrantHost` only holds and puts to work: `config_store` (config.json), `keyring`, `events`, `prism`, `content` (installed packs, and `refresh`, after which a modpack's games have what it has), `recently_deleted` (all folders of deleted things as one list), `entries` (has the group and the icon of a modpack or an instance follow it: whatever makes, renames, copies, deletes or brings one back tells it), `pack_pushes` and `pack_updates` (Quadrant Sync, up and down), `notifications` (the socket and how far the history was read), `minecraft` (with the feature `launcher`, the connected Minecraft accounts: connecting them, their passwords, sessions and keys in the keyring, who may play, offline too, and what they wear; call `host.minecraft()`), `pack_files` (modpacks as files, in and out, and the instance an import gets), `pack_server` (the server a modpack is for, and when it goes along), `launcher` (with that feature, Quadrant's instances: installing, playing and stopping them, their logs and play time, the search for a broken mod (`launcher/mod_search.rs`), worlds, servers and screenshots, and servers made of modpacks; call `host.launcher()`. Everything a game prints is redacted there before anything else sees it) and `session` (signing in and out, and the background work in between). Each keeps its fields and locks to itself. New state goes into the module it belongs to, not into `QuadrantHost`. What the host does with mods, installing included, is in `mods.rs`, with several mods of a pack in `pack_mods.rs`, going back in a pack's history in `pack_history.rs` and the repairs after a crash in `pack_repairs.rs`; whatever changes a modpack ends with `modpack_changed`, and with modpacks in `modpacks.rs`, with taking one to another version in `pack_moves.rs` and comparing two in `pack_compare.rs`. `host.account()` is core's `AccountClient`, which sends every account request; where the host has a method of the same name, call that one. `sign_in` is the browser sign-in the app and the CLI use, with typed failures each words itself; its listener, which connecting Minecraft uses too, is `loopback`. The app and the CLI share it. It also owns `updates` (finding, verifying and installing a release), `single_instance` (one running app per data folder, a Tauri app still installed included) and `app_paths` (each install records its path in `appPaths`). The socket and network parts sit behind the `single-instance` and `updates` features.
- **`quadrant-cli`** — the `quadrantmc` command, which the packages carry beside the app.

## Commands

| Task | Command |
|---|---|
| Build, test | `cargo build`, `cargo test --workspace` (CurseForge is on by default and needs `ETERNAL_API_TOKEN` set; any value compiles, `--no-default-features --features launcher` does without) |
| Test without the launcher | `cargo test --workspace --no-default-features --features curseforge` too: a build without that feature has to work as well |
| Lint, format | `cargo clippy --workspace --all-targets` with no features, `--features updater`, `screenshot`, `screenshot,updater` and `perf`, and with `--no-default-features` alone, with `--features curseforge` and with `--features launcher`; `cargo fmt --all` |
| Install real versions | `cargo test -p quadrant-core --features launcher --test launcher_install -- --ignored --nocapture --test-threads 1` (from the real servers, 1.5 GB into the user's cache folder); then `--test launcher_loaders` with the same arguments for the mod loaders |
| Start real games | `scripts/start-games-linux.sh <output folder> fabric:26.4.1 forge:1.20.1 …`: demos of what those tests installed, in a session of their own without network, sound or graphics card, with a log and a picture of each |
| Play as a user would | `scripts/launcher-smoke-linux.sh <minecraft> <loader> [zink]`: the CLI creates, installs, plays (as a demo) and stops an instance in the same kind of session. `DETACH=1` lets the game outlive the CLI |
| Fixture folders | `scripts/sandbox.sh <new folder>`, on Windows `scripts\sandbox.ps1` (writes `%TEMP%\quadrant-gpui-sandbox`) |
| Visual check | `cargo run --features screenshot -- --data-dir <sandbox>\data --mc-folder <sandbox>\mc --screenshot <dir>` |
| Visual check on Linux | `scripts/screenshots-linux.sh <dir>` (its own folders, compositor and session; about nine minutes) |
| Published pictures (`Screenshots/`) | The workflow `screenshots.yml`, started by hand, takes and publishes them (DEVELOP.md, "Releasing"). Here `scripts\store-screenshots.ps1` on Windows, or `scripts/store-screenshots.sh` on Linux, which needs `bwrap`, `kwin_wayland` and `spectacle`. Both need a real `ETERNAL_API_TOKEN`. Copy the pictures to the website's `public/screenshots` too |
| Frame times | `scripts/perf.sh [-s <scenario>] [-n <runs>] [-b large\|small]` on Linux, `scripts\perf.ps1 [-Scenario <name>] [-Runs <n>] [-Sandbox large\|small]` on Windows (release build with `perf`, window out of sight; see DEVELOP.md) |
| Refresh icons | `node scripts/extract-icons.mjs <folder with react-icons>` (its header says how) |
| Package | `bash scripts/package.sh` builds this system's release packages into `dist/` (DEVELOP.md, "Packaging") |
| Update end to end | `scripts\update-e2e.ps1` (installs for this user, then uninstalls; DEVELOP.md, "Updates") |

Never run the app or the op test against real data. Without `--data-dir` and `--mc-folder` the app uses the user's own Quadrant data folder and Minecraft folder, and apply, create and delete change them. Installing a mod or updating one also writes the host's shared download cache under the real user cache folder (`%LOCALAPPDATA%\mrquantumoff.dev\QuadrantNextCache`), whatever `--data-dir` says, so verification doesn't install; searching, update checks and registering are fine. Don't capture the screen for visual checks either: the user's other windows end up in the picture. Use `--screenshot`, which renders the window's own frames.

Builds embed `QUADRANT_OAUTH2_CLIENT_ID`, `QUADRANT_OAUTH2_CLIENT_SECRET` and `QUADRANT_API_KEY` whenever the environment sets them, and this machine's does. So a normal sandbox run can really sign in (the browser may complete it without a click), share and sync. A `--data-dir` keeps its own keyring entry, so the sandbox never sees the user's account, but don't press Sign in, Share or Sync there. `--screenshot` drops the credentials, and like `--perf` it refuses to start without `--data-dir` and `--mc-folder`. With Prism Launcher support on (the default) and no `prismLauncherFolder`, the host finds the real Prism Launcher install; `scripts\sandbox.ps1` points it into the sandbox.

Worktrees share `refs/stash`, so `git stash pop` can take another agent's work. Use WIP commits on your branch instead.

## Architecture rules

- **The launcher is the feature `launcher`**, on by default in the app and the CLI and off in the two libraries: Minecraft accounts and whatever starts the game. A build without it has to behave as if that code didn't exist: no page, card or command, no setting written, no `minecraft:access` in the sign-in, no server contacted, no dependency added. Put `#[cfg(feature = "launcher")]` on the module and on what plugs it in, not on lines within shared code.
- **Hidden, the launcher has to behave the same way**, and it is hidden from every account that the server doesn't give it to (DEVELOP.md, "Rollouts"). quadrant-host's `launcher/gate.rs` decides it alone. Views ask `launcher::is_shown(cx)` and follow `launcher::observe`; the host and the CLI ask `Launcher::is_shown`. So whatever plugs something of the launcher in, asks there too. The other way round, the user can leave Minecraft Launcher and Prism Launcher out: whatever offers or reads something of theirs asks quadrant-host's `places.rs`, and a view `launcher::is_only(cx)`. Once everybody has it, the signed-out see it as well but can't play: what plays, installs or makes an instance is only there while `launcher::can_play(cx)`, or is one of `sign_in`'s (`to_play`, `asks_first`, `SignInCard`) while `launcher::needs_sign_in(cx)`, and its host function begins with `Launcher::require_quadrant_id`. `test_app::open` shows what a release does at first; a test of the launcher uses `open_showing`, and one of what the signed-out see `open_to_everybody`.
- **Every run starts the same way** (`startup.rs`). A global or a listener the views need goes into `startup::Services`; what only the user's run has goes into `UserRun` in `main.rs`.
- **`Backend::run` is the only way to tokio and to the host.** Nothing else spawns on tokio or calls the host directly, except `Backend::http_client`. What it runs may end in any order, so a setting changed without an op goes through `Backend::change_settings`, or `Backend::save` when nobody waits for it, which keep the order.
- **Host events arrive in `events.rs` alone.** Its `show` decides what the user is told of each. Views follow them with `cx.subscribe(&HostEvents::global(cx), ...)`.
- **`Loadable<T>` for every fetched datum**, never an `is_loading` flag beside an `Option<T>` and an error string.
- **Feedback goes through `snackbar::show(cx, kind, message)`**: `Success` after a finished action, `Error` with `i18n::describe` text for a failure. `snackbar::offer` adds buttons, and after a deletion it is `recently_deleted::offer_undo`. After a change to a modpack that should have an Undo it is `pack_history::undo`, with the point the host returned. Don't use gpui-component's `push_notification`, which draws its own toast.
- **A page is a `Route` variant and a `pages::Page` variant**, built once and kept. `Page::shown` is where it reads its data again.
- **What several pages show has one store**, a global they observe: `LocalPacks`, `Arrangement` (how the list is ordered and grouped, and its icons), `FavoriteStore` (a heart is `pages::heart`), `Installs`, `MinecraftVersions`, `ModCatalog`, `Session`. No page reads or keeps its own copy; each store's module says how to use it. Whatever changes a modpack calls `LocalPacks::changed(cx)`. The user's note and tags are drawn and written by `pages::notes`. With the feature `launcher` there is `Instances` too (`instances.rs`): its `Op` is everything that is done to an instance, `play::face` is what every Play button does and shows, and a change to options goes through `Instances::change`, which keeps the last one while another is being saved. Who can play is in `instances::Players`, whose `name` hides a player in streamer mode.
- **One change at a time per target, never per page** (`ops.rs`). `InFlight<O>` is the only thing that runs an `Op`. Make its button with `ops::op_button` or `ops::opener`, and never disable or grey a button for another target's op. Two exceptions: Settings keeps the last change asked for and runs it after the one in flight, and the upload panel (`mod_uploads.rs`) disables all its actions while one runs. Test ops against a temp folder (see `ops_change_the_modpacks_folder`).
- **A pack's mods are one `ModCards`** (`pages/mod_cards.rs`), or where they can be changed the rows of `pages/entry_tabs/mods.rs`, and grids of mod cards take their columns from `pages::mod_grid`.
- **What is different between two modpacks is one `PackDiffView`** (`pages/pack_diff.rs`), whatever the two are.
- **Not every window is the app.** A game's log has a window of its own (`log_window`), where `app::in_window` answers `None`. A view that can stand there reaches pages through `app::go_to` and its like (`go_to_instance`, `go_to_modpack`, `search_for`), which bring the main window forward. So does a button of a snackbar, which stands in the window used last. A key that belongs to one kind of window goes through `app::in_active_window`.
- **One way in and out.** Closing goes through `tray.rs`; links arrive through `app::follow_messages` and are parsed by `quadrant_core::links`; what a notification says and whom it is for is core's `account::notice` to decide. Test a link by passing it to a sandboxed run, never by registering a scheme on this machine.
- **Anything clickable in the title bar sits inside `clickable`** (`app.rs`).
- **Nothing is installed whose minisign signature doesn't check out** against `updates::PUBKEY`. The updater itself is quadrant-host's `updates`; `updater.rs` is its gpui side.

## Releases and updates

- Don't change the app's identity, taken over from the Tauri app: product `Quadrant`, bundle identifier `dev.mrquantumoff.mcmodpackmanager`, binary `quadrant_next` (`quadrantmc` beside it), Linux package `quadrant`, Wayland app id and desktop file `quadrant_next` (in the Flatpak the bundle identifier, see `desktop_id()`). Installers, package upgrades, login items, link handlers and taskbar pins all key on them.
- Versions are `YY.MM.REVISION-stable` or `YY.MM.REVISION-preview.<n>` in `Cargo.toml`; the release tag is `v` plus that version, and CI refuses a tag that doesn't match. A stable version never gets a number, since no store takes a second package of the same `YY.MM.REVISION`: raise `REVISION`. A version's notes go into `dev.mrquantumoff.mcmodpackmanager.metainfo.xml`.
- Packages must install over the Tauri app's without new dependencies (its updater runs `dpkg -i`, `rpm -U` or the NSIS setup with `/P /R /UPDATE`). After touching packaging, run `scripts/package.sh` on Ubuntu 24.04 (a container does; the packages need the glibc they were built with), then `scripts/takeover-linux.sh dist`; CI's `takeover.yml` covers Windows and macOS.
- Never call the production `add_updates` endpoint, create tags or releases, or set secrets by hand (DEVELOP.md, "Releasing"). GETs to the production updates endpoint are harmless.
- Test updates with `scripts\update-e2e.ps1`, never against production.
- Set `QUADRANT_NATIVE_NO_DIALOG` whenever a test or script starts the app, run the Windows exe through a pipe or redirection (`console.rs` says why), and never start it with bad arguments just to see the error dialog.
- A window that only needs to exist in a test must not take the user's focus or screen: set `QUADRANT_NATIVE_BACKGROUND`, hide the console and move it off-screen, as `scripts\update-e2e.ps1` does.

## Look

- All visual tokens live in `theme.rs`. Views read `theme::palette().<role>` at render, never a hex value or a stored color, so a theme switch repaints everything. A label on a colored fill takes that fill's `on_` color (`on_primary`, `on_positive`, ...), or `on_accent` where it has none, never `text`. Corners come from `theme::radius*`, a card's fill from `theme::card`, a text field's or picker's from `theme::field`. Text is in the theme's font without being told to, and a title is a `widgets::heading`; no view names a font family. What a game printed is in `fonts::in_log_font`. A theme's own font files go through `fonts.rs`, which refuses letters that would crash the text system or fill the memory. Only the providers' brand dots and the switch knob are fixed. A new role means a `palette!` field and its value in every built-in theme (`assets/themes`), and a line in `theme::FOLLOWS` when themes that lack it should take another color for it. The Quadrant theme's look is settled: a change for the other themes must leave its pictures as they are.
- The app's own widgets are in `widgets/`, and `theme.rs` depends on none of them. One that belongs to some page is with that page. A new shade of an existing button is a `Tone`, not another function. What answers the pointer is a `widgets::Button` or goes through `widgets::glow`, which blend between two `theme::Colors`; never add a `.hover` or an `.active`. Read `widgets.rs` before you use one of gpui-component's.
- A setting is declared once, in core's `settings.rs`, and read with `host.setting(&settings::NAME)`, so its key and default aren't repeated here. One that is on or off gets a row of `toggles!` in `pages/settings.rs`.
- Icons are `MdIcon`. Add one by listing it in `scripts/extract-icons.mjs` and the `md_icons!` table in `assets.rs`.
- Durations, springs and curves live in `motion.rs`, as shares of the theme's. A view names a `motion::Play` and hands its element to `entering`, `arriving`, `gliding` or `lively`, a grid's cards to `Entrance`, or the new rows of a list to `Coming`; it times nothing itself, which the test `only_this_file_times_a_motion` checks. The module's docs show each of them in use.
- A dialog is a `dialog::Ask`, or `Ask::show` when there is nothing to confirm, and one about something of the launcher is `of_launcher` too, which closes it when that is hidden.
- The spinners are `widgets::circular_progress` for a page, `widgets::spinner` for a line of text, and gpui-component's only in a button.
- Strings go through `i18n::t`, `t_with` and `t_count`, and a new key goes into all of `locales/{en,uk,tr}.json`. A string kept across frames (an input's placeholder) observes `Prefs` to follow a language change; a fixed select choice is `Choice::translated`.
- Addresses from provider data, the news feed and shared packs aren't trusted. A remote image is `remote_images::img(url, draw)`, never a bare `img(url)`; `draw` puts a placeholder where it gets no image, and fades the image in by the share it gets. A list of pictures from this computer's folders reads them through `local_images::LocalImages`, since a bare `img(path)` keeps each one in full size for good. An address opened in the browser goes through `web::open_external`, never `cx.open_url`.

## Tests

See **[TESTING.md](TESTING.md)** for the full strategy. Quick reference:

- **Rust**: `#[cfg(test)]` modules live next to the code. Run `ETERNAL_API_TOKEN=dev cargo test --workspace` (`quadrant-core` alone compiles credential-free). DI is via `&impl SettingsStore/SecretStore/EventSink` port params, so tests pass hand-rolled fakes; I/O uses `tempfile`; HTTP uses `httpmock` against the test-only `QUADRANT_TEST_*_API_BASE` / runtime `QUADRANT_API_BASE_URL` seams (provider tests start a `ProviderServer`, account tests lock their module's test mutex).

When you change something, run the tests and add coverage for new logic — don't consider a change verified by a successful build alone.

## Screenshots and frame times

- A check that doesn't need a real window is a `#[gpui::test]` on `test_app`, since CI doesn't run the harnesses. The host answers in any order and as late as it likes, so such a test never goes by what is already there: `test_app::click` and `press` wait until the app has all it asked for, `wait_for(cx, .., has_answers)` does before anything else, and `show_local` keeps the modpacks it makes up from the next real read. `Backend::start` is for what these must not wait for. How to add a picture is in `harness/screenshot`.
- On Linux take pictures with `scripts/screenshots-linux.sh`; a bare `--screenshot` fails there.
- The target is a frame every refresh, at least 120 a second. `scripts/perf.sh`, on Windows `scripts\perf.ps1`, is the ruler, and its scenarios, durations and dropped-frame rule are frozen. Read `harness/perf.rs` before you measure or judge a change by it.
- Don't use `-Placement visible` without asking the user first: it takes over their screen.
- No view may be `cached()`: the harness would miss its frames.

## Agent skills

### Issue tracker

Issues live as GitHub issues on `QuadrantMC/quadrant` (upstream — `origin` has issues disabled, so always pass `-R`). See `docs/agents/issue-tracker.md`.

### Triage labels

The five canonical triage labels, unrenamed: `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `CONTEXT.md` + `docs/adr/` at the repo root (neither exists yet; created lazily). See `docs/agents/domain.md`.
