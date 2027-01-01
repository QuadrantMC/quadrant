//! Installed resource packs and shader packs, wherever a game directory keeps
//! them.
//!
//! Whatever changes one of Quadrant's own instances holds it meanwhile, and
//! fails while its game runs. Whether another launcher's game does can't be
//! known.

use std::path::{Path, PathBuf};

use quadrant_core::{
    Result,
    content::{
        ContentLocation, ContentLocationKind, LocationRef, MINECRAFT_LOCATION_ID,
        check_content_updates, content_location, content_location_header, copy_content_to_game,
        delete_content_files, parse_location_id, prism_location_id, set_content_rules,
        switch_content_files, update_content_file,
    },
    error::ErrorCode,
    game_dir::{AbsentContent, GameDir},
    install::InstallTarget,
    loose::{LooseFile, LooseFiles},
    models::{ContentKind, InstalledModpack, ModLoader, ModSource, ModType, stated_version},
    pack_dir::PackDir,
    prism,
    recently_deleted::{DeletedFiles, DeletedFrom},
    rules::Rules,
};

#[cfg(feature = "launcher")]
use {
    crate::launcher::{Launcher, Slot},
    quadrant_core::content::instance_location_id,
};

use crate::{
    QuadrantHost,
    config_store::ConfigStore,
    places::Places,
    prism::{PrismLauncher, instances_dir_for_maintenance},
};

/// A game that doesn't have all of the modpack that is applied to it.
#[derive(Debug, Clone, PartialEq)]
pub struct AbsentIn {
    /// Without what is installed there.
    pub location: ContentLocation,
    pub content: AbsentContent,
}

/// Ends with whatever was done to a game folder.
#[derive(Default)]
struct Held {
    #[cfg(feature = "launcher")]
    _slot: Option<Slot>,
}

/// How a game directory is turned into a listing entry, which is either with
/// its installed files or without reading them.
type DescribeLocation = fn(&str, ContentLocationKind, &str, &GameDir) -> ContentLocation;

/// The game directories Quadrant installs into: the Minecraft folder and each
/// Prism instance while [`Places`] has their launcher, and Quadrant's own
/// instances while the launcher is shown.
#[derive(Clone)]
pub(crate) struct InstalledContent {
    config: ConfigStore,
    places: Places,
    prism: PrismLauncher,
    #[cfg(feature = "launcher")]
    launcher: Launcher,
}

impl InstalledContent {
    pub(crate) fn new(
        config: ConfigStore,
        places: Places,
        prism: PrismLauncher,
        #[cfg(feature = "launcher")] launcher: Launcher,
    ) -> Self {
        Self {
            config,
            places,
            prism,
            #[cfg(feature = "launcher")]
            launcher,
        }
    }

    pub(crate) fn locations(&self, include_files: bool) -> Result<Vec<ContentLocation>> {
        let describe = if include_files {
            content_location
        } else {
            content_location_header
        };
        let mut locations = Vec::new();
        if self.places.others()?.minecraft {
            locations.push(self.minecraft_location(describe)?);
        }
        #[cfg(feature = "launcher")]
        match self.instance_locations(describe) {
            Ok(instances) => locations.extend(instances),
            Err(error) => log::warn!("Ignoring instances while listing content: {error}"),
        }
        // An unreadable Prism folder must not cost the user the Minecraft
        // listing, which is the one every install has.
        match self.prism_locations(describe) {
            Ok(prism_locations) => locations.extend(prism_locations),
            Err(error) => log::warn!("Ignoring Prism instances while listing content: {error}"),
        }
        Ok(locations)
    }

    fn minecraft_location(&self, describe: DescribeLocation) -> Result<ContentLocation> {
        let applied = self.applied_to_minecraft().unwrap_or_else(|error| {
            log::warn!("Can't tell what the Minecraft folder is for: {error:#}");
            None
        });
        Ok(ContentLocation {
            minecraft_version: applied.as_ref().and_then(|pack| made_for(&pack.version)),
            mod_loader: applied.and_then(|pack| known_loader(pack.mod_loader)),
            ..describe(
                MINECRAFT_LOCATION_ID,
                ContentLocationKind::Minecraft,
                "",
                &self.minecraft_dir()?,
            )
        })
    }

    /// The Minecraft folder as a game to install into.
    fn minecraft_dir(&self) -> Result<GameDir> {
        self.places.require_others()?;
        Ok(GameDir::minecraft(&self.config.minecraft_folder()?))
    }

    #[cfg(feature = "launcher")]
    fn instance_locations(&self, describe: DescribeLocation) -> Result<Vec<ContentLocation>> {
        let Some(instances) = self.launcher.shown_instances() else {
            return Ok(Vec::new());
        };
        let list = instances.list()?;
        list.instances
            .iter()
            .map(|instance| {
                Ok(ContentLocation {
                    minecraft_version: Some(instance.minecraft_version.clone()),
                    mod_loader: instance.loader.as_ref().map(|loader| loader.kind),
                    ..describe(
                        &instance_location_id(instance.id()),
                        ContentLocationKind::Instance,
                        &instance.name,
                        &instances.game_dir(instance.id())?,
                    )
                })
            })
            .collect()
    }

    /// Quadrant's own instances that the modpack is applied to, or always played
    /// with.
    #[cfg(feature = "launcher")]
    fn instances_playing(&self, modpack: &str) -> Result<Vec<GameDir>> {
        let Some(instances) = self.launcher.shown_instances() else {
            return Ok(Vec::new());
        };
        let mut playing = instances.running_pack(&self.config.minecraft_folder()?, modpack)?;
        // Another modpack that shares it may have been played since.
        let bound = self.launcher.bound_to(modpack);
        playing.extend(bound.filter(|id| !playing.contains(id)));
        playing.iter().map(|id| instances.game_dir(id)).collect()
    }

    fn prism_locations(&self, describe: DescribeLocation) -> Result<Vec<ContentLocation>> {
        let Some(instances_dir) = self.prism.instances_dir()? else {
            return Ok(Vec::new());
        };
        Ok(self
            .prism
            .instances()?
            .into_iter()
            .map(|instance| ContentLocation {
                minecraft_version: instance.minecraft_version,
                mod_loader: known_loader(instance.mod_loader),
                ..describe(
                    &prism_location_id(&instance.id),
                    ContentLocationKind::Prism,
                    &instance.name,
                    &GameDir::prism(&instances_dir.join(&instance.id)),
                )
            })
            .collect())
    }

    /// The game directory a content location id points at.
    pub(crate) fn game_dir(&self, location_id: &str) -> Result<GameDir> {
        match parse_location_id(location_id).ok_or(ErrorCode::InvalidRequest)? {
            LocationRef::Minecraft => self.minecraft_dir(),
            LocationRef::Prism(instance_id) => self.prism.game_dir(instance_id),
            #[cfg(feature = "launcher")]
            LocationRef::Instance(instance_id) => self
                .launcher
                .shown_instances()
                .ok_or(ErrorCode::InvalidRequest)?
                .game_dir(instance_id),
        }
    }

    pub(crate) fn folder(&self, location_id: &str, mod_type: ModType) -> Result<PathBuf> {
        let kind = content_kind(mod_type)?;
        Ok(self.game_dir(location_id)?.content_folder(kind))
    }

    /// Keeps Quadrant from starting the game of this location.
    async fn hold(&self, location_id: &str) -> Result<Held> {
        #[cfg(feature = "launcher")]
        if let Some(LocationRef::Instance(id)) = parse_location_id(location_id) {
            self.game_dir(location_id)?;
            return Ok(Held {
                _slot: Some(self.launcher.claim(id).await?),
            });
        }
        #[cfg(not(feature = "launcher"))]
        let _ = location_id;
        Ok(Held::default())
    }

    /// Where what is deleted from this location goes.
    fn deleted_from(&self, location_id: &str) -> Result<DeletedFrom> {
        match parse_location_id(location_id).ok_or(ErrorCode::InvalidRequest)? {
            LocationRef::Minecraft => Ok(DeletedFrom::minecraft(&self.config.minecraft_folder()?)),
            LocationRef::Prism(id) => {
                let instances_dir = self.prism.instances_dir()?;
                let instances_dir = instances_dir.ok_or(ErrorCode::PrismInstanceMissing)?;
                let mut instances = self.prism.instances()?.into_iter();
                let name = instances.find(|it| it.id == id).map(|it| it.name);
                let name = name.as_deref().unwrap_or(id);
                Ok(DeletedFrom::instance(&instances_dir, id, name))
            }
            #[cfg(feature = "launcher")]
            LocationRef::Instance(id) => self
                .launcher
                .shown_instances()
                .ok_or(ErrorCode::InvalidRequest)?
                .deleted_from(id),
        }
    }

    /// The modpack that the Minecraft folder has now.
    fn applied_to_minecraft(&self) -> Result<Option<InstalledModpack>> {
        let mc_folder = self.config.minecraft_folder()?;
        match GameDir::minecraft(&mc_folder).applied_pack(&mc_folder) {
            Some(modpack) => PackDir::open(&mc_folder, &modpack)?.manifest(),
            None => Ok(None),
        }
    }

    /// The Minecraft version of this location, which of the Minecraft folder is
    /// that of the modpack applied to it, if there is one.
    fn minecraft_version(&self, location_id: &str) -> Result<Option<String>> {
        match parse_location_id(location_id).ok_or(ErrorCode::InvalidRequest)? {
            LocationRef::Minecraft => {
                let applied = self.applied_to_minecraft()?;
                Ok(applied.and_then(|pack| made_for(&pack.version)))
            }
            LocationRef::Prism(id) => {
                let mut instances = self.prism.instances()?.into_iter();
                Ok(instances
                    .find(|it| it.id == id)
                    .and_then(|it| it.minecraft_version))
            }
            #[cfg(feature = "launcher")]
            LocationRef::Instance(id) => {
                let instances = self.launcher.shown_instances();
                let instance = instances.ok_or(ErrorCode::InvalidRequest)?.get(id)?;
                Ok(Some(instance.minecraft_version))
            }
        }
    }

    /// The game at `content_location`, or else every one the modpack is applied
    /// to or always played with, which is the Minecraft folder if none is.
    /// Without Minecraft Launcher there can be none.
    pub(crate) fn games_of(
        &self,
        modpack: Option<&str>,
        content_location: Option<&str>,
    ) -> Result<Vec<GameDir>> {
        if let Some(location_id) = content_location {
            return Ok(vec![self.game_dir(location_id)?]);
        }
        let mc_folder = self.config.minecraft_folder()?;
        let mut dirs = Vec::new();
        if let Some(modpack) = modpack {
            let instances_dir = self.prism.instances_dir()?;
            dirs = prism::game_dirs_of(&mc_folder, instances_dir.as_deref(), modpack);
            #[cfg(feature = "launcher")]
            dirs.extend(self.instances_playing(modpack)?);
        }
        let minecraft = GameDir::minecraft(&mc_folder);
        if dirs.is_empty() {
            dirs.push(minecraft.clone());
        }
        if !self.places.others()?.minecraft {
            dirs.retain(|dir| *dir != minecraft);
        }
        Ok(dirs)
    }

    /// Where an install of `mod_type` goes: into the modpack or, a resource pack
    /// or shader, to the content location that the caller names. Without either
    /// one of those goes into the Minecraft folder, and fails if there is none.
    pub(crate) fn install_target(
        &self,
        mod_type: ModType,
        modpack: Option<&str>,
        content_location: Option<&str>,
    ) -> Result<InstallTarget> {
        let mc_folder = self.config.minecraft_folder()?;
        // A modpack is imported, and a data pack goes into a world.
        if !mod_type.is_in_modpacks() {
            return Err(ErrorCode::UnsupportedDownload.into());
        }
        let kind = ContentKind::of(mod_type);
        match (kind, content_location, modpack) {
            (None, _, None) => Err(ErrorCode::ModpackRequired.into()),
            (None, _, Some(modpack)) | (Some(_), None, Some(modpack)) => Ok(InstallTarget::Pack {
                pack: PackDir::open(&mc_folder, modpack)?,
                mod_type,
            }),
            (Some(kind), location, _) => {
                let dirs = self.games_of(None, location)?;
                if dirs.is_empty() {
                    return Err(ErrorCode::NoGameYet.into());
                }
                Ok(InstallTarget::GameDirs {
                    kind,
                    dirs,
                    mc_folder,
                })
            }
        }
    }

    /// Has every game that runs the modpack have the resource packs and shaders
    /// it has now. An instance that is installed or played meanwhile gets them the
    /// next time it starts, and so does one that a file couldn't be put into.
    pub(crate) async fn refresh(&self, modpack: &str) {
        let refreshed = async {
            let mc_folder = self.config.minecraft_folder()?;
            // While the setting is off too, or what Quadrant put there goes stale.
            let instances_dir = self.prism.instances_dir_for_maintenance()?;
            for game in prism::game_dirs_of(&mc_folder, instances_dir.as_deref(), modpack) {
                refresh_game(game, &mc_folder, Held::default()).await?;
            }
            #[cfg(feature = "launcher")]
            for id in self.launcher.running_pack(modpack) {
                let game = self.launcher.game_dir(&id)?;
                if !game.has_content_to_refresh(&mc_folder) {
                    continue;
                }
                match self.launcher.claim(&id).await {
                    Ok(slot) => {
                        let held = Held { _slot: Some(slot) };
                        refresh_game(game, &mc_folder, held).await?;
                    }
                    Err(error) => log::debug!("{id:?} follows when it starts: {error:#}"),
                }
            }
            #[cfg(feature = "launcher")]
            self.launcher.give_server_of(modpack).await;
            Ok::<_, quadrant_core::Error>(())
        };
        if let Err(error) = refreshed.await {
            log::warn!("Not every game of {modpack:?} follows it: {error:#}");
        }
    }

    /// The games that the modpack is applied to which don't have all of its
    /// resource packs and shaders.
    fn absent(&self, modpack: &str) -> Result<Vec<AbsentIn>> {
        let mc_folder = self.config.minecraft_folder()?;
        let mut all = Vec::new();
        for location in self.locations(false)? {
            let game = self.game_dir(&location.id)?;
            if game.applied_pack(&mc_folder).as_deref() != Some(modpack) {
                continue;
            }
            let content = game.absent_content(&mc_folder)?;
            #[cfg(feature = "launcher")]
            let content = match location.kind {
                // It gets them whenever it starts.
                ContentLocationKind::Instance => AbsentContent {
                    missing: Vec::new(),
                    ..content
                },
                _ => content,
            };
            if !content.is_empty() {
                all.push(AbsentIn { location, content });
            }
        }
        Ok(all)
    }
}

/// Has the games of the other launchers hold what is applied to them by now,
/// after a modpack left one of the games or came to another. Quadrant's own get
/// it whenever they start.
pub(crate) fn settle_games(config: &ConfigStore) {
    let settled = config.minecraft_folder().and_then(|mc_folder| {
        prism::settle_content(
            &mc_folder,
            instances_dir_for_maintenance(config)?.as_deref(),
        )
    });
    if let Err(error) = settled {
        log::warn!("Couldn't look at what the games have of their modpacks: {error:#}");
    }
}

/// One that fails keeps no other game from it.
async fn refresh_game(game: GameDir, mc_folder: &Path, held: Held) -> Result<()> {
    let mc_folder = mc_folder.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let _held = held;
        if let Err(error) = game.refresh_content(&mc_folder) {
            let folder = game.root().display();
            log::warn!("{folder} doesn't have all of its modpack: {error:#}");
        }
    })
    .await?;
    Ok(())
}

fn made_for(version: &str) -> Option<String> {
    stated_version(version).map(str::to_string)
}

fn known_loader(loader: ModLoader) -> Option<ModLoader> {
    (loader != ModLoader::Unknown).then_some(loader)
}

fn content_kind(mod_type: ModType) -> Result<ContentKind> {
    Ok(ContentKind::of(mod_type).ok_or(ErrorCode::InvalidRequest)?)
}

impl QuadrantHost {
    /// After whatever changed the modpack: the games that run it have its files,
    /// and Quadrant Sync hears of it.
    pub(crate) async fn modpack_changed(&self, modpack: &str) {
        self.inner.content.refresh(modpack).await;
        self.inner.pushes.push_change(modpack).await;
    }

    /// Which files of the modpack its games don't have: the player has another one
    /// of that name there, or it can't be put there, which is tried once more.
    /// Nobody was told of it then, so whoever shows the modpack asks.
    pub async fn absent_content(&self, modpack: &str) -> Result<Vec<AbsentIn>> {
        let ask = async || {
            let content = self.inner.content.clone();
            let modpack = modpack.to_string();
            tokio::task::spawn_blocking(move || content.absent(&modpack)).await?
        };
        let absent = ask().await?;
        if absent.iter().all(|it| it.content.missing.is_empty()) {
            return Ok(absent);
        }
        self.inner.content.refresh(modpack).await;
        ask().await
    }

    /// Copies installed packs from one content location into another, returning
    /// how many were copied. An unzipped one that is replaced there goes to what
    /// was recently deleted.
    pub async fn copy_content(
        &self,
        from_location: &str,
        to_location: &str,
        mod_type: ModType,
        file_names: Vec<String>,
    ) -> Result<usize> {
        let kind = content_kind(mod_type)?;
        let content = &self.inner.content;
        let from = content.folder(from_location, mod_type)?;
        let to = content.game_dir(to_location)?;
        let deleted = content.deleted_from(to_location)?;
        let mc_folder = content.config.minecraft_folder()?;
        let held = content.hold(to_location).await?;
        let copied = tokio::task::spawn_blocking(move || {
            let _held = held;
            copy_content_to_game(&from, &to, kind, &file_names, &deleted, &mc_folder)
        });
        copied.await?
    }

    /// Moves installed packs of one content location to what was recently
    /// deleted. One that is gone already is left out, and one that can't go is
    /// among the failed.
    pub async fn delete_content(
        &self,
        location: &str,
        mod_type: ModType,
        file_names: Vec<String>,
    ) -> Result<DeletedFiles> {
        let kind = content_kind(mod_type)?;
        let content = &self.inner.content;
        let game_dir = content.game_dir(location)?;
        let from = content.deleted_from(location)?;
        let mc_folder = content.config.minecraft_folder()?;
        let held = content.hold(location).await?;
        let deleted = tokio::task::spawn_blocking(move || {
            let _held = held;
            let deleted = delete_content_files(&from, &game_dir, kind, &file_names)?;
            // The modpack here can have had a file that one of these kept out.
            if let Err(error) = game_dir.refresh_content(&mc_folder) {
                log::warn!("The game doesn't have all of its modpack: {error:#}");
            }
            Ok(deleted)
        });
        deleted.await?
    }

    /// Turns installed packs on or off. The game doesn't see one that is off, and
    /// if it runs meanwhile it forgets that the pack was chosen.
    pub async fn switch_content(
        &self,
        location: &str,
        mod_type: ModType,
        file_names: &[String],
        on: bool,
    ) -> Result<()> {
        let kind = content_kind(mod_type)?;
        let content = &self.inner.content;
        let folder = content.folder(location, mod_type)?;
        let _held = content.hold(location).await?;
        switch_content_files(&folder, kind, file_names, on)
    }

    /// Which projects the packs belong to, and which have a newer file for the
    /// Minecraft version of the location.
    pub async fn check_content(
        &self,
        location: &str,
        mod_type: ModType,
        file_names: Vec<String>,
    ) -> Result<LooseFiles> {
        let content = &self.inner.content;
        let minecraft = content.minecraft_version(location)?;
        check_content_updates(
            &content.game_dir(location)?,
            content_kind(mod_type)?,
            file_names,
            minecraft.as_deref(),
            &self.inner.config_store,
        )
        .await
    }

    /// Installs the update that [`Self::check_content`] found and returns the
    /// name of the new file, which is chosen in the game where the old one was.
    pub async fn update_content(
        &self,
        location: &str,
        mod_type: ModType,
        file: &LooseFile,
    ) -> Result<String> {
        let content = &self.inner.content;
        let _held = content.hold(location).await?;
        update_content_file(
            &content.game_dir(location)?,
            content_kind(mod_type)?,
            file,
            &self.inner.config_store,
            &self.inner.events,
        )
        .await
    }

    /// Decides whether the location gets updates of a project, and which.
    pub fn set_content_rules(
        &self,
        location: &str,
        mod_type: ModType,
        project: (&ModSource, &str),
        rules: Rules,
    ) -> Result<()> {
        let (source, project) = project;
        let game_dir = self.inner.content.game_dir(location)?;
        set_content_rules(&game_dir, content_kind(mod_type)?, source, project, rules)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(not(target_os = "windows"))]
    use crate::testing::write_components;
    use crate::testing::{Folders, PACK};
    #[cfg(not(target_os = "windows"))]
    use quadrant_core::modpacks::items::PackItem;
    #[cfg(not(target_os = "windows"))]
    use serde_json::json;
    use std::fs;

    /// What one content type holds in a listed location.
    fn pack_names(location: &ContentLocation, mod_type: ModType) -> Vec<&str> {
        location
            .sections
            .iter()
            .find(|section| section.mod_type == mod_type)
            .map(|section| {
                section
                    .files
                    .iter()
                    .map(|file| file.file_name.as_str())
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn prism_locations_are_listed_without_reading_the_pack_folders() {
        let folders = Folders::new();
        fs::create_dir_all(folders.mc_folder.join("resourcepacks")).unwrap();
        fs::write(
            folders.mc_folder.join("resourcepacks").join("Faithful.zip"),
            "pack",
        )
        .unwrap();
        let game_dir = folders.write_instance("alpha", "Alpha").join("minecraft");
        fs::create_dir_all(game_dir.join("shaderpacks")).unwrap();
        fs::write(game_dir.join("shaderpacks").join("Bliss.zip"), "shader").unwrap();
        folders.use_prism(true);

        let locations = folders.content().locations(false).unwrap();

        assert_eq!(locations.len(), 2);
        assert_eq!(locations[1].id, "prism:alpha");
        assert_eq!(locations[1].name, "Alpha");
        assert_eq!(locations[1].path, game_dir.to_string_lossy());
        for location in &locations {
            assert_eq!(location.sections.len(), 2, "{}", location.id);
            assert!(
                location
                    .sections
                    .iter()
                    .all(|section| section.files.is_empty()),
                "{}",
                location.id
            );
        }
    }

    #[test]
    fn installed_content_covers_the_minecraft_folder_and_every_prism_instance() {
        let folders = Folders::new();
        folders.use_prism(false);
        fs::create_dir_all(folders.mc_folder.join("resourcepacks")).unwrap();
        fs::write(
            folders.mc_folder.join("resourcepacks").join("Faithful.zip"),
            "pack",
        )
        .unwrap();
        let game_dir = folders.write_instance("alpha", "Alpha").join("minecraft");
        fs::create_dir_all(game_dir.join("shaderpacks")).unwrap();
        fs::write(game_dir.join("shaderpacks").join("Bliss.zip"), "shader").unwrap();

        let locations = folders.content().locations(true).unwrap();
        assert_eq!(locations.len(), 1);
        assert_eq!(locations[0].id, "minecraft");
        assert_eq!(locations[0].kind, ContentLocationKind::Minecraft);
        assert_eq!(locations[0].name, "");
        assert_eq!(locations[0].path, folders.mc_folder.to_string_lossy());
        assert_eq!(
            pack_names(&locations[0], ModType::ResourcePack),
            ["Faithful.zip"]
        );
        assert!(pack_names(&locations[0], ModType::ShaderPack).is_empty());

        folders.use_prism(true);
        let locations = folders.content().locations(true).unwrap();
        assert_eq!(locations.len(), 2);
        assert_eq!(locations[1].id, "prism:alpha");
        assert_eq!(locations[1].kind, ContentLocationKind::Prism);
        assert_eq!(locations[1].name, "Alpha");
        assert_eq!(locations[1].path, game_dir.to_string_lossy());
        assert_eq!(
            pack_names(&locations[1], ModType::ShaderPack),
            ["Bliss.zip"]
        );
        assert!(pack_names(&locations[1], ModType::ResourcePack).is_empty());
    }

    #[test]
    fn content_folder_resolves_only_known_locations_and_pack_types() {
        let folders = Folders::new();
        let content = folders.content();
        folders.use_prism(false);
        let game_dir = folders.write_instance("alpha", "Alpha").join("minecraft");

        assert_eq!(
            content.folder("minecraft", ModType::ResourcePack).unwrap(),
            folders.mc_folder.join("resourcepacks")
        );
        assert_eq!(
            content.folder("minecraft", ModType::ShaderPack).unwrap(),
            folders.mc_folder.join("shaderpacks")
        );
        for (location_id, mod_type, expected) in [
            ("minecraft", ModType::Mod, "errorInvalidRequest"),
            ("nowhere", ModType::ResourcePack, "errorInvalidRequest"),
            // Prism locations stay closed while the feature is off.
            ("prism:alpha", ModType::ResourcePack, "errorForbidden"),
        ] {
            assert!(
                content
                    .folder(location_id, mod_type)
                    .unwrap_err()
                    .to_string()
                    .contains(expected),
                "{location_id:?}"
            );
        }

        folders.use_prism(true);
        assert_eq!(
            content.folder("prism:alpha", ModType::ShaderPack).unwrap(),
            game_dir.join("shaderpacks")
        );
        for (location_id, expected) in [
            ("prism:ghost", "errorPrismInstanceMissing"),
            ("prism:../alpha", "errorInvalidRequest"),
            ("prism:", "errorInvalidRequest"),
        ] {
            assert!(
                content
                    .folder(location_id, ModType::ResourcePack)
                    .unwrap_err()
                    .to_string()
                    .contains(expected),
                "{location_id:?}"
            );
        }
    }

    fn into(folders: &Folders, kind: ContentKind, dir: GameDir) -> InstallTarget {
        InstallTarget::GameDirs {
            kind,
            dirs: vec![dir],
            mc_folder: folders.mc_folder.clone(),
        }
    }

    #[test]
    fn a_pack_goes_to_the_content_location_it_is_sent_to() {
        let folders = Folders::new();
        let content = folders.content();
        let instance = folders.write_instance("alpha", "Alpha");
        let minecraft = GameDir::minecraft(&folders.mc_folder);
        folders.use_prism(true);
        let resource_pack =
            |modpack, location| content.install_target(ModType::ResourcePack, modpack, location);

        assert_eq!(
            resource_pack(Some("pack"), Some("prism:alpha")).unwrap(),
            into(
                &folders,
                ContentKind::ResourcePack,
                GameDir::prism(&instance)
            )
        );
        assert_eq!(
            content
                .install_target(ModType::ShaderPack, None, Some("minecraft"))
                .unwrap(),
            into(&folders, ContentKind::ShaderPack, minecraft.clone())
        );
        assert_eq!(
            resource_pack(None, None).unwrap(),
            into(&folders, ContentKind::ResourcePack, minecraft.clone())
        );

        for (location_id, expected) in [
            ("nowhere", "errorInvalidRequest"),
            // The automatic placement is an absent location, not an empty one.
            ("", "errorInvalidRequest"),
            ("prism:ghost", "errorPrismInstanceMissing"),
        ] {
            let error = resource_pack(None, Some(location_id)).unwrap_err();
            assert_eq!(error.to_string(), expected, "{location_id:?}");
        }

        folders.use_prism(false);
        let error = resource_pack(None, Some("prism:alpha")).unwrap_err();
        assert_eq!(error.to_string(), "errorForbidden");
    }

    #[test]
    fn what_a_modpack_has_goes_into_it_and_other_types_nowhere() {
        let folders = Folders::new();
        let content = folders.content();
        fs::create_dir_all(folders.mc_folder.join("modpacks/pack")).unwrap();
        fs::create_dir_all(folders.mc_folder.join("outside")).unwrap();

        for mod_type in [ModType::Mod, ModType::ResourcePack, ModType::ShaderPack] {
            let target = content.install_target(mod_type, Some("pack"), None);
            assert_eq!(
                target.unwrap(),
                InstallTarget::Pack {
                    pack: PackDir::open(&folders.mc_folder, "pack").unwrap(),
                    mod_type,
                }
            );
        }
        for (mod_type, modpack, expected) in [
            (ModType::Mod, None, "modpackRequired"),
            (ModType::Mod, Some("ghost"), "errorModpackMissing"),
            (ModType::Mod, Some("../outside"), "errorInvalidModpackName"),
            (ModType::Modpack, Some("pack"), "unsupportedDownload"),
            (ModType::DataPack, Some("pack"), "unsupportedDownload"),
        ] {
            let error = content.install_target(mod_type, modpack, None).unwrap_err();
            assert_eq!(error.to_string(), expected, "{mod_type:?} {modpack:?}");
        }
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn the_games_of_a_modpack_are_where_it_is_applied() {
        let folders = Folders::new();
        let (prism, content) = (folders.prism(), folders.content());
        let instance = folders.write_instance("alpha", "Alpha");
        folders.use_prism(true);

        // "pack" has no manifest, so it reports version "-" and no loader
        // version lookup is attempted.
        prism.apply("pack", "alpha").await.unwrap();

        let instances = prism.instances().unwrap();
        assert_eq!(instances.len(), 1);
        assert_eq!(instances[0].applied_modpack.as_deref(), Some("pack"));
        let games = || content.games_of(Some("pack"), None).unwrap();
        assert_eq!(games(), [GameDir::prism(&instance)]);

        folders.use_prism(false);
        assert_eq!(games(), [GameDir::minecraft(&folders.mc_folder)]);

        folders.use_prism(true);
        prism.detach("alpha").unwrap();
        assert_eq!(prism.instances().unwrap()[0].applied_modpack, None);
    }

    /// The game folder of an instance that is for the modpack already, so nobody
    /// is asked for a build of the loader.
    #[cfg(not(target_os = "windows"))]
    fn write_fabric_instance(folders: &Folders) -> PathBuf {
        let instance = folders.write_instance("alpha", "Alpha");
        write_components(
            &instance,
            json!([
                { "uid": "net.minecraft", "version": "1.21.1" },
                { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" },
            ]),
        );
        instance.join("minecraft")
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn what_changes_in_a_modpack_changes_in_its_games() {
        let folders = Folders::new();
        let host = folders.host();
        let instance = write_fabric_instance(&folders);
        write_packs(&folders.mc_folder, &["Mine.zip"]);
        write_packs(&instance, &["Mine.zip"]);
        fs::write(instance.join("resourcepacks/Both.zip"), "the player's").unwrap();
        folders.write_resource_packs(&["Look.zip", "Both.zip"]);
        folders.use_prism(true);
        host.frontend_apply_modpack(PACK.to_string()).unwrap();
        let apply = host.apply_modpack_to_prism_instance(PACK.to_string(), "alpha".to_string());
        apply.await.unwrap();

        assert_eq!(
            listed(&host, "minecraft"),
            ["Both.zip", "Look.zip", "Mine.zip"]
        );
        let absent = host.absent_content(PACK).await.unwrap();
        assert_eq!(absent.len(), 1);
        assert_eq!(absent[0].location.id, "prism:alpha");
        let AbsentContent { kept_out, missing } = &absent[0].content;
        assert_eq!(kept_out[0].to_string(), "resourcepacks/Both.zip");
        assert_eq!(missing, &[]);

        // It is a modpack's, and only that one gives it up.
        let delete = |name: &str| host.delete_content("minecraft", KIND, vec![name.to_string()]);
        let refused = delete("Look.zip").await.unwrap_err();
        assert_eq!(refused.to_string(), "errorContentOfModpack");
        let locations = host.get_installed_content(true).unwrap();
        let of_modpack: Vec<_> = locations[0].sections[0]
            .files
            .iter()
            .map(|file| file.is_of_modpack)
            .collect();
        assert_eq!(of_modpack, [true, true, false]);

        // What Quadrant put into Prism's instances is kept right without it too.
        folders.use_prism(false);
        let look = || {
            vec![PackItem::Mod {
                source: ModSource::Modrinth,
                id: "Look.zip".to_string(),
            }]
        };
        let has_look = |on: bool| {
            for game in [&folders.mc_folder, &instance] {
                let file = game.join("resourcepacks/Look.zip");
                assert_eq!(file.exists(), on, "{}", file.display());
            }
        };
        host.switch_mods(PACK, look(), false).await.unwrap();
        has_look(false);
        host.switch_mods(PACK, look(), true).await.unwrap();
        has_look(true);
        host.delete_mods(PACK, look()).await.unwrap();
        has_look(false);
        host.delete_modpack(PACK.to_string()).await.unwrap();
        let there = |game: &Path| {
            let entries = fs::read_dir(game.join("resourcepacks")).unwrap();
            let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name()).collect();
            names.sort();
            names
        };
        assert_eq!(there(&folders.mc_folder), ["Mine.zip"]);
        assert_eq!(there(&instance), ["Both.zip", "Mine.zip"]);
        let both = fs::read_to_string(instance.join("resourcepacks/Both.zip"));
        assert_eq!(both.unwrap(), "the player's");
    }

    #[tokio::test]
    async fn the_modpacks_file_comes_when_the_players_is_deleted() {
        let folders = Folders::new();
        let host = folders.host();
        write_packs(&folders.mc_folder, &["Both.zip"]);
        let both = folders.mc_folder.join("resourcepacks/Both.zip");
        fs::write(&both, "the player's").unwrap();
        folders.write_resource_packs(&["Both.zip"]);
        host.frontend_apply_modpack(PACK.to_string()).unwrap();
        assert_eq!(host.absent_content(PACK).await.unwrap().len(), 1);

        let names = vec!["Both.zip".to_string()];
        host.delete_content("minecraft", KIND, names).await.unwrap();
        assert_eq!(fs::read_to_string(&both).unwrap(), "Both.zip");
        assert!(host.absent_content(PACK).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn what_couldnt_be_put_there_comes_when_the_modpack_is_looked_at() {
        let folders = Folders::new();
        let host = folders.host();
        folders.write_resource_packs(&["Look.zip"]);
        // No folder can be made there.
        let folder = folders.mc_folder.join("resourcepacks");
        fs::write(&folder, "").unwrap();
        host.frontend_apply_modpack(PACK.to_string()).unwrap();
        let absent = host.absent_content(PACK).await.unwrap();
        let missing = &absent[0].content.missing;
        assert_eq!(missing[0].to_string(), "resourcepacks/Look.zip");

        fs::remove_file(&folder).unwrap();
        assert_eq!(host.absent_content(PACK).await.unwrap(), []);
        assert!(folder.join("Look.zip").exists());
    }

    /// As it is when another program had the file open.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn what_a_modpack_left_in_a_game_is_taken_back_later() {
        let folders = Folders::new();
        let host = folders.host();
        let instance = write_fabric_instance(&folders);
        folders.write_resource_packs(&["Look.zip"]);
        host.apply_modpack_to_prism_instance(PACK.to_string(), "alpha".to_string())
            .await
            .unwrap();
        let look = instance.join("resourcepacks/Look.zip");
        assert!(look.exists());
        fs::remove_file(instance.join("mods")).unwrap();
        folders.use_prism(false);
        settle_games(&folders.config);
        assert!(!look.exists());
    }

    /// A place with these resource packs, which have their own names in them.
    fn write_packs(game_folder: &Path, names: &[&str]) {
        let folder = game_folder.join("resourcepacks");
        fs::create_dir_all(&folder).unwrap();
        for name in names {
            fs::write(folder.join(name), name).unwrap();
        }
    }

    const KIND: ModType = ModType::ResourcePack;

    fn listed(host: &QuadrantHost, location: &str) -> Vec<String> {
        let mut locations = host.get_installed_content(true).unwrap().into_iter();
        let location = locations.find(|it| it.id == location).unwrap();
        let names = pack_names(&location, KIND).into_iter();
        names.map(str::to_string).collect()
    }

    #[tokio::test]
    async fn packs_are_copied_between_locations_both_ways() {
        let folders = Folders::new();
        let host = folders.host();
        folders.use_prism(false);
        let game_dir = folders.write_instance("alpha", "Alpha").join("minecraft");
        write_packs(&folders.mc_folder, &["Faithful.zip"]);
        write_packs(&game_dir, &["Bliss.zip"]);
        let copy = async |from, to, name: &str| {
            let names = vec![name.to_string()];
            let copied = host.copy_content(from, to, KIND, names).await;
            copied.map_err(|error| error.to_string())
        };

        let refused = copy("minecraft", "prism:alpha", "Faithful.zip").await;
        assert_eq!(refused, Err("errorForbidden".to_string()));

        folders.use_prism(true);
        for (from, to, name) in [
            ("minecraft", "prism:alpha", "Faithful.zip"),
            ("prism:alpha", "minecraft", "Bliss.zip"),
        ] {
            assert_eq!(copy(from, to, name).await, Ok(1));
            assert_eq!(listed(&host, to), ["Bliss.zip", "Faithful.zip"]);
        }
    }

    #[tokio::test]
    async fn packs_are_deleted_only_where_they_can_be_and_come_back() {
        let folders = Folders::new();
        let host = folders.host();
        folders.use_prism(false);
        let game_dir = folders.write_instance("alpha", "Alpha").join("minecraft");
        write_packs(&folders.mc_folder, &["Faithful.zip", "Keep.zip"]);
        write_packs(&game_dir, &["Bliss.zip"]);
        let delete = async |location, mod_type, name: &str| {
            let names = vec![name.to_string()];
            let done = host.delete_content(location, mod_type, names).await;
            done.map(|done| done.deleted)
                .map_err(|error| error.to_string())
        };

        for (location, mod_type, name, expected) in [
            ("prism:alpha", KIND, "Bliss.zip", "errorForbidden"),
            (
                "minecraft",
                ModType::Mod,
                "Faithful.zip",
                "errorInvalidRequest",
            ),
        ] {
            let refused = delete(location, mod_type, name).await;
            assert_eq!(refused.unwrap_err(), expected);
        }
        assert!(game_dir.join("resourcepacks/Bliss.zip").is_file());

        let faithful = delete("minecraft", KIND, "Faithful.zip").await.unwrap();
        assert_eq!(listed(&host, "minecraft"), ["Keep.zip"]);
        folders.use_prism(true);
        let bliss = delete("prism:alpha", KIND, "Bliss.zip").await.unwrap();
        assert_eq!(bliss[0].from.as_deref(), Some("Alpha"));

        let deleted = host.recently_deleted().await.unwrap();
        assert_eq!(deleted, [bliss, faithful].concat());
        for item in &deleted {
            assert_eq!(
                host.restore_deleted(&item.id).await.unwrap().name,
                item.name
            );
        }
        assert_eq!(listed(&host, "minecraft"), ["Faithful.zip", "Keep.zip"]);
        assert_eq!(listed(&host, "prism:alpha"), ["Bliss.zip"]);
        let gone = host.restore_deleted(&deleted[0].id).await.unwrap_err();
        assert_eq!(gone.to_string(), "errorDeletedMissing");

        // What was in Prism's instances isn't shown when they aren't.
        delete("prism:alpha", KIND, "Bliss.zip").await.unwrap();
        folders.use_prism(false);
        assert!(host.recently_deleted().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_pack_is_turned_off_and_an_update_is_for_the_version_of_its_place() {
        let folders = Folders::new();
        let host = folders.host();
        write_packs(&folders.mc_folder, &["Faithful.zip"]);
        let names = ["Faithful.zip".to_string()];
        for on in [false, true] {
            host.switch_content("minecraft", KIND, &names, on)
                .await
                .unwrap();
            let packs = host.get_installed_content(true).unwrap();
            assert_eq!(packs[0].sections[0].files[0].is_on, on);
        }

        folders.write_instance("alpha", "Alpha");
        folders.use_prism(true);
        folders.write_pack(&[]);
        let content = folders.content();
        let version = |location| content.minecraft_version(location).unwrap();
        assert_eq!(version("prism:alpha").as_deref(), Some("1.21.1"));
        assert_eq!(version("minecraft"), None);
        let made_for = || {
            let locations = host.get_installed_content(false).unwrap().into_iter();
            let games = locations.map(|it| (it.minecraft_version, it.mod_loader));
            games.collect::<Vec<_>>()
        };
        let vanilla = (Some("1.21.1".to_string()), None);
        assert_eq!(made_for(), [(None, None), vanilla.clone()]);
        #[cfg(not(target_os = "windows"))]
        {
            host.frontend_apply_modpack("pack".to_string()).unwrap();
            assert_eq!(version("minecraft").as_deref(), Some("1.21.1"));
            let fabric = (vanilla.0.clone(), Some(ModLoader::Fabric));
            assert_eq!(made_for(), [fabric, vanilla]);
        }
    }
}
