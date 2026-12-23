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
    game_dir::GameDir,
    mc_mod::ModType,
    prism,
};

use crate::{config_store::ConfigStore, prism::PrismLauncher};

/// How a game directory is turned into a listing entry, which is either with
/// its installed files or without reading them.
type DescribeLocation = fn(&str, ContentLocationKind, &str, &GameDir) -> ContentLocation;

/// The game directories Quadrant installs into: the Minecraft folder, and each
/// Prism instance while the `prismLauncher` setting is on.
pub(crate) struct InstalledContent {
    config: ConfigStore,
    prism: PrismLauncher,
}

impl InstalledContent {
    pub(crate) fn new(config: ConfigStore, prism: PrismLauncher) -> Self {
        Self { config, prism }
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
        // An unreadable Prism folder must not cost the user the Minecraft
        // listing, which is the one every install has.
        match self.prism_locations(describe) {
            Ok(prism_locations) => locations.extend(prism_locations),
            Err(error) => log::warn!("Ignoring Prism instances while listing content: {error}"),
        }
        Ok(locations)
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
        }
    }

    pub(crate) fn folder(&self, location_id: &str, mod_type: ModType) -> Result<PathBuf> {
        Ok(self
            .game_dir(location_id)?
            .content_folder(mod_type)
            .ok_or(ErrorCode::InvalidRequest)?)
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

    /// Where a single install of `mod_type` should land, with the content
    /// location a caller named resolved to a game directory first.
    pub(crate) fn install_roots(
        &self,
        mod_type: ModType,
        modpack: Option<&str>,
        content_location: Option<&str>,
    ) -> Result<Vec<PathBuf>> {
        let chosen = content_location
            .map(|location_id| self.game_dir(location_id))
            .transpose()?;
        Ok(prism::install_roots(
            &self.config.minecraft_folder()?,
            self.prism.instances_dir()?.as_deref(),
            mod_type,
            modpack,
            chosen,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Folders;
    use quadrant_core::content::PACK_TYPES;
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
            assert_eq!(location.sections.len(), PACK_TYPES.len(), "{}", location.id);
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

    #[test]
    fn install_roots_resolve_a_named_content_location_and_stay_gated() {
        let folders = Folders::new();
        let content = folders.content();
        let game_dir = folders.write_instance("alpha", "Alpha").join("minecraft");
        let minecraft_only = vec![folders.mc_folder.clone()];
        folders.use_prism(true);

        assert_eq!(
            content
                .install_roots(ModType::ResourcePack, Some("pack"), Some("prism:alpha"))
                .unwrap(),
            [game_dir]
        );
        assert_eq!(
            content
                .install_roots(ModType::ShaderPack, None, Some("minecraft"))
                .unwrap(),
            minecraft_only
        );
        // No location falls back to following the modpack, which is applied
        // nowhere here.
        assert_eq!(
            content
                .install_roots(ModType::ResourcePack, Some("pack"), None)
                .unwrap(),
            minecraft_only
        );

        for (location_id, expected) in [
            ("nowhere", "errorInvalidRequest"),
            // The automatic placement is an absent location, not an empty one.
            ("", "errorInvalidRequest"),
            ("prism:ghost", "errorPrismInstanceMissing"),
        ] {
            assert!(
                content
                    .install_roots(ModType::ResourcePack, None, Some(location_id))
                    .unwrap_err()
                    .to_string()
                    .contains(expected),
                "{location_id:?}"
            );
        }

        folders.use_prism(false);
        assert!(
            content
                .install_roots(ModType::ResourcePack, None, Some("prism:alpha"))
                .unwrap_err()
                .to_string()
                .contains("errorForbidden")
        );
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
        assert_eq!(
            content
                .install_roots(ModType::ResourcePack, Some("pack"), None)
                .unwrap(),
            [instance.join("minecraft")]
        );
        // Mods still install into the Minecraft folder, whose own `mods` link is
        // what decides the modpack folder they land in.
        assert_eq!(
            content
                .install_roots(ModType::Mod, Some("pack"), None)
                .unwrap(),
            std::slice::from_ref(&folders.mc_folder)
        );

        folders.use_prism(false);
        assert_eq!(
            content
                .install_roots(ModType::ResourcePack, Some("pack"), None)
                .unwrap(),
            std::slice::from_ref(&folders.mc_folder)
        );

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
