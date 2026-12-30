//! Installed resource packs and shader packs, wherever a game directory keeps
//! them.

use std::path::PathBuf;

use quadrant_core::{
    Result,
    content::{
        ContentLocation, ContentLocationKind, LocationRef, MINECRAFT_LOCATION_ID, content_location,
        content_location_header, copy_content_files, delete_content_files, parse_location_id,
        prism_location_id,
    },
    error::ErrorCode,
    game_dir::{ContentKind, GameDir},
    install::InstallTarget,
    models::ModType,
    pack_dir::PackDir,
    prism,
};

#[cfg(feature = "launcher")]
use {crate::launcher::Launcher, quadrant_core::content::instance_location_id};

use crate::{config_store::ConfigStore, prism::PrismLauncher};

/// How a game directory is turned into a listing entry, which is either with
/// its installed files or without reading them.
type DescribeLocation = fn(&str, ContentLocationKind, &str, &GameDir) -> ContentLocation;

/// The game directories Quadrant installs into: the Minecraft folder, each
/// Prism instance while the `prismLauncher` setting is on, and Quadrant's own
/// instances while the launcher is shown.
#[derive(Clone)]
pub(crate) struct InstalledContent {
    config: ConfigStore,
    prism: PrismLauncher,
    #[cfg(feature = "launcher")]
    launcher: Launcher,
}

impl InstalledContent {
    pub(crate) fn new(
        config: ConfigStore,
        prism: PrismLauncher,
        #[cfg(feature = "launcher")] launcher: Launcher,
    ) -> Self {
        Self {
            config,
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
        let mut locations = vec![describe(
            MINECRAFT_LOCATION_ID,
            ContentLocationKind::Minecraft,
            "",
            &GameDir::minecraft(&self.config.minecraft_folder()?),
        )];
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

    #[cfg(feature = "launcher")]
    fn instance_locations(&self, describe: DescribeLocation) -> Result<Vec<ContentLocation>> {
        let Some(instances) = self.launcher.shown_instances() else {
            return Ok(Vec::new());
        };
        let list = instances.list()?;
        list.instances
            .iter()
            .map(|instance| {
                Ok(describe(
                    &instance_location_id(instance.id()),
                    ContentLocationKind::Instance,
                    &instance.name,
                    &instances.game_dir(instance.id())?,
                ))
            })
            .collect()
    }

    /// Quadrant's own instances that a modpack is applied to are among `dirs`
    /// afterwards. The Minecraft folder is there when nothing runs the modpack,
    /// so it goes if one of them does.
    #[cfg(feature = "launcher")]
    fn add_instances_running(&self, modpack: &str, dirs: &mut Vec<GameDir>) -> Result<()> {
        let mc_folder = self.config.minecraft_folder()?;
        let Some(instances) = self.launcher.shown_instances() else {
            return Ok(());
        };
        let running = instances.running_pack(&mc_folder, modpack)?;
        if running.is_empty() {
            return Ok(());
        }
        let minecraft = GameDir::minecraft(&mc_folder);
        if minecraft.applied_pack(&mc_folder).as_deref() != Some(modpack) {
            dirs.retain(|dir| *dir != minecraft);
        }
        for id in running {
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
            .map(|instance| {
                describe(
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
            LocationRef::Minecraft => Ok(GameDir::minecraft(&self.config.minecraft_folder()?)),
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
        let kind = ContentKind::of(mod_type).ok_or(ErrorCode::InvalidRequest)?;
        Ok(self.game_dir(location_id)?.content_folder(kind))
    }

    pub(crate) fn copy(
        &self,
        from_location: &str,
        to_location: &str,
        mod_type: ModType,
        file_names: &[String],
    ) -> Result<usize> {
        copy_content_files(
            &self.folder(from_location, mod_type)?,
            &self.folder(to_location, mod_type)?,
            file_names,
        )
    }

    pub(crate) fn delete(
        &self,
        location: &str,
        mod_type: ModType,
        file_names: &[String],
    ) -> Result<usize> {
        delete_content_files(&self.folder(location, mod_type)?, file_names)
    }

    /// Where an install of `mod_type` goes: a mod into the modpack, a pack to
    /// the content location the caller names, or else to every game folder the
    /// modpack is applied to.
    pub(crate) fn install_target(
        &self,
        mod_type: ModType,
        modpack: Option<&str>,
        content_location: Option<&str>,
    ) -> Result<InstallTarget> {
        let mc_folder = self.config.minecraft_folder()?;
        if mod_type == ModType::Mod {
            let modpack = modpack.ok_or(ErrorCode::ModpackRequired)?;
            return Ok(InstallTarget::Pack(PackDir::open(&mc_folder, modpack)?));
        }
        // A modpack is imported, and a data pack goes into a world.
        let kind = ContentKind::of(mod_type).ok_or(ErrorCode::UnsupportedDownload)?;
        let dirs = match (content_location, modpack) {
            (Some(location_id), _) => vec![self.game_dir(location_id)?],
            (None, Some(modpack)) => {
                let instances_dir = self.prism.instances_dir()?;
                #[cfg_attr(not(feature = "launcher"), expect(unused_mut))]
                let mut dirs = prism::game_dirs_of(&mc_folder, instances_dir.as_deref(), modpack);
                #[cfg(feature = "launcher")]
                self.add_instances_running(modpack, &mut dirs)?;
                dirs
            }
            (None, None) => vec![GameDir::minecraft(&mc_folder)],
        };
        Ok(InstallTarget::GameDirs { kind, dirs })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folders;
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

    #[test]
    fn copy_content_copies_packs_between_locations_both_ways() {
        let folders = Folders::new();
        let content = folders.content();
        folders.use_prism(false);
        let game_dir = folders.write_instance("alpha", "Alpha").join("minecraft");
        fs::create_dir_all(folders.mc_folder.join("resourcepacks")).unwrap();
        fs::write(
            folders.mc_folder.join("resourcepacks").join("Faithful.zip"),
            "pack",
        )
        .unwrap();

        assert!(
            content
                .copy(
                    "minecraft",
                    "prism:alpha",
                    ModType::ResourcePack,
                    &["Faithful.zip".to_string()],
                )
                .unwrap_err()
                .to_string()
                .contains("errorForbidden")
        );

        folders.use_prism(true);
        assert_eq!(
            content
                .copy(
                    "minecraft",
                    "prism:alpha",
                    ModType::ResourcePack,
                    &["Faithful.zip".to_string()],
                )
                .unwrap(),
            1
        );
        assert_eq!(
            fs::read_to_string(game_dir.join("resourcepacks").join("Faithful.zip")).unwrap(),
            "pack"
        );

        fs::write(game_dir.join("resourcepacks").join("Bliss.zip"), "other").unwrap();
        assert_eq!(
            content
                .copy(
                    "prism:alpha",
                    "minecraft",
                    ModType::ResourcePack,
                    &["Bliss.zip".to_string()],
                )
                .unwrap(),
            1
        );
        assert_eq!(
            pack_names(&content.locations(true).unwrap()[0], ModType::ResourcePack),
            ["Bliss.zip", "Faithful.zip"]
        );
    }

    #[test]
    fn delete_content_removes_packs_only_from_locations_it_can_reach() {
        let folders = Folders::new();
        let content = folders.content();
        folders.use_prism(false);
        let game_dir = folders.write_instance("alpha", "Alpha").join("minecraft");
        fs::create_dir_all(folders.mc_folder.join("resourcepacks")).unwrap();
        fs::write(
            folders.mc_folder.join("resourcepacks").join("Faithful.zip"),
            "pack",
        )
        .unwrap();
        fs::write(
            folders.mc_folder.join("resourcepacks").join("Keep.zip"),
            "kept",
        )
        .unwrap();
        fs::create_dir_all(game_dir.join("resourcepacks")).unwrap();
        fs::write(game_dir.join("resourcepacks").join("Bliss.zip"), "other").unwrap();

        assert!(
            content
                .delete(
                    "prism:alpha",
                    ModType::ResourcePack,
                    &["Bliss.zip".to_string()],
                )
                .unwrap_err()
                .to_string()
                .contains("errorForbidden")
        );
        assert!(
            content
                .delete("minecraft", ModType::Mod, &["Faithful.zip".to_string()])
                .unwrap_err()
                .to_string()
                .contains("errorInvalidRequest")
        );
        assert!(game_dir.join("resourcepacks").join("Bliss.zip").is_file());

        assert_eq!(
            content
                .delete(
                    "minecraft",
                    ModType::ResourcePack,
                    &["Faithful.zip".to_string()],
                )
                .unwrap(),
            1
        );
        assert_eq!(
            pack_names(&content.locations(true).unwrap()[0], ModType::ResourcePack),
            ["Keep.zip"]
        );
    }
}
