# Quadrant Core API Reference

This is a practical reference for the main public modules and the entrypoints a host or frontend-facing adapter will normally use.

Use this together with:

- [quadrant-core.md](./quadrant-core.md)
- [quadrant-core-architecture.md](./quadrant-core-architecture.md)
- [creating-a-quadrant-frontend.md](./creating-a-quadrant-frontend.md)

## Crate Root

Public modules:

- `account`
- `config`
- `content`
- `events`
- `install_defaults`
- `links`
- `mc_mod`
- `models`
- `modpacks`
- `ports`
- `prism`
- `rss`
- `search`
- `settings`
- `telemetry`

Shared result alias:

- `quadrant_core::Result`

## `ports`

### `SettingsStore`

Required:

- `get_value(&self, key: &str) -> Result<Option<Value>>`
- `entries(&self) -> Result<Values>`
- `edit(&self, change: impl FnOnce(&mut Values)) -> Result<()>`, which makes every change in one write

Helpers, for a declared setting:

- `get(&self, setting: &Setting<T>) -> Result<T>`
- `set(&self, setting: &Setting<T>, value: T) -> Result<()>`

Expected usage:

- `settings`
- `mc_mod`
- `account`
- `telemetry`

### `SecretStore`

Required:

- `get_secret`
- `set_secret`
- `delete_secret`

Expected usage:

- account token and refresh token management

### `EventSink`

Required:

- `publish(&self, event: HostEvent)`. It returns nothing, so no install fails over a progress report that didn't arrive

Expected usage:

- progress events during downloads and exports
- settings changed by a pulled cloud copy

### `Shell`

Current purpose:

- open URLs
- open filesystem paths
- choose export paths

Nothing in the crate uses this trait. Only the Tauri app implements it, and it goes with that app.

## `events`

### `HostEvent`

- `ModProgress(ModProgress)`
- `ModpackDownloadProgress { modpack, progress }`, with the modpack's name
- `ExportProgress(Progress)`
- `SettingChanged(String)`, with the key
- `ModpackSyncWarning(ModpackSyncWarning)`

`quadrant-host` publishes the rest on its own: `ModpackPushFailed { modpack }`, `ModpackShared`, `NotificationsChanged`, `AccountChanged` and `SyncedModpacksChanged { modpack_id }`, which has no id when any modpack may have changed.

### `ModProgress`

- `mod_id: String`
- `modpack: Option<String>`, the modpack a mod goes into. A resource or shader pack goes into none
- `stage: ModStage`, which is `Download` or `Install`
- `progress: Progress`

### `ModpackSyncWarning`

- `modpack_id: String`
- `name: String`
- `applied: bool`
- `online_mods: Vec<String>`
- `unverified_mods: Vec<String>`
- `uploaded_mods: Vec<String>`

### `Progress`

How much of some work is done. `fraction()` runs from 0 to 1, `percent()` from 0 to 100.

## `config`

### Directory helpers

- `get_config_dir()`
- `get_mc_folder()`

## `settings`

Every setting is one `Setting<T>` constant, such as `settings::CURSEFORGE` for `curseforge`. It reads as its type. While the config has nothing of that type for it, it reads as its default, whoever asks.

- `initialize(store: &impl SettingsStore)` stores a first value for each setting that has none, in one write
- `Setting::read(&Values)` and `Setting::write(&mut Values, value)` work on the stored values, for several settings at once
- `find(key)` gives the declaration for a key
- `is_edit(before, after)` says whether a change makes this computer's settings the newest

These are declared but not stored by `initialize`, because being unset means something: `locale`, `lastPageName`, `colorTheme`, `nativeDecorations`, `prismLauncherFolder`, `lastUsedVersion`, `lastUsedAPI` and `lastUsedModpack`. Of those, `lastPageName` and `colorTheme` are synced.

Host note:

- if you want to stay compatible with existing Quadrant data, keep these keys unchanged
- `settings::initialize` is the expected bootstrap step before calling other services
- `quadrant-host` reads a declared setting with `setting`, all values with `config_values`, and changes several in one write with `change_settings`. `get_config_value`, `set_config_value` and `remove_config_value` take a key. Clearing a key goes through `remove_config_value`, which drops it from the store so a later read falls back to the default; storing a JSON `null` instead leaves a value behind, and readers such as `prismLauncherFolder` only tolerate that for configs older versions wrote
- All three ways to change a value move `lastSettingsUpdated` in the same write when a synced setting other than `lastPage` and `lastPageName` changed. A frontend doesn't have to do it, and what core stores itself (defaults, a pulled cloud copy) leaves it alone

## `models`

Core shared types:

- `ModSource`
- `InstalledMod`
- `ModLoader`
- `InstalledModpack`
- `LocalModpack`
- `SyncInfo`
- `Article`

Utility:

- `modpack_path(mc_folder, modpack_name)`

## `pack_dir`

### Shared types

- `PackDir`

### Operations

- `PackDir::open(mc_folder, name)`
- `PackDir::name()`
- `PackDir::path()`
- `PackDir::manifest()`
- `PackDir::sync_info()`

Operational notes:

- a `PackDir` names a pack's folder and holds nothing of what is in it, so every call reads the disk
- `PackDir` is the only code that reads or writes a manifest or `quadrantSync.json`, and every change to a pack reads the manifest again under the packs lock before it writes
- `manifest()` is `None` for a folder without one, and an `UnreadableManifest` error for one that does not parse

## `game_dir`

### Shared types

- `GameDir`

### Operations

- `GameDir::minecraft(mc_folder)`
- `GameDir::prism(instance_dir)`
- `GameDir::root()`
- `GameDir::applied_pack(mc_folder)`
- `GameDir::content_folder(kind)`
- `ContentKind`, with `ContentKind::ALL` and `ContentKind::of(mod_type)`

Operational notes:

- a `GameDir` is a folder Minecraft runs from, the Minecraft folder or a Prism instance's, and applying a modpack to either makes its `mods` a link to the pack's folder
- `applied_pack` reads that link and is the only test for what is applied: `is_applied`, `PrismInstance::applied_modpack` and every change to a link ask it, and no binding is persisted
- the link is only made and removed here. A real `mods` directory is set aside as `mods-backup-<timestamp>` before linking and put back if creating the link fails, which is what Windows does without the symlink privilege, so a failed apply never leaves a game directory with no `mods` folder at all. The backup goes into `<mcFolder>/modpacks`, and for an instance beside its `mods`
- `ContentKind` is a resource pack or a shader pack, and the single source of the `resourcepacks`/`shaderpacks` folder names and of what counts as a pack. `of` is `None` for every other `ModType`

## `modpacks`

### Discovery and selection

- `get_modpacks(mc_folder, hide_free)`
- `get_modpack(mc_folder, name)`
- `apply_modpack(mc_folder, name)`
- `listing_order(a, b)`
- `FREE_MODPACK`

`FREE_MODPACK` is the empty pack that is applied so that no mods are. `QuadrantHost::clear_applied_modpack(version)` makes it anew and applies it.

### Names

- `clean_name(typed)`
- `strip_refused_characters(typed)`

`clean_name` is what a typed name becomes, `strip_refused_characters` the same while someone is still typing.

### CRUD

- `create_modpack(mc_folder, name, version, mod_loader)`
- `update_modpack(mc_folder, prism_instances, modpack, change)`
- `delete_modpack(mc_folder, prism_instances, name)`

### Mod membership

- `register_mod(mc_folder, modpack, mod_)`
- `delete_mod(mc_folder, modpack, mod_id)`

### Sync metadata

- `set_modpack_sync_date(mc_folder, time, modpack, modpack_id)`

A pack renamed while it synced is found by the cloud modpack it is linked to.

### Download and export

- `install_modpack(mc_folder, mod_config, settings, event_sink)`
- `install_synced_modpack(mc_folder, mod_config, link, settings, event_sink)`
- `replaced_by_install(mc_folder, name, cloud_id)`
- `export_modpack_to(mc_folder, modpack, destination, event_sink)`

Operational notes:

- `install_synced_modpack` writes the link to the cloud copy in the same change. `CloudLinkNotSaved` means the pack is installed, but as one that never synced
- ask `replaced_by_install` before an install, so that nobody loses a pack that has nothing to do with the new one
- a listing fetches the names a manifest lacks, so it can wait for the network; nothing that changes a pack takes one or returns one, and a caller that shows the result reads it afterwards
- `apply_modpack` and the export/install flows operate on the existing Quadrant on-disk layout, so hosts should treat that layout as part of the compatibility contract
- renaming a modpack points every link to it at the new folder, and deleting one removes them, in the Minecraft folder and in the instances under `prism_instances`; an instance whose link can't be changed is logged and fails neither

## `prism`

Gated by the `prismLauncher` config key, which is on by default. Applies a Quadrant modpack to a Prism Launcher instance and keeps that instance's Minecraft version and mod loader in sync with it.

### Shared types

- `PrismInstance`
- `PrismSyncPlan`
- `SyncPlan`
- `PACK_MANIFEST_BACKUP`

### Discovery

- `default_data_dirs()`
- `find_data_dir(override_dir)`
- `instances_dir(data_dir)`
- `list_instances(instances_dir, mc_folder)`
- `resolve_instance_dir(instances_dir, instance_id)`
- `read_pack_manifest(instance_dir)`
- `game_dirs_of(mc_folder, instances_dir, modpack)`, every game folder a modpack is applied to, or the Minecraft folder for one applied nowhere

### Selection

- `apply_modpack_to_instance(pack, instance_dir)`
- `detach_instance(mc_folder, instance_dir)`

### Component sync

- `plan_sync(pack, minecraft_version, loader)`
- `sync_components(pack, minecraft_version, loader, loader_version)`
- `loader_component_uid(loader)`
- `resolve_loader_version(loader, minecraft_version)`

Operational notes:

- `resolve_instance_dir` is the one validating entry: every other function takes the resolved `instance_dir`, so an id is checked once per operation
- `plan_sync` is the single reading of the sync rules and `sync_components` applies its plan; an unsyncable modpack version (`""` or `-`) plans nothing
- `sync_components` edits `mmc-pack.json` as raw JSON so fields Quadrant does not model survive, and returns `false` when nothing changed so the file is not rewritten
- a manifest that does not declare `formatVersion: 1` is refused rather than rewritten
- a new Minecraft version drops the `dependencyOnly` components and every `cached*` field, so Prism re-resolves them; a loader-only change keeps LWJGL so an already downloaded instance still launches offline, but drops the mappings of a loader family the instance no longer has (`net.fabricmc.intermediary`, `org.quiltmc.hashed`, kept when swapping Fabric for Quilt)
- the first apply that rewrites a manifest saves the original as `PACK_MANIFEST_BACKUP` beside it, and `detach_instance` restores it, so unlinking gives back the components the instance came with rather than leaving it on the modpack's; a later apply does not overwrite that backup
- `detach_instance` also restores the newest `mods` backup when `mods` is missing, which is where a failed link creation leaves an instance; a real `mods` directory is left alone
- `resolve_loader_version` reads the Prism meta server at `https://meta.prismlauncher.org`, which `apply_modpack_to_instance` only does when `SyncPlan::needs_loader_version` is true

## `links`

What the links Quadrant answers ask for. Parsing only: a program follows them.

- `Link::parse(raw)` reads a `curseforge:`, `modrinth:` or `quadrantnext:` link or a Quadrant Share address
- `parse_share_code(input)` reads a bare code or a share link, `share_link(code)` writes one
- whoever follows a `Link::SignIn` still checks its `state` against the sign-in it started

## `search`

What a search asks of each provider and how their answers become one list. Pure functions; the caller sends the requests.

- `merge_categories(curseforge, modrinth)` pairs the providers' categories into `MergedCategory` rows, `find_category(merged, wanted)` finds one by name, key or id
- `plan_providers(enabled, selected, open_source, loader)` gives a `ProviderQuery` per provider to ask; `locked_to` and `rules_out` say why one is left out
- `fits(target, mod_type, version, loader)` says whether what is found installs into a modpack as it is
- `order_results(lists, sort)` merges one list per provider by `SortBy`

## `install_defaults`

- `install_defaults(mod_type, modpacks, versions, asked, last_used)` fills in the modpack, the version and the loader that `asked` leaves open. The modpack decides the other two before the last used ones do, so a file never lands in a modpack it can't run in

## `content`

Read-only listing of the resource packs and shader packs installed in a game directory, which is either the Minecraft folder or a Prism Launcher instance's.

### Shared types

- `ContentFile`
- `ContentSection`
- `ContentLocation`
- `ContentLocationKind`
- `LocationRef`

### Listing

- `list_content_files(dir)`
- `content_location(id, kind, name, game_dir)`
- `content_location_header(id, kind, name, game_dir)`

### Location ids

- `MINECRAFT_LOCATION_ID`
- `prism_location_id(instance_id)`
- `parse_location_id(id)`

### Copying and deleting

- `copy_content_files(from_dir, to_dir, file_names)`
- `delete_content_files(dir, file_names)`

Operational notes:

- a location is addressed by its id, so a frontend never hands the backend a filesystem path to read or open
- a missing or unreadable folder lists as empty rather than failing, because a game directory only grows these folders once something is installed into it
- only directories and `.zip` files are listed, which drops the sidecar option files a shader loader writes next to a pack
- a `ContentLocation` carries one `ContentSection` per `ContentKind`, always in the order of `ContentKind::ALL`, each naming its `modType` (`ResourcePack`, `ShaderPack`) and its files, so a caller loops over the sections instead of branching per pack type
- `content_location_header` does not read the pack folders at all and returns every section with an empty file list, for a caller that only needs each location's id, name and path
- both `copy_content_files` and `delete_content_files` take bare file names from a listing: each must be a single path component (`InvalidRequest` otherwise) and must name a pack the listing would show (`ContentMissing` otherwise), and every name is checked before anything is written or removed
- copying into the source folder is `InvalidRequest`, and a destination entry that already exists is overwritten, so a repeated copy converges instead of failing
- a `.zip` is streamed through a sibling temp file and renamed into place, and a symlink inside a pack folder is skipped rather than followed out of the pack
- the two differ on a name that is not there: copying it is `ContentMissing`, while deleting it is skipped and left out of the count, so a retry after a partial failure converges
- deletion is permanent, matching `modpacks::delete_modpack`, and a linked pack is unlinked rather than followed, so what it points at survives

## `mc_mod`

### Shared types

- `ModType`
- `Project`
- `MinecraftVersion`
- `UniversalModFile`
- `SearchQuery`, `SortBy`
- `UpdateCheck`
- `IdentifiedMod`

Type note:

- `ModType` serializes as its variant name and also accepts `Shader` for `ShaderPack`, the label older frontends send
- `InstalledMod::mod_type` also loads an empty or unknown word, as `Unknown`, because old manifests have them
- `Project` is what a provider knows of a mod or pack, or what a manifest records of an installed one (`Project::from(&InstalledMod)`). What a page offers to do with it is the frontend's own state
- `ModType::modrinth_name()` is the word Modrinth uses in its searches and links

### General operations

- `get_versions()`
- `check_update(installed, minecraft_version, mod_loader)` says whether the entry is up to date, has another file to install, or has one its author bars other apps from downloading
- `install(project, file, target, settings, events)`
- `identify_modpack(mc_folder, modpack, curseforge_enabled, modrinth_enabled)`
- `get_user_agent()`

Install note:

- `project` is a `ProjectRef`, a provider and an id or slug. `file` is a `FileChoice`: the `Newest` for a version and loader, the `Exact` one with an id (on Modrinth a version's, which must be the project's), or the one an update check `Resolved`.
- `target` is an `InstallTarget`: the `Pack` a mod goes into, or the `GameDirs` a resource or shader pack is copied to. A target nothing can go to is refused before the download, and the file is downloaded once, however many folders it goes to.
- An install counts as usage once it has finished, and an update never does.
- A single install and a pack install download the same way. A lost connection, a timeout, a 429 and a 5xx are tried twice more; a 401 or 403 is `DownloadRefused`.

### `Provider`

Modrinth or CurseForge. `ModSource::provider()` gives the one to ask about an entry, or the `ErrorCode` that says why there is none: `UnsupportedDownload` for a link or an upload, `CurseforgeDisabled` in a build without the `curseforge` feature. `ModSource::site()` names the provider whose page the entry is on even when this build can't ask it.

- `available()`, `is_available()`, `label()`, `supports(loader)`
- `search(query)`
- `categories(mod_type)`
- `project(id)`
- `owners(id)`
- `dependencies(id)`
- `latest_file(id, minecraft_version, mod_loader, mod_type)`
- `mod_url(slug, mod_type)`
- `user_url(username)`

An error status is an error whatever its body says: a project the provider no longer has is `NotFound`, and a request it refuses is never an empty list.

### Submodules

#### `mc_mod::cache`

- `init_cache`
- `get_cache_index`

## `account`

Every request is a method of `account::client::AccountClient<S>`, where `S` is the host's `SecretStore`. A host makes one with `AccountClient::new(secrets, AppCredentials { .. })`; `quadrant-host` hands out its own as `host.account()`. Where the host has a method of the same name, call that one: it also keeps the local modpacks, settings and notifications in step.

What a refused request is shown as:

- 429 and 5xx always become their `ErrorCode`, whoever wrote the body
- any other status shows the server's plain text if it sent any, else its `ErrorCode` if it has one
- the uploads routes give some statuses their own `ErrorCode`

### `account::client`

- `is_signed_in`
- `access_token`, only for the notification socket, which the client doesn't open
- `needs_refresh`, `refresh`. A request answered with 401 already refreshes and tries again
- `log_in`
- `sign_out`

### `account::id`

- `get_account_info`
- `get_notifications_since`
- `read_notification`

Important types:

- `AccountInfo`
- `Notification`

### `account::notice`

- `Notice::from(&notification)` reads what a `Notification` says: `Body::Text`, `Body::Invite` or `Body::ModpackUpdate`. A kind it doesn't know is text
- `Notice::is_for(reader, updates)` says whether to show it; `Reader::from(&account_info)` is the signed-in account

Never parse `Notification::message` by hand.

### `account::quadrant_sync`

- `get_synced_modpacks`
- `kick_member`
- `invite_member`
- `delete_synced_modpack`
- `sync_modpack`
- `answer_invite`

Important types:

- `ModpackOwner`
- `SyncedModpack`
- `CloudLink`
- `ModpackRow`

`SyncedModpack::to_installed(name)` gives the manifest to install or share. Never parse `mods` by hand: a list that can't be read is an error (`UnreadableCloudModpack`), not a modpack without mods. Read the time with `synced_at()`: old records have it in another unit.

`pair_modpacks(locals, synced)` gives the rows of a list that shows local and cloud modpacks together. Automatic updates don't use it. They reach only a pack that records the cloud modpack's id, never one that shares its name.

### `account::quadrant_share`

- `share_modpack_raw`
- `get_quadrant_share_modpack`

Important types:

- `QuadrantShareSubmissionResponse`
- `QuadrantShareSubmission`
- `QuadrantShareResponse`

### `account::mod_uploads`

- `list_unknown_mods`, a plain function, since it needs no account
- `get_mod_uploads`
- `delete_mod_upload`
- `upload_unknown_mod`
- `own_upload_hashes`

Important types:

- `ModUploads`
- `UnknownModFiles`
- `UploadOutcome`

### `account::quadrant_settings_sync`

- `get_quadrant_settings`
- `submit_quadrant_settings`

Which settings are synced, and which cloud values are taken, is declared in `settings`. A pull is one write, announced once for each setting. It can switch `collectUserData` off but not on.

Host note:

- keep account tokens in `SecretStore`, not in `SettingsStore`
- refresh and notification scheduling remain host responsibilities even though the HTTP logic is in core

## `rss`

- `get_news() -> Result<Vec<Article>>`
- `Article::plain_summary()`, since a summary is HTML

## `telemetry`

- `get_telemetry_info(settings_store, version, os)`
- `send_telemetry(settings_store, user_agent, version, os, api_key)`
- `remove_telemetry(settings_store, user_agent, api_key)`

Important type:

- `AppInfo`

## Typical Call Graphs

### App startup

1. `settings::initialize`
2. `settings::MC_FOLDER`
3. optional account refresh using `account::client`
4. `modpacks::get_modpacks`

### Install a mod

1. `mc_mod::Provider::search`
2. `mc_mod::Provider::project`, for the details
3. `mc_mod::install`
4. forward `HostEvent::ModProgress`

### Export a modpack

1. host chooses destination path
2. `modpacks::export_modpack_to`
3. forward `HostEvent::ExportProgress`

### Sync or share

1. read account token from `SecretStore`
2. call `account::quadrant_sync` or `account::quadrant_share`
3. forward refresh-related events as needed

### Apply a modpack to a Prism Launcher instance

`QuadrantHost` has a method for each, with a Tauri command of the same name: `get_prism_instances`, `get_prism_sync_plans` (`name`), `apply_modpack_to_prism_instance` (`name`, `instanceId`) and `detach_prism_instance` (`instanceId`). All four are behind `prismLauncher`: the listings are empty while it is off and the two that act on an instance report `Forbidden`.

1. check the `prismLauncher` config key
2. `prism::find_data_dir` with the `prismLauncherFolder` override, then `prism::instances_dir`
3. `prism::list_instances`, and `prism::resolve_instance_dir` for the chosen one
4. `prism::apply_modpack_to_instance` with the modpack's `PackDir`, or `prism::detach_instance` to unlink

`get_prism_sync_plans` returns one `PrismSyncPlan` per listed instance, each naming the `minecraftVersion` and `modLoader` applying the modpack would move that instance to (`null` for a field it would leave alone), so a frontend shows the change without reimplementing the component rules. It reads no network, and skips an instance whose manifest it cannot plan.

A resource or shader pack that is installed for a modpack goes to `prism::game_dirs_of` it, so one call places the file in every game folder the modpack is applied to, unless the caller names one content location.

Renaming or deleting a modpack maintains the links Quadrant made: `modpacks::update_modpack` relinks every instance that ran the modpack after a rename, and `modpacks::delete_modpack` unlinks them before a delete so each gets its own `mods` folder and components back. This is repair rather than a feature, so `quadrant-host` hands them the instances folder with `prismLauncher` off too, and a link they cannot maintain is logged rather than failing the rename or delete.

### List, install into, copy between, and clear out content locations

`QuadrantHost` has a method for each, with a Tauri command of the same name: `get_installed_content` (`includeFiles`, default true), `copy_content` (`fromLocation`, `toLocation`, `modType`, `fileNames`) and `delete_content` (`location`, `modType`, `fileNames`). Passing `includeFiles: false` returns the locations with every section's `files` empty and reads no pack folder, which is what a caller that only needs ids and names should send. Opening a listed folder is a shell concern, so `content_folder(locationId, modType)` is host API only and the Tauri shell wraps it in `open_content_folder`.

1. `content::content_location`, or `content::content_location_header`, for the Minecraft folder
2. `prism::list_instances`, then `GameDir::prism` and `content::prism_location_id` per instance
3. `content::parse_location_id` and `GameDir::content_folder` to turn a listed id back into a folder, which for a Prism id goes through `prism::resolve_instance_dir`
4. `content::copy_content_files` between two such folders, or `content::delete_content_files` within one, which `copy_content` and `delete_content` return the number of copied or removed packs from

`QuadrantHost::install` takes an optional content location id. A `ResourcePack` or `ShaderPack` goes to that location's game folder alone, and for every other type it is ignored. Omitting it keeps the modpack-following behaviour above; an empty string is not a way to ask for that and reads as an unknown location (`InvalidRequest`). A Prism location id resolves only while `prismLauncher` is on, in both the install and the copy path (`Forbidden` otherwise).
