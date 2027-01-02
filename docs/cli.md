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
| AppImage | Bundled at `usr/bin/quadrantmc` inside the image but not on `PATH`. Run `./Quadrant*.AppImage --appimage-extract` and call `squashfs-root/usr/bin/quadrantmc` by path. `./Quadrant*.AppImage mcp …` runs the `mcp` command without that. |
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
| `--json` | Print the result as JSON on stdout. Progress and notes stay on stderr, and so does a failure of the command, as JSON too. |
| `--color WHEN` | `auto`, `always` or `never`. `auto` colors what a terminal shows, unless `NO_COLOR` is set. |
| `-q`, `--quiet` | Hide progress and notes. Warnings about part of a command failing still show. |
| `-v`, `--verbose` | Show backend logs on stderr. Repeat for more detail. `RUST_LOG` overrides it. |
| `--data-dir DIR` | Use another data folder instead of the desktop app's (`<data dir>/dev.mrquantumoff.mcmodpackmanager`). |
| `--api-url URL` | Quadrant API base URL. Also read from `QUADRANT_API_BASE_URL`. |
| `--keyring-service NAME` | Keep the Quadrant ID login under another OS keyring service. Also read from `QUADRANT_KEYRING_SERVICE`. |

Errors print on stderr and exit with status 1, and arguments that make no sense with 2, always as text. Errors the backend classifies print in the same wording the app uses. A modpack's name that is nearly right gets the right one suggested.

`quadrantmc completions bash|elvish|fish|powershell|zsh` prints completions for that shell, for example `quadrantmc completions fish > ~/.config/fish/completions/quadrantmc.fish`.

### Output for scripts

In a terminal, a list is a table with headings that fits the window. Long texts are shortened there, but never ids, and columns that nothing is in are left out. Into a pipe or a file, a list has no headings and no colors, a tab between its columns, all columns even when they are empty, and whole texts. So `quadrantmc modpack list | cut -f1` prints the names.

For anything more, use `--json`:

- A command that lists or shows something prints that as JSON.
- One that only does something prints `{"message": "…"}`.
- A failure prints `{"error": {"message": "…", "code": "…"}}` on stderr. `code` is the same in every version, such as `errorModpackMissing`, or `null` where there is none.

Up to 27.1.1-preview.14, `--json` printed `null` for what only did something and failures as plain text, and lists had two or more spaces between their columns everywhere.

A sandbox that must not touch real data needs three things: `--data-dir` pointing at an empty folder, the Minecraft folder moved with `settings mc-folder <scratch folder>` before any modpack command, and `--keyring-service` set, since the keyring is not inside the data folder.

## Commands

### Modpacks

```sh
quadrantmc modpack list [--query TEXT] [--include-free]
quadrantmc modpack show NAME [--no-details]
quadrantmc modpack create NAME --loader fabric [--version 1.21.1]
quadrantmc modpack edit NAME [--rename NEW] [--version V] [--loader L]
quadrantmc modpack history NAME [POINT]
quadrantmc modpack go-back NAME POINT
quadrantmc modpack delete NAME [--yes]
quadrantmc modpack apply NAME
quadrantmc modpack clear
quadrantmc modpack move NAME --version V [--loader L] [--name NEW] [--leave-out] [--plan]
quadrantmc modpack compare NAME OTHER | --code CODE | --file FILE | --synced ID
quadrantmc modpack export NAME [--format quadrant|modrinth|curseforge] [-o PATH] [--with-off] [--yes]
                      [--plan] [--pack-version V] [--no-settings] [--no-content] [--with-blocked] [--without-server]
quadrantmc modpack updates NAME [--apply]
quadrantmc modpack identify NAME
quadrantmc modpack register NAME --id ID --source modrinth --download-url URL
quadrantmc modpack share NAME [--with-off] [--without-server]
quadrantmc modpack import CODE_OR_LINK_OR_FILE [--name NAME] [--with-optional] [--memory MB] [--yes]
quadrantmc modpack install ID --source S [--file-id F] [--name NAME] [--with-optional] [--memory MB] [--yes]
quadrantmc modpack add-file NAME FILE... [--dry-run]
quadrantmc modpack missing NAME [--take FILE]... [--look FOLDER] [--leave-out]
quadrantmc modpack note NAME [TEXT | --clear]
quadrantmc modpack tag NAME [TAG... [--remove]]
quadrantmc modpack folder [--open]
```

`list` orders modpacks as the app does: the applied one first, then the most recently synced, then by name. `create` defaults to the latest release. `clear` stops applying a modpack and puts back the mods that were there before one was applied, as the app's "Stop using" button does. `export` writes `./NAME.quadrantExport.zip` unless `-o` says otherwise, and asks before overwriting a file that is already there. `export` and `share` leave out what is turned off unless `--with-off` is passed. It stays off in an archive, while a share code has it turned on. `updates` lists the mods, resource packs and shaders with a newer file for the modpack's version and loader, and beside them the links and the uploaded files, which nobody can check. With the setting `showUnupgradeableMods` on it lists all of them, also the locked ones. A file older than the installed one is never an update, and neither is anything while the provider no longer knows the installed file. `--apply` installs all of them, with the mods the new files need. `updates` names every mod it couldn't check, and exits with status 1 when there was one, after `--apply` has installed the updates it did find. `show` says of each mod whether it is off, locked, or has its own choice about prereleases. `identify` matches files the modpack doesn't track and prints a `register` command for each candidate. `delete` asks first, and without a terminal to ask on it needs `--yes`. What it deletes can be [put back](#what-was-deleted). So does `import` when a local modpack already has the name it installs under, since installing over it deletes the files that the imported copy lacks.

`history` lists what was changed in a modpack on this computer, by whatever did it: the app, a command or a pulled update from Quadrant Sync. One command is one change, however many mods it was about. Each has a number, and with one `history` shows what is different from how the modpack is now. `go-back` with the number makes the modpack what it was before that change, with its files, its version and loader, what was turned off and which updates are offered. That undoes the later changes too, and is a change of its own, so it prints the number that leads forward again. It is refused while the modpack is being played. If it was cut short, for example by a power cut, the next change or start of the game finishes it first. A synced modpack is pushed afterwards like after any edit. Turning mods on and off several times within five minutes is one change. The last 30 changes of the last 30 days are kept, and fewer while the drive is nearly full. They go where the modpack goes when it is renamed, deleted or put back. Copies, exports and shares don't have them.

A modpack has resource packs and shaders beside its mods. `show` lists them apart, and every command that takes a mod's `ID` takes theirs. Applying a modpack puts them among the game's own ones, one by one, and applying another one or `clear` takes only those back. A file of yours with the same name stays, and the command names it on stderr. It names what couldn't be put there too, which comes when the modpack is applied again.

`note` writes down why a modpack is the way it is, in up to 2000 characters, and `tag` gives it up to 10 tags of up to 30 characters. Without a text or a tag they print what there is. `tag` adds to the tags there are, and `--remove` takes some away. `mod note` and `mod tag` do the same for one mod, resource pack or shader in a modpack. `list --query` finds modpacks by their notes and tags, `list --query "#tag"` only those with that very tag, and `show` prints them. Several tags can be written as one argument with commas between them, also for `--remove`. Nobody else gets them: they aren't in a share code or an export, and the other members of a synced modpack don't see them. The notes of a modpack in Quadrant Sync are kept with your Quadrant ID (see `sync library`), and those of any other modpack stay on this computer. They go along when the modpack is renamed, duplicated, deleted or put back, and a mod keeps them when it is updated or comes from the other provider. Tags are not the groups that the app's list has: a modpack is in one group, and can have many tags.

#### Another Minecraft version, and comparing

`move` makes a copy of a modpack for another Minecraft version, another loader or both, and leaves the modpack itself as it is. The copy is called what the modpack is, with the new version in it, or what `--name` says. `--plan` changes nothing and lists everything in the modpack by what there is of it: a file that is ready, only a beta or an alpha, only one on the website it isn't from, nothing yet, or something that can't be told, as for a link, an uploaded file, a file only this computer has, or a website that didn't answer. NeoForge 1.20.1 runs what was made for Forge 1.20.1, so that counts there too. What the new files need comes along, and the command says what can't, what is needed but off, and what doesn't work together. What has no file for the target is in the copy but off, with the file it has now; `--leave-out` leaves it out. What is off stays off, and locks and choices about prereleases are kept. The other website is only asked while it is on in the settings. A modpack whose loader Quadrant doesn't know needs `--loader`. When a website says it is asked too much, `move` waits up to a minute for it. All of the copy is made or, when it fails or is stopped with Ctrl+C, nothing.

`compare` shows what another modpack has that yours doesn't, what only yours has, and what both have as another file, or on in one and off in the other. The other one is a modpack on this computer, one behind a share code, which spends no use of it, one in a file, or one in Sync, by the id `sync list` shows. What is off is only compared where both say it, which a share code and Sync don't. `mod install` adds what you miss.

#### Modpacks as files

`import` also takes a file: a `.mrpack`, a CurseForge `.zip` or what `export` wrote. It always makes a new modpack, under the name the file has, with a number if that is taken, or under `--name`. `install` does the same with a modpack from Modrinth or CurseForge, found with `mod search --type modpack`; without `--file-id` it takes the newest release. Either leaves all of the modpack or, when it fails or is stopped with Ctrl+C, nothing. Mods that the modpack leaves to the player come turned off unless `--with-optional` is given. When a modpack downloads from websites other than Modrinth and CurseForge, or brings files that come from no website, both say so and ask first; `--yes` answers that.

Resource packs and shaders of an imported modpack become a part of it. Its settings, and packs that are unzipped, belong in a game's folder. Whoever has the [launcher](#instances) gets an instance for it that has them, with the modpack's version and loader; `--memory` sets how much memory it gets, otherwise what the modpack asks for, and never more than three quarters of what the computer has. For anybody else they are left out, and the command says how many there were.

Some authors on CurseForge don't let other apps download their files. Quadrant then looks for the same file on Modrinth, by its hash. The files it finds nowhere are listed with their pages, for you to download them in the browser. `missing` lists them again. `--look` takes every one of them that is in a folder, such as your downloads, and `--take` a single file. A file is only taken when its hash is the expected one, whatever it is called. `--leave-out` stops asking for the rest, unless `--look` found one that can't be taken.

`add-file` copies mods, resource packs and shaders into the modpack and leaves the files where they are. It says of each what it is, whether it is made for another loader or Minecraft version, and what is there already. One that Modrinth or CurseForge has is listed in the modpack like any other mod; the rest stay on this computer, without updates, and aren't shared. `--dry-run` only looks. The command exits with status 1 when a file couldn't be added.

`export --format` writes a file for other launchers. `--plan` first shows what goes in as a link and what has to go in as a file because nobody publishes it. A file that is only published on the other site is left out with a warning, unless `--with-blocked` puts a copy in, for which you need its author's permission if you publish the export. Mods that are turned off are left out; `--with-off` adds them as optional ones. The settings, and resource packs and shaders that the modpack doesn't have, come from the game that plays it; `--no-content` leaves out all resource packs and shaders. The same modpack gives the same file, byte for byte.

#### Modpacks and servers

Only with the [launcher](#instances).

```sh
quadrantmc modpack server NAME [--set ADDRESS [--name NAME] | --remove]
quadrantmc modpack export-server NAME [--plan] [-o PATH] [--zip] [--leave-out MOD]... [--keep MOD]...
                      [--with PART]... [--without PART]... [--memory MB] [--yes]
```

`server` says which server a modpack is for, or sets it. The instances that play the modpack get it in their list of servers, once: one that you delete there doesn't come back. `--remove` leaves it in those lists. The address goes along in share codes and in the archive that `export` writes without `--format`, and both commands say so. `--without-server` leaves it out. `import` shows the address that came with a modpack before it installs anything. Quadrant Sync doesn't carry it, so it stays as it is on each computer. `instance play --modpack NAME --join` starts the modpack and joins its server. Nothing else connects to it.

`export-server` makes a folder that runs the modpack as a server, or a zip with `--zip` or a PATH that ends with `.zip`. It works for Fabric, Quilt, Forge and NeoForge. In it are the mods that servers run, parts of the game's folder, the server of Minecraft and the loader from where they are published, `start.sh` and `start.bat`, and a `README.txt`. A folder has to be new or empty.

Mods that only players need stay out. First the mod's own file says so, then Modrinth or CurseForge. A mod of which nobody says it goes in, and the list names it. `--plan` only prints that list with who says what, and what each mod needs that the server wouldn't have. `--leave-out` and `--keep` change it, by the name of a mod or of its file. The settings of mods go along. A PART is one of those of `instance export`, and `--plan` names those there are. `--memory` is the most that the server takes; otherwise it is what Quadrant suggests for this computer.

Nobody agrees to Minecraft's EULA for you. The server ends right after its first start until you do that in its `eula.txt`, as `README.txt` says. The folder has Mojang's server in it, so don't publish it.

### Mods and packs

```sh
quadrantmc mod search [QUERY]... [--source cf|mr]... [--type mod|resourcepack|shaderpack|modpack|datapack]
                      [--version V] [--loader L] [--category C]... [--open-source]
                      [--sort relevance|downloads|name|updated] [--offset N] [--limit N] [--modpack NAME]
quadrantmc mod info ID... --source S
quadrantmc mod deps ID... --source S [--version V] [--loader L] [--file-id F]
quadrantmc mod owners ID --source S
quadrantmc mod files ID... --source S [--version V] [--loader L] [--offset N]
quadrantmc mod install ID... --source S [--modpack NAME] [--version V] [--loader L]
                      [--file-id F] [--location LOC] [--with-deps|--without-deps] [--dry-run]
quadrantmc mod changelog ID... --source S [--file-id F]
quadrantmc mod changelog ID... --modpack MODPACK [--file-id F]
quadrantmc mod update MODPACK ID...
quadrantmc mod remove MODPACK ID... [--with-dependents]
quadrantmc mod off MODPACK ID... [--with-dependents]
quadrantmc mod on MODPACK ID... [--with-deps]
quadrantmc mod needs MODPACK ID...
quadrantmc mod lock MODPACK ID...
quadrantmc mod unlock MODPACK ID...
quadrantmc mod prereleases MODPACK default|always|never ID...
quadrantmc mod note MODPACK ID [TEXT | --clear]
quadrantmc mod tag MODPACK ID [TAG... [--remove]]
quadrantmc mod favorites list [--type T]
quadrantmc mod favorites add ID --source S
quadrantmc mod favorites remove ID... [--source S]
quadrantmc mod favorites install [ID...] --modpack NAME [--type T] [--dry-run]
quadrantmc mod categories [--source S] [--type T]
```

`search`, `info`, `deps`, `files`, `changelog` and `install` take several at once. An id from another provider than `--source` says so itself, as in `curseforge:238222`, and with all of them like that `--source` can be left out. Several searches, such as `mod search sodium iris "fabric api"`, or several ids answer with one entry each, which in `--json` has the `query` or the `id` and `source` with its `result` or `error`. One alone is answered as ever. `mod install` with several ids needs `--modpack`, installs for its version and loader with everything they need, and is one step in the modpack's history. What the modpack has already stays as it is, and what it can't have is left out and fails the command after the rest is in. `--file-id`, `--version`, `--loader`, `--location` and `--without-deps` take one id. The same mod asked for from both providers is installed once.

`search` queries the providers enabled in settings, or only the ones named with `--source`. Results merge the way the search page merges them. A mod both providers found is one result: the row names the one the setting `preferredProvider` picks, and ends in `also` with the other's id. Relevance interleaves each provider's ranking; the other sorts sort the union. A category only one provider has limits the search to that provider, `--open-source` limits it to Modrinth, and a loader only Modrinth supports does the same. `--modpack` makes that modpack's version and loader the defaults.

`files` lists a mod's files, the newest first and up to 50 at a time, with the ids `install --file-id` takes. A beta or an alpha is marked. `deps` lists what a file, the newest unless you say otherwise, needs, goes well with and doesn't work with.

`install` fills in what the install page would, but takes the mod from `--source` and nowhere else, whatever `preferredProvider` says. A mod goes into `--modpack`, else the last used modpack, the applied one, or the first. `--version` and `--loader` win; otherwise the install targets the modpack's own version and loader, and only a resource pack or shader installed outside a modpack falls back to the last used ones or the latest release. The target prints on stderr before the download starts. A resource pack or shader goes into the modpack that `--modpack` names, or to the `--location` from `content list`, or with neither into the Minecraft folder. Choices named on the command line are remembered for the next install, as the install page's pickers remember them. `--with-deps` also installs what the mod's file needs, and what that needs in turn, as far as the modpack doesn't have it from either provider. What the modpack has turned off is turned on. Mods that are only suggested stay out, and mods that don't work together are named. A needed mod that can't be had doesn't stop the others; the command names it and exits with status 1 at the end. `--dry-run` says all of this and installs nothing.

The newest file is the newest release for the version and loader. Betas and alphas count too while the setting `modPrereleases` is on, or while there is no release at all. `prereleases` decides it for single mods of a modpack, and `lock` keeps updates of a mod from being offered at all. Both only count on this computer.

`update` and `modpack updates --apply` bring along what the new files need. An update that can't be had, itself or something it needs, doesn't stop the others; the command names it, the modpack keeps the file it has, and the exit status is 1.

`off` keeps a mod's file under a name that ends in `.disabled`, which the game doesn't load. It only counts on this computer, and Sync keeps the mod for the others. An update of a mod that is off stays off. `off` and `remove` name the mods that need what goes, and with `--with-dependents` include them; `on` does the same with what is needed. `needs` only looks. All of these read the jars, so they also know mods from links and uploads. A modpack that is being played can't be changed this way.

`favorites` keeps up to 500 projects you like. It needs no Quadrant ID, and with one they are on all your computers (see `sync library`). `favorites install` adds them to a modpack with everything they need, all of them or only the ones named. It first says which of them have no file for the modpack's version and loader, and then installs the others; the exit status is 1 when there were some. What the modpack has already stays as it is. `--dry-run` only looks.

`changelog` prints what a file changes, or with `--modpack` everything between the file the modpack has and the one it can be updated to.

Every `ID` is a project id or, on Modrinth, a slug. Commands that take a `MODPACK` find a mod by either one, whichever it was installed by. `on`, `off`, `needs` and `remove` also take the name of a file the modpack doesn't track, as `uploads unknown` lists it, such as `mine.jar` or `shaderpacks/Mine.zip`.

Loaders: `fabric`, `forge`, `neoforge`, `quilt`, `liteloader`, `babric`, `bta-babric`, `java-agent`, `legacy-fabric`, `modloader`, `nilloader`, `ornithe`, `rift`. Sources: `curseforge` (`cf`) and `modrinth` (`mr`).

### Installed content and Prism Launcher

```sh
quadrantmc content list [--no-files]
quadrantmc content copy --from LOC --to LOC --type resourcepack|shaderpack (FILE... | --all)
quadrantmc content delete --location LOC --type T FILE... [--yes]
quadrantmc content on | off --location LOC --type T FILE...
quadrantmc content updates --location LOC --type T
quadrantmc content update --location LOC --type T [FILE...]
quadrantmc content rules --location LOC --type T FILE [--lock | --unlock] [--prereleases default|always|never]
quadrantmc content folder --location LOC --type T [--open]

quadrantmc prism list
quadrantmc prism plan MODPACK
quadrantmc prism apply MODPACK INSTANCE
quadrantmc prism detach INSTANCE
```

Locations are `minecraft`, `prism:<instance>` or, for whoever has the [launcher](#instances), `instance:<id>`. Prism support is on by default; turn it off with `settings set prismLauncher false`.

Whoever has the [launcher](#instances) can turn it off, with `settings set launcher false`. Then its commands are hidden and refused, and `instance:<id>` is no location. The instances stay, and `settings set launcher true` brings everything back.

They can also play in Quadrant alone, with `settings set launcherOnly true`. Then `minecraft` and `prism:<instance>` are no locations, `prism` lists nothing, and `modpack apply` and `modpack clear` are refused. What was applied stays applied, and `settings set launcherOnly false` brings everything back. `instance import` still reads the instances of Prism Launcher.

`off` keeps a pack where it is and hides it from the game; if the game starts meanwhile, it forgets that the pack was chosen. `updates` finds out by what is in the files which project each belongs to, and which have a newer file for the Minecraft version of the location. For the Minecraft folder that is the version of the applied modpack, or any without one. `update` installs those, or only the ones named, and the game's own settings and those of Iris and OptiFine name the new file. `rules` decides about one pack: `--lock` keeps it as it is, and `--prereleases` says whether it gets alphas and betas, which otherwise the settings do. Nothing in an `instance:` location changes while its game runs. `list` says which files are there for the modpack that is applied. Those can be turned off here, but `update` leaves them alone and `delete` refuses them: that is done in the modpack.

### What was deleted

```sh
quadrantmc deleted list
quadrantmc deleted restore ID
quadrantmc deleted delete ID [--yes]
```

Modpacks, installed packs and, with the [launcher](#instances), instances, worlds, screenshots and data packs can be put back for 30 days after they were deleted, or for less when the drive is nearly full. `restore` takes the id from `list`, or the beginning of it. When something else has the name by then, what comes back gets a number. A modpack goes back to the Minecraft folder and the instances that had it, unless they have another one now; Prism Launcher's instances need it applied again. An instance that runs meanwhile doesn't get it, which `restore` says. If the modpack is always played with that one, `quadrantmc instance play --modpack NAME` gives it back, and `instance play` with the instance alone starts it without the modpack. What was in an instance that was deleted too comes back after the instance. The app deletes for good what is too old when it starts; `delete` does it at once.

### Instances

`instance`, `world`, `server`, `screenshot`, `datapack` and `minecraft` are for the Quadrant IDs that Quadrant's launcher was turned on for, which happens step by step. For anybody else they aren't in the help, and calling one, for its own help too, ends with an error that says so. Before one of them runs, `quadrantmc` asks the server whether it was turned on, unless the server said within the last hour that it was. Without a connection, the last answer counts. A command always works while a game or an install is under way, whichever Quadrant process started it. The rest of the help asks nobody: it goes by the last answer.

An instance is a game folder of Quadrant's own with a Minecraft version, a mod loader and its options. Commands take its id or its name.

```sh
quadrantmc instance list
quadrantmc instance show ID
quadrantmc instance create NAME [--minecraft latest|snapshot|VERSION] [--loader none|LOADER] [--loader-version latest|recommended|VERSION] [--modpack NAME | --for-modpack NAME] [options]
quadrantmc instance set ID [--name NAME] [--minecraft VERSION] [--loader LOADER] [--loader-version VERSION] [--modpack NAME [--take-game] | --no-modpack] [--account ACCOUNT|default] [options] [--unset OPTION,…]
quadrantmc instance duplicate ID NAME
quadrantmc instance delete ID [--yes]
quadrantmc instance export ID [-o PATH] [--yes] [--without PART]... [--with PART]...
quadrantmc instance import PATH
quadrantmc instance versions [--all]
quadrantmc instance loaders MINECRAFT [--loader LOADER]
quadrantmc instance java [--check PATH]
quadrantmc instance install ID [--repair]
quadrantmc instance play ID [--modpack NAME] [--account ACCOUNT] [--offline | --password-stdin | --demo] [--world WORLD | --server ADDRESS | --join] [--any-java] [--record] [--no-backup] [--detach]
quadrantmc instance play --modpack NAME [--new] [--account ACCOUNT] [--offline | --password-stdin | --demo] [--world WORLD | --server ADDRESS | --join] [--any-java] [--record] [--no-backup] [--detach]
quadrantmc instance bind MODPACK ID
quadrantmc instance unbind MODPACK
quadrantmc instance stop ID [--force]
quadrantmc instance logs ID [--run NAME] [--errors] [--search TEXT] [-n LINES]
quadrantmc instance logs ID --list
quadrantmc instance logs ID --folder
quadrantmc instance crash ID [--run NAME]
quadrantmc instance find-broken-mod ID [status]
quadrantmc instance find-broken-mod ID start [--world WORLD]
quadrantmc instance find-broken-mod ID play [--account ACCOUNT] [--offline | --password-stdin | --demo] [--any-java] [--detach]
quadrantmc instance find-broken-mod ID answer yes|no|unsure
quadrantmc instance find-broken-mod ID undo
quadrantmc instance find-broken-mod ID turn-off|other-version [MOD]
quadrantmc instance find-broken-mod ID stop
quadrantmc instance share-log ID [--run NAME] [--no-report] [--preview | --yes]
quadrantmc instance shared-logs
quadrantmc instance unshare-log LINK
quadrantmc instance recordings ID
quadrantmc instance profile ID visualvm|jprofiler
quadrantmc instance shortcut ID [--menu]
quadrantmc instance folder [PATH | --reset] [--yes]
```

The options of `create` and `set` say how the game starts: `--java auto|VENDOR-auto|MAJOR|VENDOR-MAJOR|PATH`, `--min-memory MB`, `--max-memory MB`, `--jvm-args ARGS`, `--game-args ARGS`, `--env NAME=VALUE`, `--wrapper COMMAND`, `--pre-launch COMMAND`, `--post-exit COMMAND`, `--window default|fullscreen|WIDTHxHEIGHT`, `--world FOLDER`, `--server ADDRESS`, `--graphics default|zink`, `--graphics-card default|fast` and `--back-up-worlds on|off`. A vendor is `temurin`, `zulu`, `semeru` or `mojang`, as in `zulu-21`; without one it is `temurin`. `zulu-auto` takes the version that Minecraft asks for, from that vendor where it has one. What an instance doesn't say comes from the settings, and `--unset` goes back to that. The first `--env` of an instance starts from the variables in the settings, since the game gets those of one place only. `--world` and `--server` are unset with `quick-play`.

`show` also says when the instance's modpack is made for another Minecraft version or loader (`modpackMadeFor` in JSON), and when its mods come from a folder that isn't its modpack's or no longer exists (`strayMods`). `--no-modpack` gives it its own mods back. `play` refuses to start an instance with a loader whose modpack was deleted, because worlds lose the blocks of mods that are missing.

`export` writes `./NAME.zip` unless `-o` names another file or a folder, for Prism Launcher's "Add Instance", and asks before overwriting a file. A PART is `settings`, `modpack-server` (the address of [the modpack's server](#modpacks-and-servers), which only `--with` adds), `commands` (the path of Java, the variables and the commands), `worlds` or one as `saves/FOLDER`, `mods`, `config`, `resourcepacks`, `shaderpacks`, `screenshots`, `backups` (those of its worlds), `options`, or the name of something else in the game's folder. All are in it except `commands`, `screenshots`, `backups`, the history of commands, hidden folders and mods that were set aside, which `--with` adds. `--without` takes the names above for an instance that has nothing of the kind too.

`import` makes an instance of an archive that Prism Launcher or `export` wrote, or of the folder of one of Prism Launcher's instances. It takes over the memory and the window's size, and no arguments, variables or commands, since somebody else may have written them.

`play --modpack` gives the instance the modpack first, which takes the place of the one it had. Without an instance it plays with the one the modpack is bound to, else with the last one that had it, else with a new one; `--new` always makes a new one. `bind` has a modpack always played with one instance, and several modpacks can share it. The instance gets the modpack when that is played.

`play` downloads what is missing, starts the game and prints its log on stderr until it ends. It fails when the game crashed. Ctrl+C asks the game to save and end, and a second one ends it at once. With `--detach` the command returns once the game runs, and the game goes on without it. What the game prints from then on, its exit code and the post-exit command are lost. The game's own files in `logs` stay. `stop` ends a game that the app or another command started too.

The arguments and commands can have `$NAME` or `${NAME}` in them for `INST_NAME`, `INST_ID`, `INST_DIR`, `INST_MC_DIR`, `INST_JAVA`, `INST_JAVA_ARGS` and the instance's own variables. The value stays one argument, whatever is in it. The game and the commands also have them as environment variables, and the command after the game has `INST_EXIT_CODE` and, in seconds, `INST_PLAYED`.

`play` refuses, before it downloads anything, a Java that was chosen and can't run the Minecraft version. `--any-java` starts it all the same. `--record` has Java's Flight Recorder write down what the game does with its time and memory; `recordings` lists the files, which JDK Mission Control opens. `profile` opens VisualVM or JProfiler on the game that runs, once `launcherVisualvm` or `launcherJprofiler` in the settings says where it is.

`play` backs up a world first if Minecraft's version, the loader or the mods are others than when it was last played. What can't be backed up is told and doesn't keep the game from starting. `--no-backup` leaves it out once, `set --back-up-worlds off` for the instance, and `settings set launcherBackUpWorlds false` for all.

With `settings set discord true`, Discord shows the modpack or the instance, Minecraft's version, the loader and since when, as long as `play` or the app waits for the game. With `--detach`, only the app does.

`shortcut` puts a shortcut on the desktop, or with `--menu` among the system's programs, which has the app play the instance. `folder` says where the instances are and moves all of them. On another drive it copies and compares them first and keeps the old ones in `instances-old-1`; Ctrl+C before that is done leaves everything as it was. While one of them runs it refuses.

`logs` prints what the last game that Quadrant started printed. `--list` names everything else there is to read, the newest first: the game's own logs, packed ones too, its crash reports and Java's. A game that crashed says so and, in JSON, has the name of its crash report in `report`. `--run` takes one of those names, here and in the commands below. `--errors` leaves only errors and their stack traces, `--search` only lines with a text, and `-n` only the end of what is left. Of a log over 25 MB, the middle is left out.

`crash` says what it finds in the log and the crash report: the reasons that the game or Java names itself, such as too little memory, another Java, a mod that is missing or is there twice, or the graphics driver, each with what to do about it (`causes` in JSON, with a `nextStep`, with `names` and `files`, the jars, for the ids of mods), and the mods that are named in the crash (`suspects`). A suspect often is the cause but not always.

`find-broken-mod` finds the mod that causes a problem which `crash` can't explain. `start` makes a temporary copy of the instance with its mods, configuration and packs, and without its worlds. `--world` puts a copy of one in, which each round gets as it was at first. `--dry-run` only says how much space that takes, with twice the world; without enough of it `start` fails before it copies anything. Mods in subfolders of `mods` are in no round, and `leftOut` in JSON names them. The instance and its modpack don't change until the end. `play` starts the game with some of the mods, always with those that they need: in the first round with all, then with none, then with about half of those that are left. When it has ended, `answer yes` says that the problem is still there, `no` that it is gone, and `unsure` that you can't tell. A crash that says why answers the first round by itself, and the same crash the later ones, so `play` can follow `play` then. `undo` takes back the last answer, one that a crash gave too. A search stays until `stop`, or until `turn-off` or `other-version` did something about the mod that was found, also over a restart of the computer. After `oneOf` only `stop` ends it, so that you can try one mod after the other.

Each step prints what comes next, and in JSON the `state`: `play` (play the round), `playing`, `answer` (`crash` is there if the game crashed), `over` (see `verdict`), or `none` without a search. `round` has its `number`, its `kind` (`withAll`, `withNone`, `withSome` or `alone`) and its `mods`, and `roundsLeft` says about how many there are, with this one. The `kind` of the `verdict` is `found`, with the mods that cause the problem together in `mods` and what they need in `needs`; `oneOf`, when nobody could tell which of `mods` it is, each with what it is `now`: `on`, `off` or `changed`; `notTheMods`, when the problem is there without any; or `notHere`, when it wasn't there with all. `turn-off` turns the mod off where you play with it, with those that need it, and `other-version` installs another version if it is one of a modpack.

`share-log` puts a log and the crash report that belongs to it on [mclo.gs](https://mclo.gs), where anyone with the link can read it, and prints the link. It asks first, unless `--yes` is given. Before anything is sent, your sign-in, the names and IDs of your Minecraft accounts, the user name in paths, IP addresses, the addresses of servers and e-mail addresses are taken out on this computer. Chat messages and the names of other players stay. `--preview` prints exactly what would be sent and sends nothing. The site takes 25,000 lines and 10 MB, so a longer log loses its middle, and it deletes a log 90 days after somebody last read it. `shared-logs` lists what was shared from this computer, and `unshare-log` deletes one from the site, which only works from here.

Playing needs a Minecraft account that is connected in the app. The default one plays, unless the instance has one of its own (`set --account`) or `play --account` names another for this start. An account goes by its Minecraft name or `uuid`. When the one that was chosen is no longer connected, `play` fails instead of taking another. If the sign-in has a password that this computer doesn't know yet, unlock it in the app or pass it on stdin with `--password-stdin`.

When Mojang's or Quadrant's servers can't be reached, whoever has played on this computer before plays offline. `--offline` plays that way on purpose, with your own name, and servers that check accounts don't let you in then. It takes one online start with the account on this computer first. After 30 days it checks the account again, if there is a connection. If that takes a Minecraft password this computer doesn't have, play once without `--offline` and with `--password-stdin`. `--demo` needs no account. Minecraft has it since 1.6.

To play offline under another name, add it with `minecraft offline-name add NAME` and give it to `--account`. That takes a connected account that owns the game. The names stay on this computer until you sign out.

With `--world` or `--server`, `play` goes straight there this one time, whatever the instance's own options say. Joining a server works since Minecraft 1.6 and opening a world since 1.20; an older one starts at its title screen.

```sh
quadrantmc world list ID
quadrantmc world seed ID WORLD
quadrantmc world rename ID WORLD NAME
quadrantmc world copy ID WORLD [--to ID] [--name NAME] [--yes]
quadrantmc world backup ID WORLD
quadrantmc world backups ID [WORLD]
quadrantmc world restore ID BACKUP [--name NAME | --in-place [--yes]]
quadrantmc world import ID ZIP|FOLDER
quadrantmc world delete ID WORLD [--yes]

quadrantmc server list ID [--ping]
quadrantmc server add ID ADDRESS [--name NAME]
quadrantmc server edit ID NUMBER [--name NAME] [--address ADDRESS]
quadrantmc server move ID NUMBER TO
quadrantmc server remove ID NUMBER
quadrantmc server ping ADDRESS

quadrantmc screenshot list ID
quadrantmc screenshot delete ID FILE... [--yes]

quadrantmc datapack list ID WORLD
quadrantmc datapack on | off ID WORLD FILE...
quadrantmc datapack add ID WORLD ZIP
quadrantmc datapack install ID WORLD PROJECT --source curseforge|modrinth [--file FILE_ID]
quadrantmc datapack updates ID WORLD
quadrantmc datapack update ID WORLD [FILE...]
quadrantmc datapack rules ID WORLD FILE [--lock | --unlock] [--prereleases default|always|never]
quadrantmc datapack delete ID WORLD FILE... [--yes]
```

`WORLD` is a world's folder or its name. `rename` changes only the name, since the game's settings and mods find a world by its folder. `copy` asks before a world goes to an instance with an older or newer Minecraft, or without mods that the world's own has. `backup` writes a zip into the instance's `backups` folder, as Minecraft does. `backups` lists those and the automatic ones, of which a world has the last three; the rest stay until you delete them. `restore` makes a new world of one, or with `--in-place` puts it back where it was, and the world that is there now moves to `deleted list`. `import` takes one world or a folder of them, such as another launcher's `saves`, and leaves the original alone. A server's number is its place in `server list`; `server ping` and `--ping` ask the server itself, and only then is it contacted. Worlds, servers and data packs don't change while the game runs, and a world that another program has open doesn't either.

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
quadrantmc minecraft offline-name list
quadrantmc minecraft offline-name add NAME
quadrantmc minecraft offline-name remove NAME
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

# Only for who has friends.
quadrantmc friends list
quadrantmc friends add USERNAME
quadrantmc friends accept USERNAME
quadrantmc friends remove USERNAME
quadrantmc friends block USERNAME
quadrantmc friends unblock USERNAME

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
quadrantmc sync library [--delete [--yes]]
```

`account login` signs in the way the app does. It opens the browser and prints the link, then waits up to five minutes for the redirect on the first free port of `127.0.0.1:4000` to `4005`. The login lands in the OS keyring, so the desktop app is signed in too, and `account logout` signs both out.

`minecraft status` shows the Minecraft accounts connected to your Quadrant ID, the default one first, whether their saved sign-ins have a password and whether this computer still needs it. `minecraft default` has another one play wherever none is chosen, on every computer. `minecraft disconnect` deletes the saved sign-in of an account for every computer. With several accounts it has to be named. It asks first, and without a terminal to ask on it needs `--yes`. All of them need a sign-in made since your Quadrant ID has the launcher; an older one gets "sign in to Quadrant ID again", which `account login` does. Connecting an account and its password are in the app only.

`minecraft skin` keeps PNG skins in the folder `skins` of the data folder. A picture you put there yourself is in the list too. `wear` puts one on, a cape or both, and `reset` goes back to the skin the game gives you. Everybody who sees you play sees the change. The skin you wore before is added to the skins first. Nothing is sent when you wear it already, and a change that Minecraft refuses isn't tried again. After it says that there were too many, `quadrantmc` and the app send none for five minutes. `worn` shows the skin and the capes. Without `--account` they are about the default account.

`skin sync SKIN` keeps a skin with your Quadrant ID, so that it is on all your computers and on the website. That takes a sign-in, but no Minecraft account. Nothing is sent before you ask for it, and how many skins you can sync depends on your Quadrant ID. `skin sync` alone gets the skins that were synced elsewhere, and takes over and sends changed names and models. When a skin was changed in both places, the account's change counts. The app does the same when it shows the skins. `unsync` takes a skin from your Quadrant ID, and every computer keeps it. `delete` takes a synced one from your Quadrant ID too, and your other computers keep it as an ordinary skin. A skin that was only taken out of the folder comes back. `edit` and `delete` sync a synced skin by themselves. If that fails, the change stands, the reason is printed on stderr, and the next sync makes up for it. `skin list` marks the synced ones (`synced` in JSON). `sync` and `unsync` print how many skins your Quadrant ID has and may have (`files`, `count` and `limit` in JSON).

`friends` is for the Quadrant IDs that friends were turned on for, and hidden from the others as the [launcher's commands](#instances) are. It works in every build, also without the feature `launcher`. `list` shows friends, requests in both directions and who is blocked. `add` asks somebody, and makes you friends at once when they had asked you. `remove` ends a friendship, declines a request or takes yours back. `block` ends either too, and the other person isn't told. Playing together in one world stays in the app for now: `list` says which world a friend has open, but only the app can host or join one, and `open` says so for such a link.

`notifications accept` and `decline` answer invitations to a synced modpack and friend requests.

`notifications list` hides what the app hides: modpack update notices when they are turned off, and ones for updates you made yourself. `--all` shows them. `notifications watch` prints new notifications until Ctrl+C or until the sign-in ends, one JSON object per line under `--json`. It does so by running the desktop app's background workers, which change state, not only read it. Settings sync may pull the cloud settings over the local ones or push the local ones. When `autoQuadrantSync` is on, modpacks with a remote update get it applied. The notification cursor, which the desktop app shares, moves forward: an app that is already running and signed in still shows every notification, but one started later may not show those printed before.

`sync list` shows the modpacks you have here first, in the order of `modpack list`, then the ones that are only in the cloud. `sync push` refuses to overwrite a newer cloud copy unless `--force` is passed. `sync pull` installs the cloud copy under the name of the local modpack it is linked to, and like `modpack import` it asks before replacing a local modpack.

`sync library` syncs your favorites, notes and tags with your Quadrant ID now. While `syncLibrary` is on, which is the default, the app does it by itself, and so does any command that changes one of them: it waits up to five seconds for that at its end, and what doesn't get through goes with the next sync. Notes follow a modpack once it is in Quadrant Sync. A note about a mod from a plain link stays on this computer. Only you see all of this, also in a modpack with other members. Nothing is lost by syncing: when a note was changed on two computers, both texts stay, one below the other, and an edit wins over a deletion. Once another Quadrant ID is signed in than the one that was synced last on this computer, `syncLibrary` turns off and nothing is sent. `settings set syncLibrary true` while you are signed in gives what is here to that one too, and also turns it on again after a deletion. What your Quadrant ID has no room for stays on this computer, which is said on stderr.

`sync library --delete` deletes all of them from your Quadrant ID and turns `syncLibrary` off, here and on your other computers once they sync. One that is signed out now does the same after its next sign-in, unless you turned syncing on again somewhere by then. Every computer keeps what it has. It asks first. `settings set syncLibrary false` only stops syncing on this computer and deletes nothing.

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

### Proxy

```sh
quadrantmc proxy show
quadrantmc proxy system
quadrantmc proxy none
quadrantmc proxy set ADDRESS [--user NAME [--password-stdin]]
```

Everything Quadrant downloads or asks for goes through the proxy: `system`, which is the default, uses the one of the system's settings on Windows and macOS and the variables `HTTPS_PROXY`, `HTTP_PROXY`, `ALL_PROXY` and `NO_PROXY` everywhere. `set` takes an address such as `socks5://proxy.example:1080`, with `http`, `https` or `socks5` as the protocol. The password goes into the system's keyring and is only ever used for the proxy and the name it was given with; setting the same ones again without `--password-stdin` keeps it. If the proxy can't be reached, nothing goes past it. What is on this computer is always reached directly. A Quadrant that already runs takes the change up when it starts again. Minecraft itself doesn't use this proxy.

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

### AI assistants

```sh
quadrantmc mcp status
quadrantmc mcp enable claude|codex|opencode... | --all
quadrantmc mcp disable claude|codex|opencode... | --all
quadrantmc mcp serve
```

Claude Code, Codex and opencode can use Quadrant through its MCP server. `enable` adds an entry called `quadrant` to the assistant's own file, as its switch in the app under Settings > AI assistants does, and `disable` removes it. The rest of the file stays as it is. Restart the assistant afterwards. `--data-dir`, `--api-url` and `--keyring-service` go into the entry, so `quadrantmc --data-dir DIR mcp enable claude` gives it a sandbox.

| Assistant | File |
|---|---|
| Claude Code | `~/.claude.json`, or `.claude.json` in `CLAUDE_CONFIG_DIR` |
| Codex | `~/.codex/config.toml`, or `config.toml` in `CODEX_HOME` |
| opencode | `~/.config/opencode/opencode.jsonc` or `opencode.json`, or in `XDG_CONFIG_HOME` |

Another assistant that starts MCP servers over stdio can be told to run `quadrantmc mcp serve` by hand.

An assistant can search mods, read and change modpacks, and with the launcher look into instances, their logs and crashes, and play them. Each tool is one of the commands here and answers with its JSON. Tools that change something say so, and the assistant decides by its own settings whether it asks you first. Deleted modpacks go where `deleted` lists them, and mods come back with `modpack go-back`. What a command asks a person about, such as a file nobody can verify or an import over an existing modpack, the server refuses: do that yourself. It has no tools for sharing, Sync, uploads, friends, accounts and settings. A modpack that is in Quadrant Sync already is pushed after a change, as after any other, while `autoQuadrantSync` is on. The server tells the assistant to ask you first. Passwords in an instance's variables and commands aren't shown to it.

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

These belong to the desktop shell and have no CLI command: the app updater, windows, the tray, zoom, the UI language and decorations, file watching, and the last opened page. Connecting a Minecraft account, setting its password and playing together are in the app only too, in builds with the feature `launcher`.
