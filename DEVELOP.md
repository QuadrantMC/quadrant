# Developing Quadrant

Quadrant is built with [GPUI](https://www.gpui.rs) and [gpui-component](https://crates.io/crates/gpui-component). In 27.1.0 it replaced an app built with Tauri. That one's last stable release is on the branch `tauri-26.12`.

Its backend is the `quadrant-host` crate. It has taken over the Tauri app's identity: the data folder (`<data dir>/dev.mrquantumoff.mcmodpackmanager`), the bundle identifier, the binary name, the installers and the update feed. So it installs over the Tauri app and keeps its settings, modpacks and account.

Every page works: Apply (with Quadrant Share, and Quadrant Sync once signed in), Current modpack, Search and mod install, Resource packs and shaders, Account and Settings. The title bar's bell opens the notifications panel, and closing the window hides it in the tray (see "Tray").

A data folder that starts empty shows an introduction to modpacks, applying or playing them, Search and Quadrant ID (`src/oobe.rs`). One that already had settings skips it. The first time friends are shown, another introduction covers adding them and, while playing together is shown, how a connection goes through Quadrant's server or directly. Both can be opened again from Settings. Screenshot, perf, tests and a background start leave them out.

On the Current modpack page, Update looks for newer versions of the pack's mods and lists the ones that have one. Each can be updated on its own. Update all opens one dialog with a tick for each mod, then updates the ticked ones four at a time. It goes on when one fails, and says at the end how many were updated, or which weren't and why. An updated mod leaves the list, and after the last one the page shows all the mods again, as Back to the mods does at any time.

Through 27.1.0-gpui-experimental.8 this app was Quadrant-Native, a separate app with its own update channels, `gpui-preview` and `gpui-experimental`. Some names in the code and its environment variables (`QUADRANT_NATIVE_*`) still say so.

## Build and run

Rust through [rustup](https://rustup.rs), which installs the version `rust-toolchain.toml` pins, for CI too.

On Linux the app runs on Wayland and X11; both GPUI backends are compiled in, and GPUI picks the session's.

```sh
cargo run              # debug build
cargo build --release
cargo test
```

The default build needs `ETERNAL_API_TOKEN`, the CurseForge API token, at compile time. Without one, build with `--no-default-features --features launcher`, which leaves CurseForge out. Quadrant ID, Quadrant Share and telemetry pick up `QUADRANT_OAUTH2_CLIENT_ID`, `QUADRANT_OAUTH2_CLIENT_SECRET` and `QUADRANT_API_KEY` at compile time when they are set, as the Quadrant CLI does. Games are shown in Discord under the name of Quadrant's own application there, whose ID is public and in the source (`DISCORD_APPLICATION_ID` in quadrant-host). `QUADRANT_DISCORD_APP_ID` at compile time puts another in its place.

At startup the app refreshes the Minecraft version list in the background and, when data collection is on in Settings, sends the usage report. Only an interactive run on the user's own data folder with `QUADRANT_API_KEY` built in reports usage: a `--data-dir` sandbox, screenshot, perf and `QUADRANT_NATIVE_BACKGROUND` runs never do.

### Features

| Feature | What it adds |
|---|---|
| `curseforge` | CurseForge support in the backend, on by default. Needs `ETERNAL_API_TOKEN` at compile time. |
| `launcher` | Minecraft accounts and starting the game, in the app, the host, core and `quadrantmc`. On by default, and in every release, but hidden until the account has it: see "Rollouts". |
| `screenshot` | `--screenshot <dir>`: renders every page and its main states to PNGs and quits. The window stays hidden, so clicks can't reach it, and it runs without the Quadrant ID client and API key, so it never signs in, syncs or shares. It reads GPUI's scene, not the screen. |
| `updater` | The self-updater (see "Updates"). Release builds turn it on; dev builds leave it off. |
| `perf` | `--perf <scenario\|all> --perf-out <dir> [--perf-runs <n>]`: drives a maximized window through fixed scenarios and records every frame's time. Needs `--data-dir` and `--mc-folder`, and runs without credentials. Windows, where it ignores real mouse and keyboard input, and Linux. `--perf-rate <Hz>` sets the refresh rate to keep up with. |

### Pointing it somewhere else

| Flag | Environment variable | Default |
|---|---|---|
| `--data-dir <path>` | `QUADRANT_GPUI_DATA_DIR` | `<data dir>/dev.mrquantumoff.mcmodpackmanager` |
| `--mc-folder <path>` | `QUADRANT_GPUI_MC_FOLDER` | the `mcFolder` setting, else the platform's `.minecraft` |
| `--noupdater` | | the updater runs in installed release builds |
| `--debug` or `--log` | | quiet: no console on Windows, info-level logs |
| `--autostart` | | the window opens; with it the app starts in the tray, as its login item launches it |
| a link, such as `modrinth://mod/sodium` | | open it (see "Single instance and links") |

On Windows the exe is a GUI app, so starting it from the Start menu, the installer or Explorer opens no console window. Its output still reaches a parent that pipes or redirects it: `cargo run`, `Start-Process -RedirectStandardError`, or a PowerShell pipeline such as `& $exe ... 2>&1 | ForEach-Object { "$_" }`, which also waits for it and sets `$LASTEXITCODE`. A bare `& $exe ...` in PowerShell, or `cmd /c`, neither waits nor shows the output. `--debug` (or `--log`) attaches to the terminal it was started from, or opens a console of its own, and turns on debug logs for the app and the backend (unless `RUST_LOG` says otherwise); on Linux and macOS it only raises the log level. An error that stops the app before or while it opens its window goes to stderr, and on Windows also to a message box when nothing reads stderr. Set `QUADRANT_NATIVE_NO_DIALOG` to keep it out of a dialog, as tests and scripts should.

Flags win over the environment. The host saves `--mc-folder` as the `mcFolder` setting of the data folder in use, so the app refuses `--mc-folder` without `--data-dir`: it would otherwise change the installed app's setting. A `--data-dir` also gets its own Quadrant ID sign-in in the OS keyring, so a sandbox starts signed out and never uses the installed app's account.

Applying, creating and deleting modpacks changes the Minecraft folder. Try things against the sandbox instead:

```bash
scripts/sandbox.sh /tmp/box   # on Linux, with the same kinds of things in it as below
cargo run -- --data-dir /tmp/box/data --mc-folder /tmp/box/mc
```

```powershell
scripts\sandbox.ps1   # under %TEMP%\quadrant-gpui-sandbox: two fixture modpacks (one applied), packs, two Prism Launcher instances (one with Alpha Pack applied)
cargo run -- --data-dir "$env:TEMP\quadrant-gpui-sandbox\data" --mc-folder "$env:TEMP\quadrant-gpui-sandbox\mc"
cargo run --features screenshot -- --data-dir "$env:TEMP\quadrant-gpui-sandbox\data" --mc-folder "$env:TEMP\quadrant-gpui-sandbox\mc" --screenshot "$env:TEMP\quadrant-gpui-shots"
```

Applying a modpack links `mods` to its folder. On Windows the link is a junction, which needs neither Developer Mode nor an elevated shell. Only a modpack folder in the network gets a symlink there, which needs one of the two.

Screenshot mode takes its pictures scene by scene, and `QUADRANT_NATIVE_SCREENSHOT_ONLY=<scene>` takes only one of them, such as `themes`; a wrong name lists them all. A scene that fails leaves the others alone, but the run then exits with code 1. The first scene, `title-bar`, also checks on Windows that the window controls take clicks while the rest of the bar drags: it sends the hidden window `WM_NCHITTEST` and fails the run on a wrong answer.

## Color themes

Settings' "Color theme" switches the whole window between Quadrant (the default), Dracula, Tokyo Night, Nord, Catppuccin Mocha, Vaporwave, Light, Gruvbox Dark, Ayu Dark, Launcher, which looks like the official Minecraft launcher, and Fluent and Fluent Light, which look like Windows 11. The choice is the `colorTheme` key, which settings sync carries; a theme another machine has and this one doesn't shows as Quadrant without changing the key.

Your own themes are JSON files in the data folder's `themes` folder. "Open themes folder" makes it, puts an `example.json` with every color in it while it has no theme, and opens it. A file looks like this; `mode` (`dark` or `light`) and `extends` (a built-in's id, Quadrant unless it says) are optional, and any color it leaves out comes from the theme it extends:

```json
{ "name": "Mine", "mode": "dark", "extends": "dracula", "colors": { "page": "#101010", "primary": "#ff79c6", "scrim": "#00000080" } }
```

Colors are `#rrggbb` or `#rrggbbaa`, under the names `example.json` lists. The folder is read again whenever Settings loads; a file that doesn't load is named under the picker with what is wrong with it. The built-ins are the same format, in `assets/themes`.

Some colors follow another one when a file sets only that other one, so a theme can start small: `card` takes `page`, `neutral` takes `surface`, `action` (See details and Update) takes `primary`, `divider` and `titleFill` take `control`, `titleBar` takes `chrome`, the labels (`onPrimary`, `onPositive` and the rest) take `onAccent`, and `onNeutral`, the label on the grey buttons, takes `text`. `FOLLOWS` in `src/theme.rs` lists them all. Some are see-through in Quadrant and add something where a theme gives them a color: `cardBorder` draws a line around cards, `chrome` is laid over the background of the rail and the title bar (`titleBar` sets the title bar apart), `disabled` fills buttons that can't be pressed, `railMarker` draws a bar at the left edge of the open page's button in the rail, `titleLine` a short line under the page's title, and `fieldBorder` a line inside text fields and pickers.

A theme has shapes too, taken from the theme it extends when left out. `corners` is how round everything is, from 0 (square) to 1 (Quadrant's), and `dividerWidth` is the width in pixels, 0 to 8, of the line beside the rail and under the title bar. `bevel`, 0 (Quadrant's) to 4 pixels, gives cards and the rail's buttons a light edge at the top left and a dark one at the bottom right; the open page's button has them the other way round, as if pressed in. All other buttons stand on a darker lip three times as high, and sink into it when pressed. `backgroundGradient` runs the window's background from `page` to a second color; `angle` is in degrees, 180 (top to bottom) unless it says:

```json
{ "name": "Dusk", "corners": 0.4, "dividerWidth": 1, "backgroundGradient": { "to": "#4a1259", "angle": 165 }, "colors": { "page": "#1a0b36", "cardBorder": "#ffffff14" } }
```

`fonts` gives a theme its own fonts. `text` and `heading` each list 1 to 8 font files that lie beside the theme's file, one per weight; a weight that has no file is drawn with the nearest one. Headings are the page's title, the titles of dialogs, those on the account, settings, installed content and Apply pages, and the name of an open or applied modpack. `uppercase` puts them in capitals. A file that sets `text` and not `heading` has its headings in `text`:

```json
{ "name": "Typed", "fonts": { "text": ["Mine-Regular.ttf", "Mine-Bold.ttf"], "heading": ["Mine-Display.otf"], "uppercase": true } }
```

Instead of files, `text` and `heading` can each name 1 to 8 families that may be installed. The first one the system has is drawn with, and Inter where it has none of them:

```json
{ "name": "Windows", "fonts": { "text": { "installed": ["Segoe UI Variable Text", "Segoe UI"] } } }
```

The files are TrueType or OpenType fonts (`.ttf`, `.otf`) of at most 10 MB, not collections (`.ttc`), web fonts (`.woff2`) or variable fonts. Quadrant draws every letter once before it uses them, and refuses a font with one that is too large (32 times the font size) or too complex. A file that was changed shows when Settings loads again. A heading with a letter its font lacks is drawn in the text font as a whole, and a letter the text font lacks comes from Inter on Linux, and from a font the system has elsewhere or when Inter lacks it too. `src/fonts.rs` does this.

"Font" in Settings puts an installed family in place of both fonts of whatever theme is shown (the setting `font`). "Log font" (`logFont`) is what logs are in, by default the system's monospace font: on Linux the fixed-width font set in Plasma or GNOME, which the settings portal tells, else what `fc-match monospace` answers; on Windows Cascadia Mono or Consolas; on macOS SF Mono or Menlo. It is looked for once, in the background, at the start (`src/fonts/monospace.rs`). gpui draws a family it doesn't know in a proportional font, so a family is only used after a look whether it is here. Both settings stay on this computer, and one that names a font that isn't installed is kept and ignored.

`animations` says how a theme moves. The times are in milliseconds, 0 to 1000, and 0 turns that kind of animation off. What is left out comes from the theme it extends; these are Quadrant's:

```json
{ "name": "Calm", "animations": { "hover": 120, "glide": 240, "enter": 350, "leave": 200, "bounce": 0.5, "travel": 24 } }
```

`hover` is how long a button or a card takes to answer the pointer and a press, `glide` how long something takes to its new place, as a switch does, `enter` how long a page takes to come in, and `leave` how long something takes to go. Smaller things take a share of a page's time. `bounce` is how far things pass their place before they rest, from 0 (not at all) to 1, and `travel` how many pixels a page moves as it comes in, 0 to 64; at 0 it only fades.

A theme can also let the desktop show through the window. `backgroundOpacity` is a number from 0 (invisible) to 1 (opaque, the default), and `backgroundBlur` is what the system makes of what shows through: `none` (the default), `mica`, `micaAlt` or `acrylic`. An opaque background hides the blur, so set both:

```json
{ "name": "Glass", "extends": "nord", "backgroundOpacity": 0.7, "backgroundBlur": "mica" }
```

Only the window's own background turns see-through; panels, cards and text keep their colors, which take an alpha of their own as `#rrggbbaa`. Mica needs Windows 11 22H2, and an older Windows shows Acrylic instead. macOS and Linux have neither, so any of the three is the system's own blur there, on Linux where the compositor has one. With `"backgroundFallback": "solid"` the background is opaque instead wherever there is no Mica, as in the Fluent themes. `src/platform/backdrop.rs` does this.

## Tray

Closing the window keeps Quadrant running in the tray, Quadrant ID's background work included; a left click on the icon brings the window back, and its menu has Show/Hide and Quit. The window comes back as it was, searches and half-filled forms included. On Linux the icon is a StatusNotifierItem (KDE, and GNOME with the AppIndicator extension), and since Wayland can't hide a window, `src/platform/hideable.rs` destroys the system's window and opens another behind the same GPUI window. Where no tray is available, closing quits. Screenshot, perf and `QUADRANT_NATIVE_BACKGROUND` runs never add the icon. Only the main window waits there: a game's log in a window of its own stays open, and quitting closes it.

While a game runs that this Quadrant started, quitting asks first, since the log, the notice of a crash and the command after the game are lost with it (`src/while_playing.rs`). The user can also have Quadrant wait in the tray or quit by itself once a game runs, and open the game's log. While the log has a window it waits in the tray instead of quitting. It doesn't quit while another game or a download goes on, and never in the Flatpak: each of its starts has process numbers of its own, so the next Quadrant couldn't find the game.

## Single instance and links

One app runs per data folder, and this app and a Tauri app still installed count as one: both claim the same socket through quadrant-host's `single_instance`. A second launch of either hands its links to the running one over a local socket (a named pipe on Windows) and exits; the running one comes back from the tray, unminimized, centred (Windows only: gpui can't move a window on macOS, and Wayland leaves it to the compositor) and in front, then opens them. The socket's name hashes the home folder and the data folder, so a `--data-dir` sandbox runs beside the real app. Screenshot and perf runs don't take part. An app that starts its successor (an update) lets go of the socket first, and the successor, marked by `QUADRANT_LAUNCH=handoff`, waits to take it over rather than handing its links back.

The links it opens (`crates/quadrant-core/src/links.rs`, with its tests): `modrinth://mod/<slug>` (also `resourcepack` and `shader`, and a wrapped `modrinth://https://modrinth.com/...`), `curseforge://install?addonId=<id>[&fileId=<id>]` and `quadrantnext://modrinth|curseforge?modId=<id>[&fileId=<id>]` open the mod's install page on Search, installing that file when there is a `fileId`; `quadrantnext://modpack?code=<code>` and `https://usequadrant.dev/modpack/<code>` open the Quadrant Share import on the first page, Apply or Play; `quadrantnext://modpack?name=<name>` shows the mods of the modpack of that name on this computer; `quadrantnext://login` finishes a Quadrant ID sign-in whose state matches. They arrive as arguments at launch, from a second launch, and on macOS through the system's open events. The packages register the three schemes: the NSIS setup under `HKCU\Software\Classes`, the .app's `CFBundleURLTypes`, and the desktop file's `x-scheme-handler` MIME types. To try one without registering anything, pass it to a sandboxed run: `cargo run -- modrinth://mod/sodium --data-dir ... --mc-folder ...`.

A shortcut to a game starts the app with `--play <instance>`, and one to a modpack with `--modpack <name>` after it, since modpacks can share an instance. That is no link, so no website can use it, and it is refused together with links. A running app gets it as a message of its own kind. While the launcher is hidden it only opens the app.

## Proxy

quadrant-core's `proxy` decides for the whole process how each connection goes out, and `http::client_builder` is the only place a client is made, the image client and the updater's included; the notifications' socket asks `proxy::route` too. `system`, the default, takes the proxy of the system's settings on Windows and macOS and the usual variables (`HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY`, `NO_PROXY`) everywhere; GNOME's and KDE's own settings aren't read. A change counts for new connections, and one that is open serves to its end. Addresses of this computer are always reached directly, which the browser sign-in needs. If the proxy can't be reached, nothing goes past it.

The setting `proxy` has no password: that is in the keyring, together with the proxy and the name it is for, and no other proxy gets it. Neither is ever synced. The tunnels for playing together don't use the proxy. Neither does Minecraft, since Java and the game's own network code each have ideas of their own about it.

## KRunner

On KDE Plasma, KRunner and the application launcher find what Quadrant has. Typing part of a modpack's name lists the modpack. `modpack` or `quadrant` and then a name, Minecraft version or loader searches the modpacks as the app does, and `mod` and then a name searches the providers enabled in Settings. Only that last form sends anything typed to Modrinth or CurseForge. Enter opens the match in the app, and a modpack that isn't applied has a button that applies it, unless the user only plays in Quadrant.

`quadrantmc krunner` answers over D-Bus (`crates/quadrant-cli/src/krunner.rs`). The deb, the rpm and the AUR package install the two files in `packaging/linux/krunner`: the plugin file KRunner reads, and the D-Bus service file that starts the command on the first search. It quits after a minute without one. The words after `krunner` in the service file are the command that starts the app, which the AUR package changes as it does the desktop file's `Exec`. An AppImage installs no files, and the Flatpak leaves these out, so neither has it.

To try it from a build, put both files under a scratch folder's `krunner/dbusplugins` and `dbus-1/services`, point `Exec` at `target/debug/quadrantmc --data-dir ... krunner <command>`, and start `krunner` in a `dbus-run-session` with that folder first in `XDG_DATA_DIRS`.

## Rollouts

A release can contain a feature that only some accounts see. The first is `launcher`: the Play page, which is the Apply page without it, playing, the Minecraft accounts, their settings and `quadrantmc`'s `minecraft`, `instance`, `world`, `server`, `screenshot`, `datapack`, `modpack server` and `modpack export-server`. Who has it is set on Quadrant ID's admin page, through groups and for a share of everybody, and the account that the API answers with names it in `features`. What everybody has, `GET /api/v3/features` says without a sign-in. Names that a build doesn't know are ignored. `social` is friends, and `p2p` is playing together, which needs `launcher` and `social` as well (`crates/quadrant-host/src/features.rs`). `social` works in a build without the Cargo feature `launcher`. Unlike `launcher`, the API refuses both to an account that doesn't have them, and nobody has them while signed out. This decides what Quadrant shows and is no security barrier: anybody can build Quadrant with it shown.

`crates/quadrant-host/src/launcher/gate.rs` decides what there is of the launcher (`LauncherAccess`: `Hidden`, `TurnedOff`, `NeedsQuadrantId` or `Shown`), for the app (`src/launcher.rs`), `quadrantmc` and the host itself:

- It is shown to an account that has it, and while a game or an install of an instance is under way, whichever Quadrant process started it. So taking it back hides it at once, except from somebody who plays: then it goes when the game ends. When another process is done, the app notices within seconds, also while signed out. Whether one has started something it looks every 5 minutes.
- Signed out, it is hidden until everybody has it. Then it is there but needs a Quadrant ID: the host refuses to play, install and make instances, a demo too (`ErrorCode::QuadrantIdNeeded`), and the app asks people to sign in where Play would be. What people already have stays theirs: worlds, folders, logs, export, delete and stopping a game work. Once somebody signs in, only what their account has counts, and giving it to fewer than everybody hides it from the signed-out again.
- Before a server said anything, it is hidden.
- Hidden, Quadrant looks and acts as a build without the feature. It contacts none of the launcher's servers. Only the sign-in is the same for everybody: it always asks for `minecraft:access`, so that nobody has to sign in a second time when they get the launcher. Instances stay on the disk, and are back when it is shown again. A modpack that is renamed or deleted still takes them along.

The last answer is in `config.json` with the sign-in it was for, and is never synced: `accountFeatures` for the account, `featuresOfAll` for everybody. A start begins with it, also without a network. Signing out or another sign-in forgets the account's.

A change arrives without a restart, within an hour while Quadrant runs. The app asks for the account when it starts, after each sign-in, whenever the Account page is opened and each time the access token is renewed, which is every 45 minutes with the tokens of today. The host asks by itself when the last answer is 55 minutes old, and looks at that every 5 minutes. Signed out, the host asks what everybody has when the app starts, when somebody signs out, and as often as for an account. To see a change at once, open the Account page. `quadrantmc` asks before a command of the launcher or of friends if the last answer is that old or said no.

A debug build shows a feature whatever the server says with its name in `QUADRANT_FEATURES`, which takes several separated by commas: `QUADRANT_FEATURES=launcher,social,p2p cargo run -- --data-dir ...`. The API still refuses what the account doesn't have. A release build ignores it. Tests set `QuadrantHostOptions::features` instead. `scripts/screenshots-linux.sh` takes the pictures of what a release shows at first, and with `QUADRANT_FEATURES=launcher` those with the launcher. What the signed-out see once everybody has it is the scene `sign-in` among them, and `test_app::open_to_everybody` in a test.

### Before a build with the launcher is released

Its sign-in asks Quadrant ID for the scope `minecraft:access`, and the API refuses a sign-in that asks for a scope its client may not have. All of this is done for Quadrant's own server. For another one, before anybody signs in to it:

1. Run the API's migrations with `cargo migration up`.
2. Deploy the API with `MINECRAFT_TOKEN_KEYS`, and with `http://localhost:4000` to `4005` among the redirect URIs of its Entra app.
3. Deploy the website, whose admin pages offer the scope and the rollouts only from then on.
4. As an administrator, add `minecraft:access` to the allowed scopes of the Quadrant client. Before this step nobody can sign in, whether they have the launcher or not.

Whoever signed in with a version up to 27.1.1-preview.6 may have a token without the scope. Everything else works for them, and the card of the Minecraft accounts asks them to sign in once more (`MinecraftError::SignInAgain`).

## Playing together

Only while it is shown (see "Rollouts"). Somebody opens a world to LAN, lets friends in, and they get the same modpack and start straight into the world, without anybody setting up their router. `quadrant-host`'s `play_together` does all of it, and its module docs say how:

1. `follow_worlds` hears the announcements that Minecraft sends to `224.0.2.60:4445` and keeps those from this computer. A world is a running instance's if its `latest.log` says that it opened that port. A firewall such as ufw keeps a computer from hearing its own games, so a port in the game's log that nobody was heard of on for 3 seconds counts as well, and the world has the instance's name then. Nothing leaves the computer until the user hosts one.
2. `host_world` opens a session at the API (`/api/v3/play`), and with the key made for it a tunnel at the relay (`play-relay` in quadrant_api). The relay's port leads to a tunnel server of Quadrant's own on `127.0.0.1`. That one lets in the keys of accepted guests alone, and only to two ports: the world's and the modpack's.
3. `join_world` sends a new key and waits until the host says yes. The guest's tunnel goes through the relay to the host's key, unless both agreed to connect directly (see below), and either way the relay can't read it or pass for the host. The modpack (`play_together/pack.rs`) always comes through the relay, and is as untrusted as a shared one.
4. `play_joined_world` installs the modpack, or finds the one from the last time with that host (`playedTogether` in config.json), and starts the game into a port on `127.0.0.1` that leads to the world. If the user changed that copy since or turned a mod off, the plan says so first (`PackHere::Changed`), because the change is lost. An instance that the user made something else of isn't used again. The tunnel lives as long as the game.

The host's Quadrant says every 20 seconds that it is there; without that the API ends the session after 90. Notifications only make both sides ask sooner, and nothing depends on one. While the API says nothing, the last list of guests holds for 10 minutes, as it does at the relay; after that nobody is let in until it answers. A guest whose way failed keeps their place at the API while the dialog offers another try, since an invitation works once. One way follows the other, so that no late goodbye ends the next. Without the relay, games that go through it lose their connection, and both sides try it again until it is back, at least every 15 seconds. Each deploy of the API does that when the relay runs in its process, as it does by default. The tunnels are [mjolnir](https://github.com/mrquantumoff/mjolnir)'s. Quadrant and the relay don't have to use the same version of it: those within 1.x they work with each other, and with 0.6.

In the app, `src/social.rs` knows whether friends and playing together are shown, and everything that is about them asks it. Once they are hidden, their page, their dialogs and what was loaded go at once, and nothing asks the API for them.

- The page Friends (`src/pages/friends.rs`) has the requests, the friends with what they play, and who is blocked. It asks again every 30 seconds while it is open, since nothing tells what friends play. The user's own open worlds and the friend's world they are in are above that, so that there is always a way back to them, and so is a field that takes a code or a link.
- A world that opens is offered to friends by a snackbar, for a minute because the game is in front of it at that moment, and by a button on the page of its modpack or Minecraft. The snackbar goes with the world. The host's dialog is `src/play_together/host.rs`. Before the first world somebody hosts or joins, a question (`src/play_together/way.rs`) asks how they want to connect, and nothing about it is sent until they answered. Which question it is depends on the host's privilege `relay` (see "Without the relay").
- The guest's dialog (`src/play_together/guest.rs`) opens from a notification, the Friends page or a link. A link asks first, since anybody can make one and the host learns who the user is. Nothing is installed before its one button is pressed. To cancel it is to leave the world, except once the address was copied for another launcher: then the way in stays until the user leaves.
- Streamer mode shows people as "Person 1" and hides the code (`src/social/person.rs`).
- The scene `friends` takes the pictures, with made-up friends and worlds: `QUADRANT_FEATURES=launcher,social,p2p QUADRANT_NATIVE_SCREENSHOT_ONLY=friends scripts/screenshots-linux.sh <dir>`.

`play_together/tests.rs` lets two Quadrants play through a real relay in the process, with a made-up API and games. `play_together/tests/live.rs` does it with the API and the relay of a quadrant_api checkout and a server of Minecraft, in about three minutes on Linux. `WITHOUT_RELAY=1` does it with a host who doesn't have the privilege `relay` at first:

```sh
scripts/play-together-linux.sh ../quadrant_api <server.jar of 1.21.1> <java 21> <new folder>
```

Run it after a change to what the app, the API and the relay say to each other.

### Direct connections

A host and a guest who both agreed connect without the relay between them, and then see each other's IP addresses. Nobody else may learn one through Quadrant, so check every change here against that.

- **The agreement** is the setting `playDirectly`, or a yes for one world that only works directly (see "Without the relay"). The setting is unset until the user answers the question, and unset counts as no. Signing in to a Quadrant ID, the same one included, unsets it, since somebody else may be at the computer now. It isn't synced, since it is about this computer's network. It is read once, when the user hosts or joins, so a change counts from the next world.
- **Who agreed sends an ID**, `endpoint_id`, with the session or the join. It is the public half of an [iroh](https://docs.rs/iroh) key made anew for each world and each join, and no IP address. A guest's new mjolnir key needs a new ID too, or the API takes it for no agreement. The API answers with `direct`, and gives the guest the host's ID only if both sent one and the guest is accepted. Nobody binds an iroh endpoint without `direct`. It is also null when the server has direct connections turned off.
- **The relay helps them find each other**, on the port it has anyway: 7780, over TCP for iroh's relay protocol and over UDP to tell each side what its address looks like from outside. It is the same program on the same server, and `direct` has its URL and its certificate, the only one the app trusts there. Everything else that iroh would ask for by itself is off: n0's public relays, looking up addresses, and public DNS servers.
- **The guest looks for the way** in the background, as soon as they are in and the modpack's offer is there, and again after a game. Who starts the game waits for it until 8 seconds after that began. Then the game goes directly if iroh's selected path is an IP address, and through mjolnir's way at the relay if not. A game stays on the way it began on, with one exception: when the direct connection ends, the same local port leads through the relay, so joining again in Minecraft works. A path that only breaks is moved to iroh's relay protocol after up to 15 seconds, and back once a direct one is found.
- **The host** has one endpoint that mjolnir serves beside the relay's tunnel. If it can't be bound, hosting goes on without it. The host isn't told which guest is connected directly. The guest sees which way the game goes, in their dialog and on the Friends page while they play.
- **Both ways end at the same tunnel server** with the same keys, so a guest who is taken out is cut off at once on either.
- **Older versions** know nothing of this. An app without it, or an API without it, leaves everybody on the relay.

Two endpoints that are connected tell each other their addresses, before mjolnir knows who it is. That is why `play_together/direct.rs` is the only place that binds one. Nothing made of `Endpoint::addr` may leave the process, and the lines that iroh and its parts log are left out of the log whatever `RUST_LOG` says (`WithoutAddresses` in quadrant-host's `lib.rs`), because they name addresses.

Known and accepted:

- Whoever finds the host's UDP port by scanning can connect to the endpoint without its ID and be told the addresses in the home network. Only a host who agreed has that port, only while they let others in, and nobody gets into the world that way.
- iroh doesn't give the router's port back, so it can stay open for up to two hours after the world is closed. Quadrant no longer listens there.
- A guest who blocks the host no longer agrees, but a direct game that runs goes on until they leave. Losing their place would tell the host.
- Who was taken out keeps the address they saw.
- The relay asks the API about the connection of an endpoint every 60 seconds. Until then, who loses a privilege keeps it, and the host's tunnel server still decides about the world.
- Only iroh's newest minor version gets security fixes, so follow its releases, here and in quadrant_api.

#### Without the relay

Whether the relay may carry the game of a world is up to its host's privilege `relay`, and changes while the world is open when that does. The API says it as `relayed` in every answer about a session or a join. If it is missing or null, as from an API without the privilege, it counts as yes.

- **Before anything is sent**, `look_at_play` asks the API, which writes nothing and tells nobody. Whoever never answered how to connect gets the usual question if the relay may carry the game, and otherwise the one whether to play directly in this world. That one comes each time unless they tick that it is for always, which is the only thing about it that changes the setting. Whoever said no to direct connections isn't asked before, but once the API refuses the world or the join with `play_direct_only`. If the API can't be asked, nothing is opened or joined, and the dialog offers to try again.
- **The guest's `Door`** is made without the relay's way, so no mistake in its logic can take it. It looks for a direct way for 45 seconds, with a new connection every 10, and its local port opens only once one is there. Then the error is `PlayNoDirectWay`, and they can try again. If a direct way is gone for 5 seconds, the game's connection ends, the dialog says that it is lost (`WayTaken::Lost`), and the same port opens again once it is back.
- **The host's tunnel server** opens the world's port only to who comes over iroh, and the modpack's to everybody who is let in. So a guest with another version can't get the game through the relay either. A host who has no endpoint ends the world with `PlayNoDirectWay`.
- **When it changes,** both sides follow what the API says next. If the relay may no longer carry the game, who plays through it is out with `PlayDirectOnly`. The session of a host who didn't agree is over, and opening the world again asks. A direct game goes on either way.
- The relay gives such a world a low rate, which is enough for the modpack's list and for iroh to find the way.

`scripts/play-direct-linux.sh <new folder> [case]` tests direct connections between two homes that are only in this computer, behind routers that drop packets, block UDP or lose the way. It builds the relay from `../quadrant_api`, or from `API_CHECKOUT`. Run it after a change to `direct.rs`, `tunnel.rs`, or the version of mjolnir or iroh. Its cases `only-*` are of a world whose game the relay may not carry. It can't show how real routers, mobile networks and the Windows firewall behave.

## Minecraft accounts

Only while the launcher is shown (see "Rollouts"). Signed in to Quadrant ID, the Account page has a "Minecraft accounts" card (`src/pages/account/minecraft.rs`). It isn't there while signed out, or when the server has Minecraft accounts turned off or is from before them. While they are off, connections that exist are still shown and can be disconnected, and nothing else. Someone whose sign-in is from before Quadrant asked for the scope is asked to sign in again instead, unless it is off.

Connect opens Microsoft's sign-in in the browser and waits for it for up to five minutes. Cancel, signing out or another Quadrant ID ends the wait; a Quadrant ID that can't be reached for a moment doesn't. The dialog before it offers a Minecraft password, off unless chosen, and then also "Ask for the password every time on this computer", which takes effect once the connection is made and counts for every account. A password under 8 characters gets a note and is accepted.

Each connected account has a row with the player's head and name and whether a password protects the saved sign-in. The round button before it makes it the default one, which plays wherever no other one is chosen. What it needs is a button in the row, and the rest is in its menu:

- Check renews the sign-in with Microsoft and Minecraft, even while a session is good. Where the password is asked for every time, it takes the password. It is the row's "Try again" while the player's name is unknown.
- A computer that doesn't have the key yet offers Unlock, and so does one whose key is from before another computer changed the password. The dialog stays open after a wrong password or a lost connection.
- "Add a password" and "Connect again" both go through Microsoft again. Connecting again is also the way out of a forgotten password, and says so when the new connection would lose the password it had. The sign-in has to be to the same Minecraft account. Otherwise it is refused, the old one stays as it was, and its row says that nothing was changed. Only an account that nobody knows the player of can't be compared: without a password the new sign-in replaces the old one at once, whoever it is, and one without Minecraft leaves neither.
  - With a password, Quadrant sees whose the sign-in is before it stores it under the same connection.
  - Without one the API stores it before that, so it becomes a second connection for a moment. Another player's is disconnected again. Once the API is told that it is the same player's, it deletes the older one and gives the new one its place in the list and the default. If only this computer knew whose the old one is, it tells the API that before the browser opens. If the API has yet another connection of that player, telling it would delete that one, so it waits for the new sign-in.
  - The new connection has another id. What was opened with the old one, such as the player's skins or the question whether to disconnect, finds the new one by it, also when another computer connected the account again.
  - If Quadrant ends in between, or the API can't be told, both are there. The new one has no name yet, and its "Try again" does the rest.
  - With 10 connections there is no room for the second one. The app then says to disconnect the account and to add it again.
- Changing the password and turning it off take the current one, whether or not this computer is unlocked.
- Disconnect asks first, because it is for all computers, and waits while something else is done to the account.

A failure is told in a snackbar. One that needs something from the user, such as making an Xbox profile, also stays in the row until something works or another computer changes the connection. Why an account couldn't be connected stays as long, or until the next try. When Microsoft no longer accepts the sign-in, only connecting again and disconnecting are left. Only a renewal finds that out: a check, unlocking, or a new session. The server remembers it for the other computers, except for a connection with a password, where it can't know.

What the server and the app each keep is in quadrant-core's `account::minecraft` and quadrant-host's `minecraft`. The scene `account` takes the pictures of the card and of the skins, with made-up accounts.

### Who plays

`PlayOptions::player` says which account a start is for, by the Minecraft UUID. Without one it is the instance's own (`account` in its `instance.json`), and without that the default one. An account that was chosen in either way and isn't connected any more is `MinecraftError::AccountGone`: Quadrant asks, and never plays as somebody else instead. For an instance's own account the dialog offers to play with the default one, which the instance then has from then on.

A session at Minecraft proves that the player owns the game. Quadrant keeps the name, the UUID and the time of the last one in the keyring, and plays offline as that player when the network is gone, or when the user asks for it (`PlayAs::offline`). Without such a proof on this computer, offline is refused (`NeverOnline`). Asked for with a proof older than 30 days, it gets a new one first. Where Minecraft or Quadrant ID can't be reached, the old one still counts. A refusal isn't an outage: only a host that doesn't answer, answers with a 5xx or limits the rate counts as unreachable. A refusal ends the start instead. When it means that the sign-in is no longer accepted or that the account doesn't own the game, wherever that comes up, the proof is forgotten, and with it playing offline. The same goes when another computer finds that out.

The user can also make up names to play offline with ("Add" on the Players card, `quadrantmc minecraft offline-name`). To `PlayOptions::player` and `instance.json` such a name is an account too, by the UUID that servers without account checks give it (`OfflineName::uuid`), but it only ever plays offline. Adding one and playing with it both take the proof above from any connected account, so nobody without the game gets to play. The names are in the keyring of this computer and are forgotten with the sign-in to Quadrant ID.

### Skins

"Skins" in a row opens a page (`src/pages/account/minecraft/skins.rs`) with the skins of this computer, which all accounts share, and the capes of that player. The library is the folder `skins` in the data folder: a PNG per skin with the skin's name, and `skins.json` with the width of the arms, the cape it was last worn with, and what each player was last seen in. A PNG that somebody puts there is a skin of the library too. A skin that Quadrant keeps because a player wears it is called "Skin", since the pictures of streamers show the library but not the name of the player. Everything works without a network except seeing what is worn and changing it.

- A picture is checked before it is kept or sent: at most 1 MB, a PNG of 64 × 64 or 64 × 32 pixels. What is sent is encoded anew from its pixels.
- What a player wears is in the library before anything is changed. If it can't be saved there, nothing is changed. It is recognized by a fingerprint of its pixels, so a PNG that was replaced by hand isn't taken for it.
- While a look is changed, the library can be used, except for the skin that is being put on.
- One look is changed at a time, over all of the user's Quadrants. A change isn't sent again by itself, whatever it failed with. After Minecraft's answer 429 none is sent for that player for five minutes, also after a restart.
- Pictures come only from `textures.minecraft.net`, without following redirects.

The user can have some of the skins kept with their Quadrant ID, which brings them to every computer and to the website. Core's `account::minecraft::cloud_skins` asks the API, `skins::cloud` decides what a sync has to do, and `skins::sync` does it. quadrant-host's `minecraft::synced` runs one at a time, for the account that is signed in.

- A synced skin is a picture, known by the SHA-512 of its pixels. So a file that was renamed by hand is still the same skin, and one with another picture is another skin.
- Nothing is uploaded by itself, because the library also collects what players wore. What the account has comes to every computer by itself.
- `skins.json` remembers under `cloud` what the account said at the last sync and what the skin was called here then. What differs from that was changed since. A name or a model that was changed in both places is the account's.
- A sync never deletes a picture from a computer. A skin that the account no longer has is an ordinary one from then on. One that is deleted in Quadrant is noted under `removed` until the account doesn't have it either, while a file that is only gone from the folder comes back.
- Signing out forgets all of this and keeps the skins. What is still noted under `removed` is deleted from the account right before that, for which it waits five seconds at most. If that fails, the account keeps the skin.
- An API from before synced skins answers 404 without `x-quadrant-error-code`. Then nothing about syncing shows (`SkinSyncError::Unavailable`).
- The page syncs each time it is shown and after every change to a synced skin, also when it was left meanwhile. The library is there without waiting for that. A change that comes while a sync runs has it done once more afterwards, since that one may have read the library already.
- A cloud on a skin marks it as synced, also before the server answers. How many are synced and the button for the skin that is looked at (`skins/syncing.rs`) come with the first answer. At the limit there is a sentence in the button's place. "Stop syncing" doesn't ask first, since no picture is lost.
- A sync that nobody pressed a button for says above the skins why it failed, with "Try again", and shows no snackbar. Where the server just can't be reached, it says that only to somebody who syncs a skin on this computer. A failed "Sync this skin" or "Stop syncing" is told in one.
- A sync can rename a skin while the user looks at it, and give the old name to another one. So everything that is done to a skin names its picture beside its file (`SkinRef`), and is done to the file that has the picture by then. The page finds the picked skin and the worn one in the same way, and what the question before deleting says follows a sync that ends under it.

## Launch at login

Settings' "Launch at login" registers the app through the `auto-launch` crate, the way the Tauri app did: a `Run` value under HKCU on Windows, a LaunchAgent on macOS, an XDG autostart desktop file on Linux, each starting it with `--autostart`, which opens it in the tray. The switch shows what the OS has, not a setting, and turning it off on Windows also removes Task Manager's `StartupApproved` note. A `--data-dir` run registers as `Quadrant-<key>` with its own folders, so a sandbox never replaces the real entry; `cargo test autostart -- --ignored` registers and removes a test entry.

## Instances

Only while the launcher is shown (see "Rollouts"). An instance is `instances/<id>` in the data folder: `instance.json`, the game folder `minecraft`, and `run`, which exists once it was played. What instances share is in `launcher`:

| Folder | What it holds |
| --- | --- |
| `versions/<id>` | a Minecraft version's file and its jar |
| `loaders` | one file for each installed version of a loader, with what it added and the hashes of what its installer made |
| `libraries`, `assets` | as in Minecraft's own launcher |
| `natives` | unpacked, for each version and kind of processor |
| `runtimes` | the Javas from Adoptium, Azul, IBM and Mojang |
| `mesa` | Mesa for Windows, and the copies of Java it is put into |

Everything there can be downloaded again. "Repair" in an entry's menu (`quadrantmc instance install ID --repair`) compares every file it needs with its hash and replaces what differs. A start only checks that files are there with the right size. Loaders and versions of Mesa that no instance needs any more are deleted after an install.

`run/game.json` names the game that runs by its process id and start time, and `run/lock` keeps two Quadrants from installing or starting the same instance. `run/installing` is locked from the press of the button until the game runs or the install is over. The game doesn't end with Quadrant: the next Quadrant, the app or `quadrantmc`, finds it by that file, shows it as running, can stop it, and counts its play time up to the last line of the game's own `latest.log`. What the game prints after Quadrant closed, its exit code and the post-exit command are lost.

`run/output.log` has what the last game printed, without the access token and at most 8 MB, and `output.old.log` what came before. Stopping a game asks it to save and end, and ends it by force after 20 seconds.

The game's own logs and crash reports are read where the game leaves them (`launcher/logs` in quadrant-core), at most 25 MB of each. `launcher/crash` finds out why a game crashed: `signs.rs` has a pattern for each thing that the game, a mod loader or Java says about itself, with such a line as its test, and `suspects.rs` follows the stack trace to the jars in the `mods` folder. A new pattern goes there. What the app says of a crash and offers to do about it, on the Log tab, on the instance and as a message, is `src/game_crash`. `launcher/repair.rs` finds what a crashed modpack needs: a missing mod, only from the projects that the mods which need it name on their provider, or another version of a mod. It reads each candidate's jar to see whether it works with the modpack's Minecraft and its other mods, since the versions listed on a provider often don't say. A file that was tried and still crashed isn't taken again until Quadrant restarts (`Crashes::tried`). If no version works, the note offers to turn the mod off or delete it. `launcher/share` takes out what is private and puts a log on mclo.gs. `shared-logs.json` in the data folder has the token of each log that was shared, without which nobody can delete it again, so an instance's end leaves it alone.

When nothing says which mod it is, "Find the broken mod" plays with some of them at a time (`src/mod_search`, and `instance find-broken-mod` in `quadrantmc`). `launcher/broken_mod` in quadrant-core decides what to play next and knows no files: first all mods and then none, to be sure that they are to blame, then halves of what is left. A mod is only ever on with everything it needs, and a second mod that takes part is found too. The rounds are played in an instance of their own, `instances/mod-search`, whose `instance.json` names the one it `standsInFor`. It has copies of the mods that are on, the configuration and the packs, follows every link instead of copying it, and has none of the worlds, nor jars in subfolders of `mods`, which only some loaders read. A world that the user chooses is copied once into `kept` and from there anew for each round, since a world loses the blocks of mods that are missing. Worlds that are made while playing go before the next round for the same reason. That instance is in no list, counts no time, runs no commands of the user's, and is erased when the search ends or the real one is deleted. If several mods can be the one, the search stays after one of them was turned off, and shows what became of each. `search.json` in it has every answer, so a search goes on after a restart. A game that crashes as it did in the first round answers by itself. After any other crash the user is asked, as that one may come from the mods that were left out, and after one that gives no reason too, as nobody knows whether it is the same. In the app a round is answered in a dialog that can be closed at any time: the card of the entry leads back to it, and so does a message once a round ends out of sight. While a round is played the app waits in the tray where it would otherwise quit for a game, since it has something to ask afterwards.

The Log tab (`src/pages/entry_tabs/log.rs`) can open in a window of its own (`src/log_window.rs`), one for each game, to keep beside the game. It is the same view in the frame that the main window has too (`src/app/frame.rs`). It closes when the game is deleted, the launcher is hidden or the user signs out. A page or a link still opens in the main window (`app::go_to`), and a message shows in the window that was used last.

The app has one list of what can be played, on the first page in the rail (`src/pages/modpacks.rs`), which is called Play then and Apply while the launcher is hidden. The user sees no instances there, only entries (`src/instances/entries.rs`): each modpack, together with the instance it is played with, and each instance that no modpack is played with, which is a Minecraft without mods or what is left of a deleted modpack. The first press on a modpack's Play button makes an instance for it. The arrow of that button lists the other ways to start the game (see "Starting") and where else the modpack can go, the Minecraft folder or an instance of Prism Launcher. The button then does that again (`packPlaces` in config.json, `launcher::places` in quadrant-core), and the menu offers to play in Quadrant instead. There Quadrant also keeps when each modpack was last played, since an instance that modpacks share only knows when it was. What is deleted stays in Recently deleted for 30 days.

The list has an order, groups that fold and an icon for each entry, on the Apply page too. They are the settings `entryOrder`, `entryGroups` and `entryIcons`, which stay on this computer (`entries` in quadrant-core has the rules, and `src/arrangement.rs` what the app shows of them). An entry is `pack:<name>` or `own:<instance id>` there. A picture of the user's own is copied into `icons` in the data folder, scaled down, and goes once nothing shows it any more. While nothing is chosen, the icon is the first that there is of these: the one the modpack has on the website it is from, the icons of its four most downloaded mods, the picture of the world that was played last, and a block that is drawn to go with the name (`src/pages/entry_icon.rs`). The blocks are Quadrant's own (`entry_icon/drawn.rs`), since Minecraft's textures may not be given away.

An entry's page (`src/pages/modpacks/entry.rs`) has what can be done with the modpack, its mods, the worlds, the screenshots, the game settings and the log on tabs. It opens on the mods. All of it scrolls as one (`entry/scroll.rs`), and what is needed further down, such as the search of the mods or the settings, stays at the top. With "Change" beside "Worlds and settings" a modpack gets those of another entry, or new ones of its own (`src/pages/instances/choose.rs`). Each group of options, such as Java or the window, follows the settings until the instance gets its own; the settings themselves are under "How Minecraft starts" on the Settings page. Both are drawn by one form (`src/pages/instances/options.rs`), and so is "Find out what is slow", which in the settings only has where the profilers are (`performance.rs`). An entry can also have a Minecraft account of its own. If that one is disconnected, the entry says so and doesn't start until another is chosen. Without a usable Minecraft account, Play leads to the Account page or offers the demo, and an account locked with a password asks for it first. Deleting an instance names the worlds that go to Recently deleted with it.

The tab Manage (`src/pages/modpacks/manage.rs`) has everything about a modpack as a whole: its name, icon, group, tags and note, its version and history, its server, its copies, and deleting it. Most of it opens the dialogs that the ⋯ menu in the list has too. The ⋯ menu on the page only has what the tab doesn't, and sharing and syncing. While the launcher is hidden, a modpack's page has the tabs Manage and Mods (`src/pages/modpack_view.rs`), and so does the Current modpack page. An entry without a modpack has no such tab.

An instance has a modpack as every game folder does: its `mods` is a link to the modpack's folder. If the modpack moves to another Minecraft version or loader, the instance keeps its own, since worlds don't survive every change, and the entry's page and its Play button offer to follow. An instance can be bound to several modpacks (`boundModpacks` in its file), and a modpack to one instance; Play gives the instance the modpack if it has another one. A modpack that is bound to none is played with an instance that has it, so one whose instance is deleted while another has it, such as a copy, gets a new one instead of the other's worlds, unless none can be made for it. An instance that has the modpack's name gets its new one when the modpack is renamed, and one with a name of its own keeps it. If the modpack is deleted, its instance stays in the list as an entry of its own, with its own mods back. If the modpack's folder went in another way, an instance with a loader doesn't start until it gets its own mods back on its page.

The folder `instances` can be moved, on the Settings page or with `quadrantmc instance folder`. `instancesFolder` in the settings then says where it is, and every process looks there again before it does something with an instance. Moving takes every instance's `run/lock`, so it is refused while anything goes on. On the same drive the instances are renamed, and `.moving.json` lists what was done, so that the next Quadrant can undo a move that was cut short. To another drive they are copied to `.partial` and compared, then the setting changes, and only then the old folder becomes `instances-old-1`, which the user deletes. If the drive isn't there, Quadrant says so and doesn't start a new folder.

### Starting

A command, a wrapper and the arguments can use `$INST_NAME` and the like (`launcher/command/variables.rs`). They are filled in after the line was split into arguments, so a name with spaces or quotes stays one argument, and a shell in `sh -c` gets the text as it was typed and reads the variable itself. The access token isn't among them.

`JAVA_TOOL_OPTIONS`, `_JAVA_OPTIONS` and other variables that something else has set for Java don't reach the game or the installers of loaders (`launcher/java/leftovers.rs`); the log names those there were. The instance's own variables do.

On a computer with two graphics cards, the fast one can be chosen. On Linux, switcheroo-control says over D-Bus which cards there are and with which variables a program gets one. Without it, Quadrant reads the cards from `/sys/class/drm` and uses `DRI_PRIME`, or NVIDIA's variables while its driver is loaded. Windows keeps such a choice per program in the registry. It would count for every program that runs with the same Java and stay behind after a crash, so it isn't offered there, nor on macOS, which switches by itself.

A start can be recorded with Java's Flight Recorder. The events that hold the command line, the environment and the system's properties are off, and the access token is blanked in the finished file. If that fails, the log warns not to pass the file on.

`PlayOptions::straight_into` is a world or a server for one start only. The option of the instance stays as it is. Versions with Quick Play (1.20) get its arguments, older ones `--server` and `--port`, and a world can't be opened by itself before 1.20.

The menu beside Play (`src/pages/modpacks/starts.rs`) starts a game in another way once: with another account, offline, recorded, or straight into one of the two worlds and two servers that `launcher::destinations` names first. The pin beside an account is the only thing there that lasts, since it changes the account of the instance. The menu opens once the worlds and servers are read, so that nothing moves in it. The accounts in it are those of the store `instances::Players`, which falls back to the ones who have played on this computer while the server can't be asked. While the game runs, the menu has the profilers whose path is set, and nothing else that starts something. In streamer mode an account is a number there and wherever else the app says who plays.

### Backups before a start

A world that opens with mods missing or changed can lose what they put into it. So before a start, and after everything is installed, the host backs up the worlds that were last played with something else (`launcher/backups.rs` there), unless the setting or the instance says no. The start waits for it and can skip it, and no failure stops the game. If the command before the game changes the mods, as an updater does, it looks once more.

What a world was played with isn't written into it. `setups.json`, next to `instance.json`, has every game of the instance from its start to its end, and what it was played with (`worlds/played_with.rs` in quadrant-core): Minecraft's version, the kind of loader, and a hash of the names and sizes of the mods that are on. The game during which a world was "last played", as its `level.dat` says, is the one it was played with. That also holds for a world that was copied or restored within its instance. If Quadrant didn't see a game end, its log says when that was. A world that was last played outside of all those games, such as in another instance or with a clock that was wrong, counts as changed. The loader's own version doesn't count, since the newest is looked for at each start. For a world from before there was such a file, the version in its `level.dat` and the time of the mods folder decide.

A world has three automatic backups, in `backups/automatic`. Quadrant deletes only files there that also say in the zip's comment that Quadrant made them, so Minecraft's and the user's own are never touched. A duplicate of the instance doesn't get them. A world that hasn't changed since its last backup isn't packed again. One is only made if 2.5 GB stay free, since below 2 GB Recently deleted is emptied early. Restoring one in place unpacks it whole first, and then moves the world that is there to Recently deleted.

### Discord

While a game runs, `launcher/discord.rs` in quadrant-host tells the Discord on this computer what is played, over the socket that it has for that (a pipe on Windows). It is off until the user turns it on. It sends the name of the modpack or else of the instance, Minecraft's version, the loader and when the game started, and nothing else may be added there. If Discord isn't there, it is looked for once a minute, and only while a game runs. The app also shows games that `quadrantmc` started with `--detach`. Tests make a Discord of their own (`launcher/tests/discord.rs`) and never reach the one on the computer, since the host says nothing without the application ID, which only the app and `quadrantmc` give it.

### Worlds, servers and screenshots

`launcher/worlds`, `servers` and `screenshots` in quadrant-core read and change what is in an instance's game folder. `launcher/nbt.rs` reads `level.dat` and `servers.dat` with limits on size and depth, and writes back what it doesn't know. A change holds the instance's slot in the host, so the game can't start meanwhile, and none is made while it runs. For a world, Minecraft's own `session.lock` is taken too, which notices a game that another launcher started. A copy or an import is complete before it gets its name.

Servers are asked how they are only when somebody wants to know it, through `servers::ping::ping`, with five seconds of patience and their SRV record. A server's text and picture are from anybody.

Small pictures of screenshots, 480 pixels at the longer side, are in `thumbnails` in Quadrant's cache folder. Two are made at once at most, and those older than 60 days are deleted when the app starts.

The app shows them in two tabs of a game's page, each a view of its own in `src/pages/entry_tabs`: `worlds` with the data packs of a world, and `screenshots`. Servers are asked once per visit, those on screen only. Deleting a world, a data pack or a screenshot puts it into Recently deleted, and the snackbar offers Undo. Removing a server can't be undone, so that asks first. The search for data packs asks the providers for this Minecraft version.

GPUI puts only text on the clipboard of Linux, so `src/platform/clipboard.rs` copies pictures there with the crate `arboard`. It uses the Wayland protocol for clipboard managers where the desktop offers it, and X11 otherwise.

### Turning the launcher off

"Play in Quadrant" on the Settings page (`launcher` in `config.json`, on by default, never synced) is for those who only play in other launchers. Off, the launcher is hidden in the same way as from an account that doesn't have it (see "Rollouts"), and nothing else has to ask for the setting. `gate.rs` calls that `LauncherAccess::TurnedOff` rather than `Hidden`, so that the switch is still there and `quadrantmc` can say how to turn it on.

- Whoever doesn't have the launcher doesn't see the switch.
- Turned off while a game or an install is under way, the launcher goes when that ends.
- "Only play in Quadrant" has no effect meanwhile, and its switch is gone. It counts again once the launcher is back.
- The instances stay on the disk. Playing together goes too, since it needs the launcher. Friends stay.
- After `quadrantmc settings set launcher`, an app that runs notices within 5 minutes.

### Playing only in Quadrant

"Only play in Quadrant" on the Settings page (`launcherOnly` in `config.json`, never synced) leaves Minecraft Launcher and Prism Launcher out. `crates/quadrant-host/src/places.rs` says which of the two there are, and everything that offers, reads or changes something of theirs asks it: applying, resource packs and shaders, where an install goes, Recently deleted, `quadrantmc` and KRunner. The app follows `HostEvent::LauncherOnly` and asks `launcher::is_only`.

- It counts only while Quadrant can start games, and the switch is only shown then. Whoever loses the launcher or signs out has the other launchers again, and the setting waits until the launcher is back.
- Nothing is changed in the other launchers. A modpack that is applied there stays applied, but Quadrant doesn't say so, and where each modpack went last (`packPlaces`) is kept for when the switch is off again. Renaming or deleting a modpack still takes its links there along.
- The modpacks stay in the Minecraft folder. Only its own resource packs and shaders are left out.
- A resource pack or shader for a modpack that no game of Quadrant's plays yet has nowhere to go, and Quadrant says so (`ErrorCode::NoGameYet`).
- "Import from other launchers" stays, and reads their folders once the user opens it.
- Somebody with a connected Minecraft account is asked once whether they want this (`src/only_offer.rs`, remembered as `launcherOnlyOffered`). After a yes comes the list of what can be imported, if there is anything new. The games that most people want are ticked already.
- There is no page "Current modpack".

### Copies of other launchers' games

"Import from other launchers" on the Settings page lists Prism Launcher's instances and Minecraft Launcher's profiles with the size of each and copies the ticked ones (`src/pages/instances/games_import.rs`, `launcher::instance::OtherGame` in quadrant-core). The originals stay as they are. An import tells how far it is, goes on without the page and can be cancelled: the instance being copied is then removed, and those already copied stay.

- A copy has the game folder, the Minecraft version and the loader in exactly the version it had, the play time, and of the options only the memory and the window's size. It never gets arguments, variables, commands or the path of a Java: an instance runs those as they are, and somebody else may have made the original.
- `logs` and `crash-reports` aren't copied and don't count for the size.
- A link stays a link, so a modpack that was applied still is. Only one that leads to another of Prism's instances is copied as what it leads to, since the copy has to outlive that instance.
- An instance without a known Minecraft version can't be ticked. One with parts that Quadrant can't install, such as a jar mod or a version file changed by hand, says that the copy won't have them.

- A profile of Minecraft Launcher runs in the Minecraft folder unless it has one of its own. Its copy goes without what the launcher keeps there (versions, libraries, assets, sign-ins), Quadrant's modpacks and the folders of other profiles. Profiles that run in the same folder have the same worlds and mods, so each copy has all of them; the list says so, and only the one played last is ticked at first.
- Minecraft Launcher's own "Latest release" and "Latest snapshot" are listed once they were played, and become the version that they are now.
- A profile's loader is read from its version file. OptiFine and LiteLoader count as parts that Quadrant can't install.

`prismInstance` or `minecraftProfile` in `instance.json` names what it is a copy of, which is how the list knows what was imported before.

### Exports for Prism Launcher

"Export" in an entry's menu asks for which program and writes a file that it imports (`src/pages/export.rs`, with the part for Prism Launcher in `src/pages/export/prism.rs`, and `launcher::to_prism` in quadrant-core). `quadrantmc instance export` does the same for Prism Launcher. What there is to pick for it, with its size, comes from `export_parts`, which knows nothing of Prism Launcher's format.

- The name, the Minecraft version and the loader are always in it. A loader that shall be the latest is written as the version the instance starts with. Prism Launcher can't install Legacy Fabric, Ornithe and Babric itself, so their version file goes along as a patch.
- Prism Launcher's server can lack the newest Forge or NeoForge, and an instance with a version that isn't there doesn't start. So an instance on the latest or the recommended version gets the newest that is there. An exact version stays, and the user is told to choose another one in Prism Launcher.
- The settings are those the instance starts with, its own and those it follows. A game that starts in fullscreen gets a maximized window, and arguments for the game and the version of a Java that Quadrant installs stay behind: Prism Launcher has nothing closer. Memory among the arguments for Java moves to the memory settings, since Prism Launcher refuses to start with it there.
- The path of Java, variables and commands are a part of their own that isn't ticked at first, since people keep secrets in them. Screenshots, the history of commands, hidden folders and mods that were set aside aren't either.
- Links are followed, so the mods of an applied modpack are in the archive. Its manifest is among them, but without the address of [the modpack's server](#a-modpacks-server) unless the user ticks that.
- `logs`, `crash-reports`, what Java leaves when it crashes and the files in which mods keep accounts are never in it. The last two let somebody else sign in as the player.
- A file that can't be read doesn't keep its part from being listed. An export with that part fails and names the file.

### Where the files come from

`launcher/sources.rs` in quadrant-core has every address and the list of hosts that files may come from, whatever a version file says; redirects to other hosts aren't followed. A new source also goes into section 9 of `PRIVACY_POLICY.md`. A file is checked against the hash its publisher states, where there is one.

### Loaders

Fabric, Quilt, Legacy Fabric, Ornithe and Babric answer with a version file of their own. Forge and NeoForge have installers, whose steps Quadrant runs itself (`loaders/installer.rs`), except for Forge before Minecraft 1.5.2, which has none and isn't offered. An instance on "Latest" or "Recommended" looks for a newer version at every start and installs it first. If that fails, the game starts with the version it had, and the app says so.

These loaders that Quadrant knows from mod sites can't be chosen for an instance:

- LiteLoader: its list of versions answered with an error (500) when this was written, and it ended with 1.12.2.
- Rift, Risugami's ModLoader and NilLoader: for old versions only, and Quadrant knows no list of their versions that it could install from.
- BTA (Better than Adventure): a game of its own, not a loader for a version in Mojang's list.
- Java agents: not a loader. `-javaagent:` works among the arguments for Java.

### Java

"Automatic" takes the major version that the Minecraft version asks for: Adoptium's Temurin, or else Mojang's build, or else Azul's Zulu. Forge for Minecraft 1.13 to 1.16.5 gets Mojang's first, since most of its versions break on Java 8u321 and later. A preferred vendor is asked before the others, after Mojang for those versions of Forge, and its Java runs the installers of loaders too. One can also choose a vendor and a major version: Temurin, Zulu, IBM's Semeru or Mojang's. Those come from that vendor only.

What Quadrant installed is kept up to date: each start asks the vendor for its newest build, at most once a day, installs that into a folder of its own, and what it replaced is deleted once no game runs. Without a connection the installed one has to do. A single release can be chosen as well (`version` in the choice, `quadrantmc instance set --java temurin-21.0.5`; `quadrantmc instance java --releases temurin-21` lists them). It is under `runtimes/pinned-<vendor>-<release>-<system>`, nothing updates it, and it is deleted once neither the settings nor an instance has it chosen. Mojang only lists its current builds.

A path is used as it is. The user can also add folders (`javaFolders` in config.json, never synced), each of them a Java or the folder of several. They are looked into again each time, and their Javas are among the versions in the app. What an instance keeps of one is its path.

Which versions are offered for each system is a table in `launcher/java/mod.rs`, except for Mojang's, which are listed. A version that isn't in it can still be named with `quadrantmc instance set --java zulu-20`.

### Zink

Zink draws the game's OpenGL through Vulkan. On Linux it is part of the system's Mesa and turned on with variables for the game. On Windows, Quadrant downloads Mesa and puts it beside a copy of Java, because Windows looks there for `opengl32.dll` first. macOS and Windows on ARM have no Mesa to use. Minecraft 26 and later would use Vulkan by themselves, so with Zink they are started with OpenGL chosen for them.

To see whether it is used, look at the renderer in F3 or in the log: it starts with `zink Vulkan`.

## A modpack's mods

A mod that is turned off keeps its place in the modpack, and its file gets `.disabled` after its name, as other launchers do it. That counts on this computer only. Sync keeps the mod for the others, share codes and exports leave it out unless asked not to, and an update of it stays off.

What was decided about single mods, no updates or betas always or never, is in `.quadrantPack.json` in the modpack's folder and is never synced.

Which file is installed is one rule for installs, updates and the CLI: the newest release for the version and loader. Betas and alphas count too when the setting `modPrereleases` or the mod's own choice says so, or while there is no release, and are marked. An update is only a file its provider published after the installed one.

Installing a mod plans first. What its file needs comes along without a question, also from the other provider, as far as the modpack doesn't have it; what the modpack has turned off is turned on. The install page shows this, with what goes well with the mod to tick and what it doesn't work with. Of several updates, those that can't be had are left out and named, and the others are installed. Before a mod is turned off or deleted, the modpack's jars say which others need it.

### Its resource packs and shaders

A modpack also has resource packs and shaders. In its manifest they are entries of `mods` like any other, told apart by `modType` (`ResourcePack`, `ShaderPack`), so there is no new field and no new version. An entry that doesn't say counts as a mod. Their files are in `resourcepacks` and `shaderpacks` in the modpack's folder, in its exports too, and the mods stay beside those. `FileInPack` in quadrant-core's `models` says which folder. A version of Quadrant from before that puts them beside the mods, where no loader looks at them. They are found there too, and moved with the next change to the modpack.

`mods` of a game is a link to the modpack, but its `resourcepacks` and `shaderpacks` hold what the player put there. So `game_dir::placed` puts the files that are on there one by one, as hard links or else as copies, and `.quadrantContent.json` in the game's folder says which those are.

- Only a file that is in that record and still has the same bytes is taken back or replaced, when another modpack is applied, none is, or the modpack changes. Without a record that can be read nothing is.
- A file of the player's with the same name stays, and the modpack's isn't used there. A file that couldn't be put there, since it is open or something is in the way, keeps no modpack from being applied. `QuadrantHost::absent_content` tries once more and lists both, the CLI names them, and so does the log of the game. The app says it when the modpack is applied, and above the modpack's mods for as long as it is so.
- What the player installs, copies or adds is theirs, also when the modpack had the same file there before (`GameDir::leave_to_player`).
- What couldn't be taken back stays in the record and is nobody's until then. `prism::settle_content` looks for that when the app starts and whenever a modpack is applied or leaves, in the Minecraft folder and Prism's instances. It also helps two games that have one folder through a link.
- The record names a file before it is put there and until it is gone, so what was cut short is finished by the next run.
- What changes a modpack calls `QuadrantHost::modpack_changed`, or `InstalledContent::refresh` if Quadrant Sync has nothing to hear of it. An instance whose game runs isn't touched, and gets the files when it starts the next time. Only its link to the mods follows a modpack that is renamed.
- On the page Resource packs and shaders these files have `is_of_modpack`. They can be turned off there, but are updated and deleted in the modpack.

Minecraft Launcher's and Prism Launcher's games only get the files. In Quadrant's own, `game_dir::choose_new` also switches on what is new before the game starts: each resource pack in `options.txt`, and the first shader in the settings of Iris or Oculus unless one is chosen or shaders are off. A pack that is made for another version is written into `incompatibleResourcePacks` too, without which the game drops it. This happens once for each project, so what the player turns off stays off, also after an update or when the same file is listed as another project's.

In the app `pages/content_words.rs` has the words for the three types: what they are called, how they are counted and which comes first. The Mods tab, and the page of a shared modpack, list the mods first, then the resource packs, then the shaders. The headings, the counts and the words that say "files" only come up where a modpack has more than mods. The install page offers every modpack beside the games to a resource pack or shader, and starts on the one that Search is for, or else on the first game. The scene `pack-content` takes the pictures of all this.

### Another Minecraft version or loader

"Move to another version" in a modpack's menu, and "Move…" on its Manage tab, make a copy of it for that version or loader, and `quadrantmc modpack move` does the same. The modpack itself is never changed. `install::moving` in quadrant-core first plans and then carries it out.

- The plan has one answer for each mod, resource pack and shader: there is a file, there is only a beta or alpha, only the other provider has one, there is nothing yet, or it can't be told. The last is for links, uploads and files from this computer, and for a provider that doesn't answer or that Quadrant may not use. So "nothing yet" always means that whoever could have it was asked and answered.
- The other provider is only asked when the mod's own has nothing. What the new files need comes along, as with any other install. A needed mod that is off in the modpack stays off, and the plan names it.
- NeoForge 1.20.1 still runs the mods of Forge 1.20.1, so there both count.
- A question that fails isn't asked again in the same plan. "Try again" only asks what wasn't answered. When a provider says that it is asked too much, all questions wait for 20 seconds, three times at most.
- A mod that gets no updates keeps its file where that one is for the new version too. Otherwise it gets a new one like the rest.
- What has no file for the new version is turned off in the copy or left out, as the user picks. A file that was off stays off, and the rules for updates, the group and the icon are kept.
- All files are downloaded before anything is made. The copy is put together in a hidden folder and gets its name at the end, so a failure or Cancel leaves nothing of it.
- When the modpack isn't what was planned any more, no copy is made and the dialog looks again.
- Where the modpack's folder of resource packs or shaders is a link, the copy gets a folder of its own with the same files, as with Duplicate. Otherwise both would write in one folder.
- A file that the modpack lists and doesn't have isn't in the copy, unless there is one for the new version. What an imported modpack still misses isn't asked for in the copy.
- The copy isn't in Quadrant Sync, also when the modpack is.

### Comparing two modpacks

"Compare" shows what one modpack has and the other doesn't, what both have in another version, and what is on in only one of them. The other one can be on this computer, in Quadrant Sync, behind a share code or in a file (`compare` in quadrant-core, `quadrantmc modpack compare`). A share code is asked for with `X-Quadrant-Share-Preview: 1`, so looking at it isn't a use of it.

Mods, resource packs and shaders can be taken over one at a time, through the same plan as every install. What a share or a file calls a mod is only what somebody wrote there, so the dialog shows the provider's own name before anything is installed.

### Its history

Every change to a modpack can be undone. Before one, `pack_dir/history` in quadrant-core keeps a point in `.quadrantHistory` in the modpack's folder: its manifest, its rules, and which files it had, where, and whether they were on. In the app it is History in the modpack's menu and on its Manage tab, which also names the last change, in the CLI `modpack history` and `modpack go-back`.

- `<n>.json` is a point with its time and reason. `files` has the contents, each once, as hard links or else as copies. So a point of a large modpack takes a moment and next to no space, until an update or a deletion would have freed some.
- `PackDir::change` is the one place that keeps a point, and what writes a manifest needs what it returns, so no change gets by without one. What does several steps for one action of the user wraps them in `PackDir::as_one`, and they are one point. If somebody else changed the modpack between two steps, the next one keeps another point, and no Undo is offered.
- Turning mods on and off is one change for five minutes.
- A file is known by its name, size and time. Nothing is hashed, and only files of the same size are compared. What changed nothing leaves no point.
- There are at most 30 points, or 5 while less than 2 GiB are free, and none older than 30 days. A content that no point needs goes with the last one that did. So no text may promise the 30 days.
- A point that can't be kept, for example on a full disk, never stops the change. The log says so.
- Going back is a change with a point of its own, so it can be undone too. Everything that takes space is put beside the files first, and then there are only renames, which can be taken back on a full disk too. Where it goes is in `goingBack.json` until it is there. It isn't possible while the modpack is played.
- A way back that a crash cut short is finished when the app starts, before the next change, or before the game does (`finish_going_back` in the host), but not while the modpack is played. What came into the folder meanwhile gets a point first. Until it is finished `PackDir::lock` fails with `HistoryUnfinished`, and the modpack can only be renamed or deleted.
- Quadrant Sync takes going back for an edit.
- Undo in a snackbar takes back only the newest change that did anything, and says so if the modpack has changed since.
- A program that writes into a mod's file instead of replacing it changes the kept one too, where they are hard links. Going back notices that and refuses, if it needs that file.
- A link to a file outside the Minecraft folder is only made again if the modpack has it now. Otherwise whoever gives away a modpack with its history could have any file read.
- The history goes with a modpack that is renamed, or deleted and restored. A duplicate starts without one, and exports, share codes and Quadrant Sync never have it.

The scene `pack-history` takes the pictures.

### Files from this computer

Files can be dropped anywhere on the window or picked with `Ctrl+O` (`Cmd+O` on a Mac). They go to the modpack or instance whose page is open, and where none is, the user picks one. `src/pages/add_files.rs` asks and `local_files` in quadrant-core adds.

- What a file is comes from what is in it (`identify`). Its name says nothing: a world, a resource pack and a modpack are all `.zip`.
- One mod that Modrinth or CurseForge has and that fits is added at once. Everything else is listed first, with what each file becomes. One that doesn't fit the modpack, or that would be there twice, starts unticked.
- A modpack and an instance exported from Prism Launcher become a new one, whatever page is open.
- Worlds and data packs need an instance that isn't running. While the launcher is hidden they are only named.
- An open dialog keeps files out, except for the one that lists what an imported modpack misses, which takes them itself.

### Exports

`src/pages/export.rs` asks what a modpack or an instance is exported for. For Modrinth and CurseForge, `pack_export::plan` in quadrant-core says beforehand which files can be links. A file that only the other site has can't be one, and whoever publishes a copy needs its author's permission, so it stays out unless the user puts it in. A site that doesn't answer fails the plan, since the export would have copies of what could be links.

There is one export at a time. What was at the place it writes to stays until the new file is whole.

### Notes and tags

A note and tags about a modpack or a mod in it (`models/notes.rs` and `modpacks/notes.rs` in quadrant-core, `src/pages/notes.rs` in the app) are in `.quadrantNotes.json` in the modpack's folder. They have a file of their own beside `.quadrantPack.json`, because an older Quadrant that writes that one drops what it doesn't know. In the folder they follow the modpack when it is renamed, copied, deleted or restored, and a mod's note goes on to its new file and to the other provider's. Nobody else gets them: the manifest doesn't have them, so a share or the modpack in Quadrant Sync doesn't either, and every export leaves out the hidden files of Quadrant in `mods` (`export_parts.rs`). What doesn't keep to the limits in that file, or what this Quadrant doesn't know, is shown as far as it can be and stays there until the user changes that part. A file that isn't JSON any more is set aside as `.quadrantNotes-damaged.json` at the next change. One that can't be opened stops the change. Tags are only words to search by. A press on one searches for `#tag`, which finds what has that very tag, and nothing by its text. The groups of the list are something else (`entries/groups.rs`): an entry is in one of them at most.

The note of a mod has a dialog, and so has a modpack's in the list. On the Manage tab the modpack's are changed in place. Each tag is kept at once. The note (`manage/note.rs`) is kept 0.6 seconds after the last key, and when the field or the page is left or the app quits. It is saved through `QuadrantHost::save_note`, as in the dialog, so what a sync wrote meanwhile stays above what was typed. What was saved last is where the next save starts, or one text would become two. A note that is too long or couldn't be written stays in the field until the app quits, also when the user opens another page, and the app says that it isn't saved.

### Favorites

The mods and packs whose heart was pressed are the setting `favorites`, at most 500, or more once another computer's came with a sync. What another version of Quadrant wrote there and this one can't read is written back as it was. Settings sync would lose some: it has one copy of all settings, the newest wins whole, and an older Quadrant drops the keys it doesn't know. One project is one favorite, whichever provider it was found on. `install::several` says which of several a modpack can have and what those bring along, before the app or `quadrantmc mod favorites install` installs anything. A provider that doesn't answer fails that, so that nobody is told a mod has no version when that isn't known.

### Syncing favorites, notes and tags

They are kept with the Quadrant ID, each for itself and only for its owner. Core's `account::library` says what a sync does, and quadrant-host's `library` when: with the background work, three seconds after a change or after a modpack was linked or installed from the cloud, and every two minutes. The app shows it in Settings (`syncLibrary`, its own switch, which settings sync leaves out) and says in the dialog of a note, and on the Manage tab, where that note is.

- An item goes by the same name everywhere: a favorite by its provider and project, a note by the modpack's id in Quadrant Sync and for a mod also by the mod. So the notes of a modpack that isn't synced stay on this computer, and follow once it is. Those about a mod from a plain link always do.
- `library.json` in the data folder remembers what the account had after the last sync. With that, `item::resolve` decides about each item: what only one side changed is taken, two texts are kept one below the other, tags follow both changes, and an edit wins over a deletion.
- Nothing goes to another account than the one synced last by itself. The setting `libraryOf` remembers which one that was, also when nobody is signed in. Such a sync only turns `syncLibrary` off and says why in `libraryOf` (`WhyOff`). Turning it on while signed in is the consent, which counts for that one sign-in (`asked`). In case the settings are lost or another data folder uses the same Minecraft folder, `library.json` and the notes file (`syncedWith`) know the account too.
- What is missing only counts as deleted if it was remembered of this very file. So a digest of what is remembered is also in `.quadrantNotes.json` (`synced`) and beside the favorites (`favoritesSynced`). After a modpack was deleted and installed again, or an old copy came back, it doesn't match, and both sides are put together instead. The same goes for a damaged `library.json`, a lost `config.json`, a first sync and another account.
- Notes or a manifest that can't be read leave the notes of that modpack alone on both sides. So does an answer that isn't whole.
- Nothing here changes before the account has answered everything. What the user does meanwhile is merged once more. When somebody else changed an item since it was read, or another process synced, the sync starts again.
- A modpack that isn't in the account's list keeps its notes here. The list is only asked for when a note is to change, and after the library, so that leaving a modpack in between isn't taken for deleting its notes. `left` in the answer tells it for a modpack that was left and joined again.
- A note about a mod that left the modpack stays in the notes file, out of sight, and is synced like the others. So it is there again when the mod is, such as from the history, with what others made of it meanwhile. It goes for good 30 days after the mod (`pack_dir::DAYS_KEPT`, as for everything deleted). The file keeps 500 such notes and drops the oldest earlier. Then `synced` matches nothing, so that the missing ones aren't taken for deleted.
- `gone` in the entry counts how long the mod is away (`pack_dir::notes::gone`), and goes when the mod is back. Every change to a modpack's mods looks, and the host's background work at its start and every six hours, signed in or not (`Library::delete_old_notes`). Each look adds the time since the last one that isn't in the future, at most seven days, so a computer that is rarely on keeps the note longer. `seen` also keeps the looks that are in the future after the clock went back, with what was counted by then, so time that was counted isn't counted again. The count starts again when the note is another than when it began, or when another version of Quadrant wrote the manifest since, as the mod can have been back then. `manifest` in `gone` says by whom it was written, and for another version also when, since that can leave the same text. This version looks before it writes a manifest, and notes itself there already. Of a synced note the entry stays without its text (`expired`) until the next sync, which so doesn't take it for deleted by the user.
- From the account it goes once no computer has the mod (`account::library::mark`). A computer whose mod left writes `mod: { is: "gone", since, note }` beside the note, with the time of the API's answer and the note's digest. One that has the mod answers with `{ is: "here" }`, and then only a later deletion asks again (`gone.told` in the notes file). A computer that lost the mod more than an hour after the question asks anew, and the 30 days begin again. Where the notes file can't be written nothing is asked, as that would be forgotten. After 30 days without an answer the next sync deletes the note, and an edit makes the question void.
- A favorite or a note that is there and can't be read isn't taken for deleted either. What another Quadrant wrote beside a text and its tags is sent back with a change.
- The notes of a modpack whose folder can't be written stay as they were, and so does what is remembered of them. The others are synced.
- When sending fails, what others changed still comes in. What the account refused as invalid is only sent again once it is another (`invalid` in `library.json`).
- The note dialog merges what was typed with what a sync brought meanwhile (`save_note`).
- `cleared` in the answer says when the user deleted everything from the account. Whatever is remembered from before that wasn't deleted by itself, so a computer that remembers any of it turns `syncLibrary` off and keeps what it has. So does one that remembers nothing while the account is empty.
- `epoch` in the answer is another one after the server was brought back from a backup. An earlier revision than the remembered one says the same. Then nothing counts as remembered, not even for `cleared`, and the server gets back what it lost.
- An account that is full keeps taking deletions and edits. What is new and has no room stays here, and isn't all tried again with every sync. Settings says so.
- Signing out sends the last changes, for which it waits five seconds at most. `library.json` stays then, and while `syncLibrary` is off, so that the same account goes on where it was. It is replaced when another account is synced, and deleted after everything was deleted from the account.
- An API from before this answers 404 without `x-quadrant-error-code`. Nothing about syncing shows then, nor before the first answer (`LibraryState::is_there`). That is why the background work asks once also while `syncLibrary` is off.
- No key and no value is in a log or an error.

Known limits: nothing is lost in these cases, but a text can be there twice, or something deleted can come back. That happens when Quadrant is stopped between writing the notes and `library.json`, when that file is lost or damaged, when the answer to what was sent never arrives and the same item is changed again before the next sync, and when a mod is taken to the other provider on two computers and its note changed in between. Whoever signs in with the first account again after another one turned syncing off has to turn it on by hand. What another computer sends at the very moment of "Delete from Quadrant ID" can stay in the account until it is deleted once more.

Limits of the 30 days for the note of a deleted mod: a clock that goes back, such as to 1970 at every start, takes nothing off, however often. One that goes ahead takes a week off, and again only when it goes further ahead than ever. So does one that was behind when the count began. In the account they begin with the first sync after the mod was deleted. A computer that has the mod still, or deleted it later, and didn't sync for 30 days after another one asked, or has preview.14 and its note wasn't edited, loses the note at its next sync. The note stays in the account when the computer with the mod answered and never syncs again, when the modpack itself is deleted or unlinked on every computer that could ask, and when only Quadrants from before this one sync. A computer without the mod that told the account so doesn't send the note again after the account lost it, such as by leaving the modpack: it is only there until the mod is back, its time is over or the modpack is deleted. A computer that lost `library.json` and never synced since its mod was deleted can bring the note back for another 30 days.

### A modpack's server

A modpack can be for one server (`models::server` in quadrant-core), which its manifest has as `server` with a `name` and an `address`. Versions of Quadrant that don't know the field ignore it, and so does the website. It isn't part of what Quadrant Sync compares, and Sync doesn't carry it: a pulled modpack keeps the one this computer has.

- `models::Address` reads an address wherever one comes in and writes it as the game connects to it, so a ping asks the server that the game joins. A host that isn't ASCII is shown in Punycode, and one with anything but letters, digits, `-`, `_` and `.` is refused. A modpack whose server has a wrong address is a modpack without a server.
- It goes along in share codes and in Quadrant's own export, and the user is told and can leave it out. An export for Prism Launcher only has it if the user ticks it, since it can be the address of somebody's home.
- Who receives it sees the address before anything is installed. The instance that plays the modpack gets it in its list of servers once (`launcher::instance::given` remembers that), so deleting it there lasts, also when the modpack gets another name. When the modpack's server moves, the one in the list follows if Quadrant added it. One that the player had there before stays as it is.
- While the launcher is hidden it is neither shown, given away nor taken, and a modpack that has one keeps it.
- Only "Play on <name>" and `instance play --join` connect to it.

### Servers from modpacks

"Make a server" in a modpack's menu and on its Manage tab, and `quadrantmc modpack export-server` make a folder or a zip that runs the modpack (`launcher::server_pack` in quadrant-core, `src/pages/export/server.rs`). `loaders::WITH_SERVER` has the loaders it works for.

- Where a mod runs is asked of its jar first, then of the websites (`providers::sides`). A Fabric jar that says "*" says nothing, since templates have that; it only counts when no website knows better. Neither does a Forge jar that asks for the game only where a player is: servers load it, and a mod that needs it brings it back. What needs a mod that is only for players is only for players too, and what a mod on the server needs goes along. A mod of which nobody says anything goes in, at the top of the list, for the user to decide.
- Fabric's and Quilt's servers are put together from the libraries that their metadata names. For Forge and NeoForge, the jars that their installer would download are fetched first, with the hash that the installer lists or the one of their repository. Then the installer runs with the Java of that Minecraft version. All of these files pass `launcher::sources`. The installer itself only gets text files over HTTPS, without a hash: Forge's list of mirrors, and for Forge since Minecraft 1.17 Mojang's names for the game's classes. `servers_are_set_up` in `tests/launcher_loaders.rs` sets up real servers of every kind.
- Servers of Minecraft 1.7 to 1.16 get the log settings that Mojang published against Log4Shell, whatever their loader (`log_config::for_server`). Forge's own log what a player says as it is. Later ones get the switch `log4j2.formatMsgNoLookups`, which older versions of Log4j don't know.
- There is never an `eula.txt` in it, also not one from the game's folder. The user agrees to the EULA at the first start.
- It is made beside where it goes and gets its name once it is whole. What a crash left there is deleted a day later, when the next server is made in that folder.

To see that a server starts, make one in a sandbox, set `server-ip=127.0.0.1` and a free `server-port` in its `server.properties`, and run `start.sh`.

## What was deleted

A deleted modpack, resource pack, shader, instance, world, screenshot or data pack is moved into `.quadrant-deleted`, which is in the Minecraft folder, in Prism Launcher's folder of instances, and in `instances` in the data folder. That is always the same drive, so it takes a moment however large it is. `<id>.json` says what it was and where, and the folder `<id>` has it. `crates/quadrant-core/src/recently_deleted.rs` does this, and the host's `recently_deleted.rs` looks through all of them.

When the app starts it deletes for good what was there for 30 days, and with less than 2 GB free on the drive also the oldest of the rest, except for the last hour's. What was in an instance goes with the instance. Mods in a modpack and files replaced by an update go to the modpack's history instead.

The app lists all of it in a dialog, which `pages::recently_deleted::open` shows over any page. Whoever moves something there says so with `recently_deleted::offer_undo`, a snackbar with an Undo button. Views that list what can come back follow `InFlight<recently_deleted::Op>`.

## Loose packs

No manifest lists the resource packs and shaders that the player put into a game, nor data packs. `loose.rs` in quadrant-core finds out by their hashes what they are, when somebody asks, and looks for newer files with the rule that mods have: a release before any prerelease, and never something older. What was decided about one, a lock or its prereleases, is in `.quadrantPack.json` beside the packs, in the form that modpacks have for their mods (`rules.rs`). A pack that is off has the ending `.disabled`, and of an unzipped one its `pack.mcmeta` or `shaders` has it, because the game takes any folder for a pack. After an update, `game_dir/chosen.rs` writes the new name into `options.txt` and into the settings of Iris, Oculus and OptiFine.

The page Resource packs and shaders asks the websites only when the user checks for updates, because every file is hashed for that. It keeps the answers until the app closes, each for as long as its file has the same size and time (`pages/installed_content/known.rs`).

## Taskbar progress

An update download, an export, a modpack download, a game's install and an import from Prism Launcher show their progress on the app's taskbar button. Windows draws it through `ITaskbarList3`. On Linux the app sends Unity's `com.canonical.Unity.LauncherEntry` signal for `quadrant_next.desktop`, which KDE's task manager and GNOME's Dash to Dock read. On macOS the app draws the bar over its icon in the dock tile, which has none of its own. Screenshot and perf runs leave the taskbar alone.

## Updates

With the `updater` feature, an installed copy updates itself through the update server the Tauri app asks too. The `channel` setting is `stable` (also when unset or unknown) or `preview`, as quadrant-core's `settings` declares it. `preview` asks the server's `preview` feed, then `stable`. The retired `gpui-preview` and `gpui-experimental` mean `preview`, and the app rewrites them to it at startup.

At launch, and whenever the channel changes in Settings, it asks

```
https://api.usequadrant.dev/api/any/quadrant/updates/{channel}/{target}/{arch}/{version}?variant={bundle}
```

with Tauri's names (`windows`, `linux`, `darwin`; `x86_64`, `aarch64`) and its install kind (`nsis`, `appimage`, `deb`, `rpm`, `app`). The answer is Tauri's updater JSON. A version of the running one's kind (`stable` or `preview`) counts as an update when it is newer. One of the other kind always counts, as a switch of channel. The download is checked against the minisign signature in the answer with Quadrant's updater public key (`updates::PUBKEY`), before anything is kept. The release is then installed: the app runs the NSIS setup passively (it starts the installed app), writes the AppImage or unpacks the `.app` over this one, or installs the deb or rpm through `pkexec`, then starts the installed app and quits. An app that was in the tray starts there again.

What the first check that gets an answer finds is installed without asking, as long as it is ready within a minute of the start or the app waits in the tray. Otherwise the title bar shows "Install an update", and pressing that installs it. So it does when

- the launch was for a link or a game, one came since, or the user signs in through the browser,
- a dialog is open, or a change, a download, a game or a world with friends is under way,
- the release isn't newer than the running version, as after a switch of channel,
- it needs an administrator's password (deb and rpm) and the app waits in the tray,
- on Windows, the app was started with arguments such as `--data-dir`, which the setup doesn't pass on, or
- that version was installed this way before. The setting `updateTried` names it, so an install that fails isn't repeated at every start.

What a later check finds is only offered too. Whatever was begun while it installed, as during the question for a password, ends before the app starts again.

Each install records its path in the shared config's `appPaths.quadrant` (machine-local, never synced). A leftover Quadrant-Native starts it from there.

The updater stays off for `--noupdater` (for package managers that own updates), for screenshot and perf runs, and for a copy that isn't an install it can replace: a build in `target/`, or a Linux binary no package owns. Checks and failures only log.

For testing, debug builds read `QUADRANT_NATIVE_UPDATE_ENDPOINT` (an update server to ask instead, plain http allowed) and `QUADRANT_NATIVE_BACKGROUND` (open the window without focus). `QUADRANT_UPDATER_PUBKEY` at compile time swaps the public key (quadrant-host reads it). `scripts\update-e2e.ps1` uses all three to run the whole Windows update against a local server and a throwaway key. It installs the old build for this user, lets it download and verify the new one, presses the button through UI Automation, checks the new version took over, refuses a tampered setup and one signed with another key, uninstalls and checks nothing is left. It needs `cargo-packager` and npm.

## Packaging

`bash scripts/package.sh` (in Git Bash on Windows) builds what a release ships for the system it runs on and puts it in `dist/` under the names a release gives it: the deb, AppImage and rpm on Linux, the per-user NSIS setup on Windows, the dmg and the updater's `.app.tar.gz` on macOS. The release workflow runs it and signs the result; the takeover check runs it too, so it tests what a release ships. [cargo-packager](https://github.com/crabnebula-dev/cargo-packager) builds the installers from `[package.metadata.packager]` in `Cargo.toml`, and [cargo-generate-rpm](https://github.com/cat-in-136/cargo-generate-rpm) the rpm; the script installs the versions it needs of both with `cargo install`.

The icons in `packaging/icons` are Quadrant's. `build.rs` embeds `icon.ico` and a version resource in the Windows exe, and gpui's window class loads it for the title bar and the taskbar. The packages are Quadrant's: product `Quadrant`, bundle identifier `dev.mrquantumoff.mcmodpackmanager`, binary `quadrant_next` and Linux package `quadrant`, as the Tauri app's were, so its updater installs this app over it (the same NSIS folder and uninstall entry, a package upgrade, the same `.app`). On Linux the Wayland app id is `quadrant_next`, the name of the packages' desktop file (`packaging/linux/quadrant_next.desktop`) and of the hicolor icons. The Tauri app's deb and rpm named it `Quadrant.desktop`, so an upgrade replaces that menu entry, and a launcher pinned to it needs pinning again. Linux builds need `libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libwayland-dev libvulkan-dev libfontconfig-dev libfreetype-dev pkg-config file`. Build release packages on the oldest distribution you support: the binary needs at least the glibc it was built with (CI uses Ubuntu 24.04).

The Tauri app's updater installs these packages with a plain `dpkg -i` or `rpm -U`, which installs no new dependencies. So the deb and the rpm require only what the Tauri app's already did, and carry `libxkbcommon`, `libxkbcommon-x11` and `libxcb-xkb` in `/usr/lib/quadrant`, which `build.rs` puts on the binary's RPATH. Three scripts check the takeover against the Tauri app's real release: `scripts/takeover-linux.sh` (deb, rpm and AppImage, in Docker), `scripts/takeover-windows.ps1` (needs a machine that never had Quadrant) and `scripts/takeover-macos.sh`. `.github/workflows/takeover.yml` runs all three, and the Windows self-update test, on pull requests that touch packaging.

The NSIS uninstaller removes the app, its Start menu entry and its uninstall entry. Like Tauri's, it keeps `HKCU\Software\MrQuantumOFF (Demir Yerli)\Quadrant`, the install folder it offers next time, which the Tauri app's setup wrote too. The setup also puts the install folder on the user's PATH for `quadrantmc`, as the Tauri app's did, and the uninstaller takes it off.

The Flatpak's permissions, for Flathub's review (`packaging/flatpak`): the game is a child of Quadrant and runs in its sandbox.

- `--socket=x11`: many versions of Minecraft only open their window on X11. `fallback-x11` gives none in a Wayland session, so those games wouldn't start.
- `--socket=pulseaudio`: the game's sound.
- `--device=input`: controllers, which mods read from `/dev/input`. With it comes `--device-if=all:!has-input-device`: Flatpak before 1.15.6, as on Ubuntu 24.04, doesn't know `input` and gives all devices instead. Flathub refuses `input` without that or `--require-version`, which would end updates there.
- `--system-talk-name=net.hadess.SwitcherooControl`: which graphics cards there are, and how a program gets the fast one.
- `--filesystem=home`: the user's Minecraft folder and Prism Launcher's instances.

## Releasing

Versions are `YY.MM.REVISION` with the update channel as the pre-release: `27.1.0-stable`, `27.1.0-preview.8`. Only previews are numbered. The stores take one package per `YY.MM.REVISION`, so the next stable release raises `REVISION`. Set the version in `Cargo.toml`, which the bundled `quadrantmc` takes too, add its notes to `dev.mrquantumoff.mcmodpackmanager.metainfo.xml` (a preview as `27.1.0~preview.8`, which AppStream sorts before `27.1.0`), commit, and push the tag `v<version>`.

The repository's `.github/workflows/release.yml` checks the tag against `Cargo.toml` and refuses any other form. It runs `scripts/package.sh` for Linux x64 and arm64 (deb, AppImage, rpm), Windows x64 and arm64 (NSIS) and macOS arm64 (an ad-hoc signed `.app` in a dmg, plus `.app.tar.gz` for the updater), signs every updater artifact with Tauri's signer, uploads it all to the release, and assembles `latest.json`. A `preview` release is a GitHub pre-release. A `stable` one then goes to Flathub (`packaging/flatpak`), the AUR (`packaging/aur`), WinGet (`.github/winget`) and the Microsoft Store (`packaging/msstore`), whose bundle is built separately, without the `updater` feature. Each store has its own workflow, which can be run again by hand: `gh workflow run <flatpak|aur|winget|msstore>.yml -f tag=v27.2.0-stable`. For a tag whose files lie elsewhere, as up to v27.1.0-stable, add `--ref <tag>` to run the workflow it came with. `msstore.yml` also takes an `-msstore` tag, for a build only the Store gets, without a release. Such a build brings no new texts or pictures to the Store page, and `msstore` may drop the captions of the screenshots until the next stable release. Every release then starts the publishing workflow of [qdrnt-linux](https://github.com/mrquantumoff/qdrnt-linux), whose `[qdrnt]` pacman repository carries `quadrant-bin` and `quadrant-preview-bin`. Without `TAURI_SIGNING_PRIVATE_KEY` it skips signing and `latest.json`.

On QuadrantMC/quadrant, or wherever the repository variable `SUBMIT_UPDATES` is `true`, it `PUT`s `latest.json` to `/api/any/quadrant/add_updates/{channel}/{tag}`. The release arrives unpublished, and reaches updaters once RelMan publishes it. Elsewhere, nothing is submitted.

A stable release also brings the Microsoft Store page up to date, through the Store's submission API (`packaging/msstore/listing.py`):

- **What's new** is the version's entry in the metainfo file. It is English in every language unless the entry has a translation of each point, as `<p xml:lang="uk">` or `<p xml:lang="tr">`. The Store takes 1,500 characters, so the last points of a longer entry give way to a link to the release.
- **The description, the short description and the features** come from `packaging/msstore/listing.toml`, in English, Ukrainian and Turkish.
- **The screenshots** are those in `Screenshots/`, with the captions from `listing.toml`. Take them again after a change to how the app looks (see below).

The price, logos, keywords, license and age rating stay as they are in Partner Center. What someone changes there in one of the texts above is gone with the next stable release. To take the screenshots again, run the workflow "Take the store screenshots": `gh workflow run screenshots.yml`, or its button on GitHub's Actions page. A Windows runner takes them with `scripts\store-screenshots.ps1`, and they are committed to the branch it ran on. The Microsoft Store gets them at once with their captions and nothing else, unless `store` is off. It takes one submission at a time, so that part fails while it still reviews another. The next stable release brings them anyway. The pictures show what is in the branch, which the Store may not have yet. The website has copies of its own, in `public/screenshots`.

`python3 packaging/msstore/listing.py check` says whether everything fits the Store's limits. `validate.yml` runs it, and so does a stable release before it builds anything.

Secrets:

| Secret | Used for |
|---|---|
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | the updater key, whose public half both apps check |
| `VERSION_UPDATE_TRIGGER_TOKEN` | the `Authorization` header of `add_updates` |
| `QUADRANT_OAUTH2_CLIENT_ID`, `QUADRANT_OAUTH2_CLIENT_SECRET`, `QUADRANT_API_KEY` | Quadrant ID, Share and telemetry, baked in at compile time |
| `ETERNAL_API_TOKEN` | CurseForge; without it the build passes `--no-default-features --features launcher` |
| `FLATHUB_GH_TOKEN`, `AUR_SSH_PRIVATE_KEY`, `WINGET_TOKEN`, `MSSTORE_*` | the stores, for stable releases |
| `QDRNT_WORKFLOW_TOKEN` | starting qdrnt-linux's `repo.yml`: a fine-grained token for that repository with write access to Actions; without it the release skips that step |

`VERSION_UPDATE_TRIGGER_TOKEN` must hold an update-server API key (product `updater`, scope `update`).

## Frame times

The app has to keep up with the display: a frame every refresh, and never less than 120 a second, so the budget is `1000 / max(120, refresh rate)` ms. `scripts/perf.sh` measures it on Linux and `scripts\perf.ps1` on Windows, in one command. Either builds a release binary with `perf`, rebuilds a large sandbox (`scripts/sandbox.sh --large`, `scripts\sandbox.ps1 -Large`: 300 modpacks, 500 mods in the applied one, about 1000 resource and shader packs) and runs every scenario five times, then prints the median of each statistic.

```bash
scripts/perf.sh                                    # every scenario, 5 runs, large sandbox
scripts/perf.sh -s scroll-modpacks -n 3 -b small
scripts/perf.sh --visible                          # maximized on your desktop, for a final check
```

```powershell
scripts\perf.ps1                                   # every scenario, 5 runs, large sandbox
scripts\perf.ps1 -Scenario scroll-modpacks -Runs 3 -Sandbox small
scripts\perf.ps1 -Placement visible                # maximized on screen, for a final check
```

Compare a run only with one of the same system: the fixtures' names and counts differ between the two sandboxes, and so does where a frame starts and ends.

### On Linux

The app runs in a KWin session of its own, on the real graphics card but without a screen, inside bubblewrap. Nothing of yours is read, changed or shown, and no real input reaches the window. The session's display has the size and scale of your main one, or what `--display` and `--scale` say. KWin always refreshes it at 60 Hz, so the scenarios draw 60 frames a second there. The budget is still that of your display's refresh rate (`--rate`), and `draw` and `over` are the verdict. `dropped` and `missed` go by the 60 Hz. The session's KWin counts as another process in `load`. With `--visible` the window is on your desktop and gets its real refresh rate, but real input reaches it and isn't counted, so keep your hands off.

GPUI has no hook around a frame there. The harness always has a next-frame callback waiting, which starts the tick, and ends it once GPUI's update has drawn and presented the frame. `frame` ends when the frame is handed to the graphics driver, so it leaves out the time the graphics card takes. `--profile` builds with `perf-profile`, which adds each view's share to the JSON files but makes the frames slower.

### On Windows

By default the window is off screen: the primary display's work-area size (the client area a maximized window gets, so the same resolution and scale), placed past the right edge of the virtual desktop and shown without activation. It never takes focus, never appears on screen or in the taskbar, and real input can't reach it, so a run doesn't disturb whoever is using the machine. GPUI's vsync thread still asks it for a frame every refresh: off screen, ticks arrive every 6.94 ms on a 144 Hz display with less jitter than on screen, so `DwmFlush` paces them and GPUI never falls back to sleeping. The app's own work per frame matches: on four scenarios the off-screen medians were within the run-to-run noise of a busy machine of the visible ones (`scroll-modpacks` 129 vs 126 ms p50, `search` 10.4 vs 10.4 ms, `snackbar` 135 vs 121 ms, `idle` 0 vs 0 frames), the gaps following the background load. `Present` does not match: off screen, Windows sometimes holds it back for 10 to 30 ms every few frames, which a visible window never showed, so off screen the whole-frame time, the present intervals and the drop counts are unreliable. The process also opts out of Windows' power throttling, which otherwise slows down processes whose windows are hidden or unfocused.

Each frame is timed from the window procedure, around the `WM_PAINT` that GPUI's vsync thread asks for every refresh.

### What the numbers say

`draw` is the app's work, from the start of the tick to an element GPUI paints after everything else: next-frame callbacks, render, layout, prepaint and paint. `frame` adds GPUI rendering the scene and `Present`. `over` counts frames whose draw alone exceeded the budget; that is the verdict off screen. On screen, a frame presented more than 1.5 refresh periods after the one before also counts as dropped, and `missed` counts refreshes that showed no new frame. The scenarios step once per frame through GPUI (scroll-wheel and mouse-move events, navigation, snackbars, dialogs, window resizes) and invalidate only what the change would: a scroll step notifies its page, so the page redraws every refresh, while a snackbar, a dialog or the pointer redraw what they touch. A refresh with nothing new to draw is not a drop. `idle` leaves each page alone for five seconds and counts what it draws anyway. Results go to `perf-log\runs\` (ignored by git): a JSON file per scenario with every frame, and `summary.txt`. Each run also records how many cores other processes used meanwhile (`load` in the summary) and warns above two: frame times rise with background load, so compare runs taken under similar load.

## The crates

`src/` is the app. `crates/` holds the backend it shares with the `quadrantmc` command: `quadrant-core`, `quadrant-host` and `quadrant-cli`. See [docs/quadrant-core.md](docs/quadrant-core.md).

## Assets

- `assets/fonts/Inter.ttf` is Inter, by the Inter Project Authors, under the SIL Open Font License 1.1.
- `assets/fonts/launcher` holds the Launcher theme's fonts: Noto Sans, by the Noto Project Authors, and Tiny5, by the Tiny5 Project Authors, both under the SIL Open Font License 1.1, whose texts lie beside them. They are cut to the European scripts and renamed; `scripts/make-launcher-fonts.py` makes them from the originals, and its header says how.
- `assets/icons/*.svg` are Google's Material Design icons, as `react-icons/md` has them, under the Apache License 2.0. `scripts/extract-icons.mjs` regenerates them; its header says how.
- `locales/en.json` holds the English source strings, `locales/languages.json` declares every supported language's metadata (CLDR plural rule, compact units, sample letters), and `crowdin.yml` + `locales/crowdin-glossary.csv` configure crowd-sourced localization on Crowdin. See [docs/localization.md](docs/localization.md).
- `packaging/icons` holds Quadrant's app icons.
