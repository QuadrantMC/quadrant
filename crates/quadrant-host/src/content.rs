//! Installed resource packs and shader packs, wherever a game directory keeps
//! them.
//!
//! Whatever changes one of Quadrant's own instances holds it meanwhile, and
//! fails while its game runs. Whether another launcher's game does can't be
//! known.

use std::path::PathBuf;

use quadrant_core::{
    Result,
    content::{
        ContentLocation, ContentLocationKind, LocationRef, MINECRAFT_LOCATION_ID,
        check_content_updates, content_location, content_location_header, copy_content_files,
        delete_content_files, parse_location_id, prism_location_id, set_content_rules,
        switch_content_files, update_content_file,
    },
    error::ErrorCode,
    game_dir::{ContentKind, GameDir},
    install::InstallTarget,
    loose::{LooseFile, LooseFiles},
    models::{InstalledModpack, ModLoader, ModSource, ModType, stated_version},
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

use crate::{QuadrantHost, config_store::ConfigStore, places::Places, prism::PrismLauncher};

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

    /// Quadrant's own instances that a modpack is applied to, or always played
    /// with, are among `dirs` afterwards. The Minecraft folder is there when
    /// nothing runs the modpack, so it goes if one of them does.
    #[cfg(feature = "launcher")]
    fn add_instances_playing(&self, modpack: &str, dirs: &mut Vec<GameDir>) -> Result<()> {
        let mc_folder = self.config.minecraft_folder()?;
        let Some(instances) = self.launcher.shown_instances() else {
            return Ok(());
        };
        let mut playing = instances.running_pack(&mc_folder, modpack)?;
        // Another modpack that shares it may have been played since.
        let bound = self.launcher.bound_to(modpack);
        playing.extend(bound.filter(|id| !playing.contains(id)));
        if playing.is_empty() {
            return Ok(());
        }
        let minecraft = GameDir::minecraft(&mc_folder);
        if minecraft.applied_pack(&mc_folder).as_deref() != Some(modpack) {
            dirs.retain(|dir| *dir != minecraft);
        }
        for id in playing {
            dirs.push(instances.game_dir(&id)?);
        }
        Ok(())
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
    fn game_dir(&self, location_id: &str) -> Result<GameDir> {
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
        let minecraft = GameDir::minecraft(&mc_folder);
        let mut dirs = match modpack {
            Some(modpack) => {
                let instances_dir = self.prism.instances_dir()?;
                #[cfg_attr(not(feature = "launcher"), expect(unused_mut))]
                let mut dirs = prism::game_dirs_of(&mc_folder, instances_dir.as_deref(), modpack);
                #[cfg(feature = "launcher")]
                self.add_instances_playing(modpack, &mut dirs)?;
                dirs
            }
            None => vec![minecraft.clone()],
        };
        if !self.places.others()?.minecraft {
            dirs.retain(|dir| *dir != minecraft);
        }
        Ok(dirs)
    }

    /// Where an install of `mod_type` goes: a mod into the modpack, a pack to
    /// [`Self::games_of`]. Fails if that is nowhere.
    pub(crate) fn install_target(
        &self,
        mod_type: ModType,
        modpack: Option<&str>,
        content_location: Option<&str>,
    ) -> Result<InstallTarget> {
        if mod_type == ModType::Mod {
            let modpack = modpack.ok_or(ErrorCode::ModpackRequired)?;
            let pack = PackDir::open(&self.config.minecraft_folder()?, modpack)?;
            return Ok(InstallTarget::Pack(pack));
        }
        // A modpack is imported, and a data pack goes into a world.
        let kind = ContentKind::of(mod_type).ok_or(ErrorCode::UnsupportedDownload)?;
        let dirs = self.games_of(modpack, content_location)?;
        if dirs.is_empty() {
            return Err(ErrorCode::NoGameYet.into());
        }
        Ok(InstallTarget::GameDirs { kind, dirs })
    }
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
        let to = content.folder(to_location, mod_type)?;
        let deleted = content.deleted_from(to_location)?;
        let held = content.hold(to_location).await?;
        let copied = tokio::task::spawn_blocking(move || {
            let _held = held;
            copy_content_files(&from, &to, kind, &file_names, &deleted)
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
        let folder = content.folder(location, mod_type)?;
        let from = content.deleted_from(location)?;
        let held = content.hold(location).await?;
        let deleted = tokio::task::spawn_blocking(move || {
            let _held = held;
            delete_content_files(&from, kind, &folder, &file_names)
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
    use crate::testing::Folders;
    use std::{fs, path::Path};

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

    fn into(kind: ContentKind, dir: GameDir) -> InstallTarget {
        InstallTarget::GameDirs {
            kind,
            dirs: vec![dir],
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
            into(ContentKind::ResourcePack, GameDir::prism(&instance))
        );
        assert_eq!(
            content
                .install_target(ModType::ShaderPack, None, Some("minecraft"))
                .unwrap(),
            into(ContentKind::ShaderPack, minecraft.clone())
        );
        // No location falls back to following the modpack, which is applied
        // nowhere here.
        for modpack in [Some("pack"), None] {
            assert_eq!(
                resource_pack(modpack, None).unwrap(),
                into(ContentKind::ResourcePack, minecraft.clone())
            );
        }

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
    fn a_mod_goes_into_a_modpack_and_other_types_nowhere() {
        let folders = Folders::new();
        let content = folders.content();
        fs::create_dir_all(folders.mc_folder.join("modpacks/pack")).unwrap();
        fs::create_dir_all(folders.mc_folder.join("outside")).unwrap();

        assert_eq!(
            content
                .install_target(ModType::Mod, Some("pack"), None)
                .unwrap(),
            InstallTarget::Pack(PackDir::open(&folders.mc_folder, "pack").unwrap())
        );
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
    async fn resource_packs_follow_a_modpack_into_its_prism_instances() {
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
        let target = || {
            content
                .install_target(ModType::ResourcePack, Some("pack"), None)
                .unwrap()
        };
        assert_eq!(
            target(),
            into(ContentKind::ResourcePack, GameDir::prism(&instance))
        );

        folders.use_prism(false);
        let minecraft = GameDir::minecraft(&folders.mc_folder);
        assert_eq!(target(), into(ContentKind::ResourcePack, minecraft));

        folders.use_prism(true);
        prism.detach("alpha").unwrap();
        assert_eq!(prism.instances().unwrap()[0].applied_modpack, None);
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
