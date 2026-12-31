# quadrantmc

`quadrantmc` does from a terminal what the desktop app does: modpacks, mod search and installs, resource and shader packs, Prism Launcher links, Quadrant ID, Sync, Share and settings. It is a thin layer over `quadrant-host`, the same backend the desktop app uses.

By default it works on the desktop app's data. Settings, modpacks and the Quadrant ID login are shared, so a modpack made in one shows up in the other.

## Installing

Every desktop package ships `quadrantmc` next to the app.

| Package | How to run it |
|---|---|
| Debian/Ubuntu `.deb`, Fedora `.rpm`, AUR `quadrant-bin` | `quadrantmc`, installed to `/usr/bin/quadrantmc`. |
| Flatpak | `flatpak run --command=quadrantmc dev.mrquantumoff.mcmodpackmanager`. It runs inside the sandbox and works on the Flatpak app's data. |
| Windows installer | `quadrantmc`. The installer adds its install folder (`%LOCALAPPDATA%\Quadrant` by default) to your user `PATH`, so it works in terminals opened after installing. Uninstalling removes the entry. |
| Microsoft Store | `quadrantmc`, an app execution alias. Windows lists it under Settings > Apps > Advanced app settings > App execution aliases. |
| AppImage | Bundled at `usr/bin/quadrantmc` inside the image but not on `PATH`. Run `./Quadrant*.AppImage --appimage-extract` and call `squashfs-root/usr/bin/quadrantmc` by path. |
| macOS | Bundled at `Quadrant.app/Contents/MacOS/quadrantmc` but not on `PATH`. Call it by that path or link it into a folder on your `PATH`. |

## Building

From the repository's root:

```sh
cargo build --release -p quadrant-cli
```

The crate is `quadrant-cli`; the binary lands in `target/release/quadrantmc`. The default build includes CurseForge and needs `ETERNAL_API_TOKEN` set, like the app; `--no-default-features --features launcher` leaves CurseForge out and builds without it. Quadrant ID, Sync, Share and telemetry use the app's other build-time credentials (`QUADRANT_OAUTH2_CLIENT_ID`, `QUADRANT_OAUTH2_CLIENT_SECRET`, `QUADRANT_API_KEY`). A build without them still works for everything else, and those commands name the missing variable.

The packages carry it beside the app: `scripts/stage-sidecars.sh` builds it and stages it for them.

## Global options

| Option | Meaning |
|---|---|
| `--json` | Print the result as JSON on stdout. Progress and notes stay on stderr. |
| `-q`, `--quiet` | Hide progress and notes. Warnings about part of a command failing still show. |
| `-v`, `--verbose` | Show backend logs on stderr. Repeat for more detail. `RUST_LOG` overrides it. |
| `--data-dir DIR` | Use another data folder instead of the desktop app's (`<data dir>/dev.mrquantumoff.mcmodpackmanager`). |
| `--api-url URL` | Quadrant API base URL. Also read from `QUADRANT_API_BASE_URL`. |
| `--keyring-service NAME` | Keep the Quadrant ID login under another OS keyring service. Also read from `QUADRANT_KEYRING_SERVICE`. |

Errors print on stderr and exit with status 1. Errors the backend classifies print in the same wording the app uses.

A sandbox that must not touch real data needs three things: `--data-dir` pointing at an empty folder, the Minecraft folder moved with `settings mc-folder <scratch folder>` before any modpack command, and `--keyring-service` set, since the keyring is not inside the data folder.

## Commands

### Modpacks

```sh
quadrantmc modpack list [--query TEXT] [--include-free]
quadrantmc modpack show NAME [--no-details]
quadrantmc modpack create NAME --loader fabric [--version 1.21.1]
quadrantmc modpack edit NAME [--rename NEW] [--version V] [--loader L]
quadrantmc modpack delete NAME [--yes]
quadrantmc modpack apply NAME
quadrantmc modpack clear
quadrantmc modpack export NAME [-o PATH] [--yes]
quadrantmc modpack updates NAME [--apply]
quadrantmc modpack identify NAME
quadrantmc modpack register NAME --id ID --source modrinth --download-url URL
quadrantmc modpack share NAME
quadrantmc modpack import CODE_OR_LINK [--name NAME] [--yes]
quadrantmc modpack folder [--open]
```

`list` orders modpacks as the app does: the applied one first, then the most recently synced, then by name. `create` defaults to the latest release. `clear` applies the empty `free` modpack, as the app's "Stop using" button does. `export` writes `./NAME.quadrantExport.zip` unless `-o` says otherwise, and asks before overwriting a file that is already there. `updates` lists the mods with another file to install, and beside them the links and the uploaded files, which nobody can check. With the setting `showUnupgradeableMods` on it lists every mod. It names every mod it couldn't look up or check, and exits with status 1 when there was one, after `--apply` has installed the updates it did find. `identify` matches files the modpack doesn't track and prints a `register` command for each candidate. `delete` asks first, and without a terminal to ask on it needs `--yes`. So does `import` when a local modpack already has the name it installs under, since installing over it deletes the files of its mods the imported copy lacks.

### Mods and packs

```sh
quadrantmc mod search [QUERY] [--source cf|mr]... [--type mod|resourcepack|shaderpack|modpack|datapack]
                      [--version V] [--loader L] [--category C]... [--open-source]
                      [--sort relevance|downloads|name|updated] [--offset N] [--limit N] [--modpack NAME]
quadrantmc mod info ID --source S
quadrantmc mod deps ID --source S
quadrantmc mod owners ID --source S
quadrantmc mod files ID --source S [--version V] [--loader L] [--offset N]
quadrantmc mod install ID --source S [--modpack NAME] [--version V] [--loader L]
                      [--file-id F] [--location LOC] [--with-deps]
quadrantmc mod remove MODPACK ID
quadrantmc mod update MODPACK ID
quadrantmc mod categories [--source S] [--type T]
```

`search` queries the providers enabled in settings, or only the ones named with `--source`. Results merge the way the search page merges them. A mod both providers found is one result: the row names the one the setting `preferredProvider` picks, and ends in `also` with the other's id. Relevance interleaves each provider's ranking; the other sorts sort the union. A category only one provider has limits the search to that provider, `--open-source` limits it to Modrinth, and a loader only Modrinth supports does the same. `--modpack` makes that modpack's version and loader the defaults.

`files` lists a mod's files, the newest first and up to 50 at a time, with the ids `install --file-id` takes.

`install` fills in what the install page would, but takes the mod from `--source` and nowhere else, whatever `preferredProvider` says. A mod goes into `--modpack`, else the last used modpack, the applied one, or the first. `--version` and `--loader` win; otherwise the install targets the modpack's own version and loader, and only a pack installed outside a modpack falls back to the last used ones or the latest release. The target prints on stderr before the download starts. Resource and shader packs go to the Minecraft folder plus any Prism instance linked to the named modpack, unless `--location` names a location from `content list`. Choices named on the command line are remembered for the next install, as the install page's pickers remember them. `--with-deps` also installs the dependencies not already in the modpack; the app never installs them on its own. Modrinth's dependency list includes optional dependencies, so it can pull in mods the mod doesn't require. A dependency that fails to install doesn't stop the others; the command names it and exits with status 1 at the end.

Every `ID` is a project id or, on Modrinth, a slug. `remove` and `update` find a mod by either one, whichever it was installed by.

Loaders: `fabric`, `forge`, `neoforge`, `quilt`, `liteloader`, `babric`, `bta-babric`, `java-agent`, `legacy-fabric`, `modloader`, `nilloader`, `ornithe`, `rift`. Sources: `curseforge` (`cf`) and `modrinth` (`mr`).

### Installed content and Prism Launcher

```sh
quadrantmc content list [--no-files]
quadrantmc content copy --from LOC --to LOC --type resourcepack|shaderpack (FILE... | --all)
quadrantmc content delete --location LOC --type T FILE... [--yes]
quadrantmc content folder --location LOC --type T [--open]

quadrantmc prism list
quadrantmc prism plan MODPACK
quadrantmc prism apply MODPACK INSTANCE
quadrantmc prism detach INSTANCE
```

Locations are `minecraft`, `prism:<instance>` or, for whoever has the [launcher](#instances), `instance:<id>`. Prism support is on by default; turn it off with `settings set prismLauncher false`.

### Instances

`instance` and `minecraft` are for the Quadrant IDs that Quadrant's launcher was turned on for, which happens step by step. For anybody else they aren't in the help, and calling one, for its own help too, ends with an error that says so. Before one of them runs, `quadrantmc` asks the server whether it was turned on, unless the server said within the last hour that it was. Without a connection, the last answer counts. A command always works while a game or an install is under way, whichever Quadrant process started it. The rest of the help asks nobody: it goes by the last answer.

An instance is a game folder of Quadrant's own with a Minecraft version, a mod loader and its options. Commands take its id or its name.

```sh
quadrantmc instance list
quadrantmc instance show ID
quadrantmc instance create NAME [--minecraft latest|snapshot|VERSION] [--loader none|LOADER] [--loader-version latest|recommended|VERSION] [--modpack NAME | --for-modpack NAME] [options]
quadrantmc instance set ID [--name NAME] [--minecraft VERSION] [--loader LOADER] [--loader-version VERSION] [--modpack NAME [--take-game] | --no-modpack] [--account ACCOUNT|default] [options] [--unset OPTION,…]
quadrantmc instance duplicate ID NAME
quadrantmc instance delete ID [--yes]
quadrantmc instance export ID [-o PATH] [--yes] [--without PART]... [--with PART]...
quadrantmc instance versions [--all]
quadrantmc instance loaders MINECRAFT [--loader LOADER]
quadrantmc instance java [--check PATH]
quadrantmc instance install ID [--repair]
quadrantmc instance play ID [--modpack NAME] [--account ACCOUNT] [--offline | --password-stdin | --demo] [--detach]
quadrantmc instance play --modpack NAME [--new] [--account ACCOUNT] [--offline | --password-stdin | --demo] [--detach]
quadrantmc instance bind MODPACK ID
quadrantmc instance unbind MODPACK
quadrantmc instance stop ID [--force]
quadrantmc instance logs ID [-n LINES | --folder]
```

The options of `create` and `set` say how the game starts: `--java auto|MAJOR|VENDOR-MAJOR|PATH`, `--min-memory MB`, `--max-memory MB`, `--jvm-args ARGS`, `--game-args ARGS`, `--env NAME=VALUE`, `--wrapper COMMAND`, `--pre-launch COMMAND`, `--post-exit COMMAND`, `--window default|fullscreen|WIDTHxHEIGHT`, `--world FOLDER`, `--server ADDRESS` and `--graphics default|zink`. A vendor is `temurin`, `zulu`, `semeru` or `mojang`, as in `zulu-21`; without one it is `temurin`. What an instance doesn't say comes from the settings, and `--unset` goes back to that. The first `--env` of an instance starts from the variables in the settings, since the game gets those of one place only. `--world` and `--server` are unset with `quick-play`.

`show` also says when the instance's modpack is made for another Minecraft version or loader (`modpackMadeFor` in JSON), and when its mods come from a folder that isn't its modpack's or no longer exists (`strayMods`). `--no-modpack` gives it its own mods back. `play` refuses to start an instance with a loader whose modpack was deleted, because worlds lose the blocks of mods that are missing.

`export` writes `./NAME.zip` unless `-o` names another file or a folder, for Prism Launcher's "Add Instance", and asks before overwriting a file. A PART is `settings`, `commands` (the path of Java, the variables and the commands), `worlds` or one as `saves/FOLDER`, `mods`, `config`, `resourcepacks`, `shaderpacks`, `screenshots`, `options`, or the name of something else in the game's folder. All are in it except `commands`, `screenshots`, the history of commands, hidden folders and mods that were set aside, which `--with` adds. `--without` takes the names above for an instance that has nothing of the kind too.

`play --modpack` gives the instance the modpack first, which takes the place of the one it had. Without an instance it plays with the one the modpack is bound to, else with the last one that had it, else with a new one; `--new` always makes a new one. `bind` has a modpack always played with one instance, and several modpacks can share it. The instance gets the modpack when that is played.

`play` downloads what is missing, starts the game and prints its log on stderr until it ends. It fails when the game crashed. Ctrl+C asks the game to save and end, and a second one ends it at once. With `--detach` the command returns once the game runs, and the game goes on without it. What the game prints from then on, its exit code and the post-exit command are lost. The game's own files in `logs` stay. `stop` ends a game that the app or another command started too.

Playing needs a Minecraft account that is connected in the app. The default one plays, unless the instance has one of its own (`set --account`) or `play --account` names another for this start. An account goes by its Minecraft name or `uuid`. When the one that was chosen is no longer connected, `play` fails instead of taking another. If the sign-in has a password that this computer doesn't know yet, unlock it in the app or pass it on stdin with `--password-stdin`.

When Mojang's or Quadrant's servers can't be reached, whoever has played on this computer before plays offline. `--offline` plays that way on purpose, with your own name, and servers that check accounts don't let you in then. It takes one online start with the account on this computer first. After 30 days it checks the account again, if there is a connection. If that takes a Minecraft password this computer doesn't have, play once without `--offline` and with `--password-stdin`. `--demo` needs no account. Minecraft has it since 1.6.

### Quadrant ID, Minecraft, notifications and Sync

```sh
quadrantmc account login [--no-browser]
quadrantmc account logout
quadrantmc account info
quadrantmc account open | register

# As `instance`, only with the launcher.
quadrantmc minecraft status
quadrantmc minecraft default ACCOUNT
quadrantmc minecraft disconnect [ACCOUNT] [--yes]
quadrantmc minecraft skin list
quadrantmc minecraft skin add FILE [--name NAME] [--model classic|slim]
quadrantmc minecraft skin edit SKIN [--name NAME] [--model classic|slim]
quadrantmc minecraft skin delete SKIN [--yes]
quadrantmc minecraft skin sync [SKIN]
quadrantmc minecraft skin unsync SKIN
quadrantmc minecraft skin folder
quadrantmc minecraft skin worn [--account ACCOUNT]
quadrantmc minecraft skin wear [SKIN] [--cape CAPE|none] [--account ACCOUNT]
quadrantmc minecraft skin reset [--account ACCOUNT]

quadrantmc notifications list [--all]
quadrantmc notifications read ID
quadrantmc notifications accept ID | decline ID
quadrantmc notifications watch

quadrantmc sync list
quadrantmc sync push MODPACK [--force]
quadrantmc sync pull MODPACK_ID [--name NAME] [--yes]
quadrantmc sync members MODPACK_ID
quadrantmc sync invite MODPACK_ID USERNAME [--admin]
quadrantmc sync kick MODPACK_ID USERNAME
quadrantmc sync delete MODPACK_ID [--yes]
quadrantmc sync share MODPACK_ID
```

`account login` signs in the way the app does. It opens the browser and prints the link, then waits up to five minutes for the redirect on the first free port of `127.0.0.1:4000` to `4005`. The login lands in the OS keyring, so the desktop app is signed in too, and `account logout` signs both out.

`minecraft status` shows the Minecraft accounts connected to your Quadrant ID, the default one first, whether their saved sign-ins have a password and whether this computer still needs it. `minecraft default` has another one play wherever none is chosen, on every computer. `minecraft disconnect` deletes the saved sign-in of an account for every computer. With several accounts it has to be named. It asks first, and without a terminal to ask on it needs `--yes`. All of them need a sign-in made since your Quadrant ID has the launcher; an older one gets "sign in to Quadrant ID again", which `account login` does. Connecting an account and its password are in the app only.

`minecraft skin` keeps PNG skins in the folder `skins` of the data folder. A picture you put there yourself is in the list too. `wear` puts one on, a cape or both, and `reset` goes back to the skin the game gives you. Everybody who sees you play sees the change. The skin you wore before is added to the skins first. Nothing is sent when you wear it already, and a change that Minecraft refuses isn't tried again. After it says that there were too many, `quadrantmc` and the app send none for five minutes. `worn` shows the skin and the capes. Without `--account` they are about the default account.

`skin sync SKIN` keeps a skin with your Quadrant ID, so that it is on all your computers and on the website. That takes a sign-in, but no Minecraft account. Nothing is sent before you ask for it, and how many skins you can sync depends on your Quadrant ID. `skin sync` alone gets the skins that were synced elsewhere, and takes over and sends changed names and models. When a skin was changed in both places, the account's change counts. The app does the same when it shows the skins. `unsync` takes a skin from your Quadrant ID, and every computer keeps it. `delete` takes a synced one from your Quadrant ID too, and your other computers keep it as an ordinary skin. A skin that was only taken out of the folder comes back. `edit` and `delete` sync a synced skin by themselves. If that fails, the change stands, the reason is printed on stderr, and the next sync makes up for it. `skin list` marks the synced ones (`synced` in JSON). `sync` and `unsync` print how many skins your Quadrant ID has and may have (`files`, `count` and `limit` in JSON).

`notifications list` hides what the app hides: modpack update notices when they are turned off, and ones for updates you made yourself. `--all` shows them. `notifications watch` prints new notifications until Ctrl+C or until the sign-in ends, one JSON object per line under `--json`. It does so by running the desktop app's background workers, which change state, not only read it. Settings sync may pull the cloud settings over the local ones or push the local ones. When `autoQuadrantSync` is on, modpacks with a remote update get it applied. The notification cursor, which the desktop app shares, moves forward: an app that is already running and signed in still shows every notification, but one started later may not show those printed before.

`sync list` shows the modpacks you have here first, in the order of `modpack list`, then the ones that are only in the cloud. `sync push` refuses to overwrite a newer cloud copy unless `--force` is passed. `sync pull` installs the cloud copy under the name of the local modpack it is linked to, and like `modpack import` it asks before replacing a local modpack.

While `autoQuadrantSync` is on, which is the default, any command that changes a synced modpack also pushes it. The change stands even if that push fails, and the reason is printed on stderr. An automatic push never adds a modpack to the cloud. It is skipped when the cloud copy was deleted, when your account can't reach it, or when the modpack was last synced by a version that didn't record its cloud id. `sync push` still pushes such a modpack. A push skipped for one of these reasons, or because the cloud copy is newer, only shows with `-v`.

### Uploaded mods

```sh
quadrantmc uploads list
quadrantmc uploads unknown MODPACK
quadrantmc uploads add MODPACK FILE [--yes]
quadrantmc uploads delete ID [--yes]
```

An upload lets a shared or synced modpack carry a jar no provider publishes. Anyone who has its link can download it, and only accounts allowed to upload mods can add one.

`unknown` lists the files in a modpack's folder that the modpack doesn't track, and says of each whether it can be uploaded. It needs no account. A file it reports as published on Modrinth or CurseForge can't be uploaded; `modpack identify` shows how to add it from there. `add` uploads one of the listed files and adds it to the modpack. If the file doesn't fit your limits but someone else uploaded the same one, it asks whether to use their copy, which they can delete at any time, and `--yes` agrees in advance. `list` shows your uploads, their ids and links, and how much of your limits they take. `delete` asks first, since modpacks that use the file can't download it afterwards unless someone else uploaded it too.

### Settings

```sh
quadrantmc settings list
quadrantmc settings get KEY
quadrantmc settings set KEY VALUE
quadrantmc settings unset KEY
quadrantmc settings mc-folder [PATH | --reset]
quadrantmc settings push | pull
```

`set` stores JSON literals (`true`, `100`, `{"a":1}`) as JSON and anything else as text. Keys that hold text, like `lastUsedVersion` or `mcFolder`, stay text even when the value looks like a number. A value the setting can't have, such as a `uiScale` of 10, is refused. Changing a setting that settings sync covers updates `lastSettingsUpdated`, as in the app, so the next sync takes the local copy as the newest. Turning `collectUserData` on or off sends or withdraws telemetry right away, as the settings page does, so a build without `QUADRANT_API_KEY` refuses to change it. `mcFolder` and `prismLauncherFolder`, whether set with `set` or `mc-folder`, must name an existing folder and are stored as absolute paths.

### Links and everything else

```sh
quadrantmc open LINK [--modpack NAME] [--version V] [--loader L] [--name NAME] [--yes]
quadrantmc versions
quadrantmc news
quadrantmc telemetry info | send | remove
```

`open` takes the links the app registers for: `curseforge://install?addonId=…`, `modrinth://mod/<id>` (also `resourcepack`, `shader`, and wrapped `modrinth://https://modrinth.com/mod/<id>` links), `quadrantnext://modrinth|curseforge|modpack|login…`, and `https://usequadrant.dev/modpack/<code>`. Mod links install like `mod install`, modpack links import like `modpack import`, `quadrantnext://modpack?name=<name>` shows a modpack like `modpack show`, and login links finish a sign-in started by `account login`.

### Instead of `invoke`

Versions up to 27.1.0-preview.8 also had `quadrantmc invoke COMMAND [JSON]`, which called a host command by its internal name. It is gone. Scripts that used it call the command for the job and add `--json` to read the result. The ones whose names differ most:

| `invoke` | Now |
|---|---|
| `get_config_value`, `set_config_value`, `remove_config_value` | `settings get`, `settings set`, `settings unset` |
| `get_minecraft_folder`, `get_modpacks_folder` | `settings mc-folder`, `modpack folder` |
| `frontend_apply_modpack` | `modpack apply` |
| `check_mod_updates` | `modpack updates` |
| `install_modpack` | `modpack import`, or `sync pull` for a synced modpack |
| `get_installed_content` | `content list` |
| `get_prism_instances`, `get_prism_sync_plans` | `prism list`, `prism plan` |
| `get_mod_uploads`, `list_unknown_mods`, `upload_unknown_mod`, `delete_mod_upload` | `uploads list`, `uploads unknown`, `uploads add`, `uploads delete` |
| `get_synced_modpacks`, `sync_modpack` | `sync list`, `sync push` |
| `share_modpack`, `get_quadrant_share_modpack` | `modpack share`, `modpack import` |
| `answer_invite` | `notifications accept`, `notifications decline` |
| `get_quadrant_settings`, `submit_quadrant_settings` | `settings pull`, `settings push` |

## Examples

```sh
quadrantmc modpack create "Survival" --loader fabric --version 1.21.1
quadrantmc mod search sodium --modpack Survival --limit 5
quadrantmc mod install AANobbMI --source modrinth --modpack Survival
quadrantmc mod install 238222 --source curseforge --modpack Survival
quadrantmc modpack updates Survival --apply
quadrantmc modpack apply Survival
quadrantmc --json modpack list | jq '.[].name'
```

## Not in the CLI

These belong to the desktop shell and have no CLI command: the app updater, windows, the tray, zoom, the UI language and decorations, file watching, and the last opened page. Connecting a Minecraft account and setting its password are in the app only too, in builds with the feature `launcher`.
