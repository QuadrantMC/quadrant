//! What the host does with whole modpacks: the ones in the Minecraft folder,
//! their copies in the cloud and the links that share them.

use std::path::PathBuf;

use quadrant_core::{
    Result,
    entries::EntryKey,
    error::ErrorCode,
    events::HostEvent,
    give_up::GiveUp,
    install::modpack::{
        CloudInstall, Replaced, install_modpack, install_synced_modpack, replaced_by_install,
    },
    models::{
        CloudLink, InstalledModpack, LocalModpack, ModLoader, QuadrantShareSubmissionResponse,
    },
    modpacks::{
        FREE_MODPACK, PackSummary, apply_modpack, clear_applied,
        edit::{
            PackChange, backfill_mod_hashes, create_modpack, delete_modpack, erase_modpack,
            set_modpack_sync_date, update_modpack,
        },
        export::{Extras, export_modpack_to},
        get_modpack, get_modpacks, summarize_modpacks,
    },
    pack_dir::PackDir,
    ports::EventSink as _,
    recently_deleted::{DeletedItem, ModpackPlaces},
};

use crate::{QuadrantHost, config_store::ConfigStore, content::settle_games, entries};

impl QuadrantHost {
    /// The modpacks in the Minecraft folder. None of them is applied while
    /// Minecraft Launcher is none of [`Self::other_launchers`].
    pub async fn get_modpacks(&self, hide_free: bool) -> Result<Vec<LocalModpack>> {
        let mut modpacks = get_modpacks(&self.get_minecraft_folder()?, hide_free).await?;
        if !self.other_launchers()?.minecraft {
            for modpack in &mut modpacks {
                modpack.is_applied = false;
            }
        }
        Ok(modpacks)
    }

    /// The modpack `name` as [`Self::get_modpacks`] has it, or `ModpackMissing`.
    pub async fn get_modpack(&self, name: &str) -> Result<LocalModpack> {
        let mut modpack = require_modpack(&self.inner.config_store, name).await?;
        modpack.is_applied &= self.other_launchers()?.minecraft;
        Ok(modpack)
    }

    /// See [`summarize_modpacks`]. None is applied while [`Self::get_modpacks`]
    /// has none that is.
    pub fn summarize_modpacks(&self) -> Result<Vec<PackSummary>> {
        let mut packs = summarize_modpacks(&self.get_minecraft_folder()?)?;
        if !self.other_launchers()?.minecraft {
            for pack in &mut packs {
                pack.is_applied = false;
            }
            packs.sort_by_cached_key(|pack| pack.name.to_lowercase());
        }
        Ok(packs)
    }

    pub async fn create_modpack(
        &self,
        name: String,
        version: String,
        mod_loader: ModLoader,
    ) -> Result<()> {
        create_modpack(&self.get_minecraft_folder()?, &name, &version, mod_loader)?;
        entries::is_new(&self.inner.config_store, &EntryKey::pack(name));
        Ok(())
    }

    pub async fn update_modpack(
        &self,
        modpack_source: String,
        name: Option<String>,
        version: Option<String>,
        mod_loader: Option<ModLoader>,
    ) -> Result<()> {
        let modpack_source = self.listed_name(&modpack_source)?;
        // Its name can change all the same.
        if let Err(error) = self.finish_going_back(&modpack_source).await {
            log::warn!("\"{modpack_source}\" is still on its way back: {error:#}");
        }
        let modpack = name.clone().unwrap_or_else(|| modpack_source.clone());
        #[cfg(feature = "launcher")]
        let instances = self.inner.launcher.running_pack(&modpack_source);
        let mc_folder = self.get_minecraft_folder()?;
        let prism = self.inner.prism.instances_dir_for_maintenance()?;
        let config = &self.inner.config_store;
        let (from, to) = (EntryKey::pack(&modpack_source), EntryKey::pack(&modpack));
        let replaced = entries::kept(config, &to);
        // First, so that whoever sees the new name sees all it had under the old one.
        entries::give(config, &to, &entries::kept(config, &from));
        let updated = update_modpack(
            &mc_folder,
            prism.as_deref(),
            &modpack_source,
            PackChange {
                name,
                version,
                mod_loader,
            },
        );
        // It can also fail after the rename.
        if modpack != modpack_source && !PackDir::is_listed(&mc_folder, &modpack_source)? {
            entries::follow(config, &from, Some(&to));
            #[cfg(feature = "launcher")]
            let launcher = &self.inner.launcher;
            #[cfg(feature = "launcher")]
            launcher.follow_modpack(&instances, &modpack_source, Some(&modpack));
        } else if modpack != modpack_source {
            entries::give(config, &to, &replaced);
        }
        updated?;
        self.modpack_changed(&modpack).await;
        Ok(())
    }

    /// [`Self::move_modpack_to_deleted`] for whoever offers no way back.
    pub async fn delete_modpack(&self, name: String) -> Result<()> {
        self.move_modpack_to_deleted(&name).map(drop)
    }

    /// Moves a modpack to what was recently deleted, from where
    /// [`Self::restore_deleted`] brings it back. Its cloud copy stays.
    pub fn move_modpack_to_deleted(&self, name: &str) -> Result<DeletedItem> {
        self.require_stopped(name)?;
        let (config, key) = (&self.inner.config_store, EntryKey::pack(name));
        let places = ModpackPlaces {
            #[cfg(feature = "launcher")]
            instances: self.inner.launcher.running_pack(name),
            #[cfg(feature = "launcher")]
            bound: self.inner.launcher.bound_to(name),
            #[cfg(feature = "launcher")]
            place: self.inner.launcher.kept_place(name),
            entry: entries::kept(config, &key),
            ..ModpackPlaces::default()
        };
        let deleted = delete_modpack(
            &self.get_minecraft_folder()?,
            self.inner.prism.instances_dir_for_maintenance()?.as_deref(),
            name,
            places.clone(),
        )?;
        entries::follow(config, &key, None);
        #[cfg(feature = "launcher")]
        let launcher = &self.inner.launcher;
        #[cfg(feature = "launcher")]
        launcher.follow_modpack(&places.instances, name, None);
        settle_games(config);
        Ok(deleted)
    }

    /// Deletes the modpack that stands for none, which nobody wants back.
    fn erase_free_modpack(&self) -> Result<()> {
        #[cfg(feature = "launcher")]
        let instances = self.inner.launcher.running_pack(FREE_MODPACK);
        erase_modpack(
            &self.get_minecraft_folder()?,
            self.inner.prism.instances_dir_for_maintenance()?.as_deref(),
            FREE_MODPACK,
        )?;
        #[cfg(feature = "launcher")]
        let launcher = &self.inner.launcher;
        #[cfg(feature = "launcher")]
        launcher.follow_modpack(&instances, FREE_MODPACK, None);
        Ok(())
    }

    /// The name of the modpack that is found by `name`, which can have it in
    /// another case. All that is kept of a modpack goes by its own.
    fn listed_name(&self, name: &str) -> Result<String> {
        let mc_folder = self.get_minecraft_folder()?;
        PackDir::open(&mc_folder, name)?;
        if PackDir::is_listed(&mc_folder, name)? {
            return Ok(name.to_string());
        }
        let packs = PackDir::all(&mc_folder)?;
        let mut packs = packs.iter().map(PackDir::name);
        let found = packs.find(|pack| pack.to_lowercase() == name.to_lowercase());
        Ok(found.ok_or(ErrorCode::ModpackMissing)?.to_string())
    }

    pub async fn install_modpack(&self, mut mod_config: InstalledModpack) -> Result<()> {
        mod_config.server = self.server_to_take(mod_config.server);
        let name = mod_config.name.clone();
        self.finish_going_back(&name).await?;
        install_modpack(
            &self.get_minecraft_folder()?,
            mod_config,
            &self.inner.config_store,
            &self.inner.events,
        )
        .await?;
        self.inner.content.refresh(&name).await;
        Ok(())
    }

    /// Installs a cloud pack and links it to its cloud copy, as one change. A
    /// cloud copy that listed a file twice is mended by a push.
    pub async fn install_synced_modpack(
        &self,
        mod_config: InstalledModpack,
        link: &CloudLink,
    ) -> Result<()> {
        let name = mod_config.name.clone();
        self.finish_going_back(&name).await?;
        let installed = install_synced_modpack(
            &self.get_minecraft_folder()?,
            mod_config,
            link,
            &self.inner.config_store,
            &self.inner.events,
        )
        .await?;
        self.inner.content.refresh(&name).await;
        if installed == CloudInstall::Mended {
            self.inner.pushes.push_change(&name).await;
        }
        // The account may have notes about it.
        self.inner.library.changed();
        Ok(())
    }

    /// See [`replaced_by_install`].
    pub fn replaced_by_install(&self, name: &str, cloud_id: Option<&str>) -> Result<Replaced> {
        replaced_by_install(&self.get_minecraft_folder()?, name, cloud_id)
    }

    /// Applies a modpack for Minecraft Launcher, or fails with `LauncherOnly`
    /// while that is none of [`Self::other_launchers`].
    pub fn frontend_apply_modpack(&self, name: String) -> Result<()> {
        self.inner.places.require_others()?;
        apply_modpack(&self.get_minecraft_folder()?, &name)?;
        settle_games(&self.inner.config_store);
        Ok(())
    }

    /// Stops applying a modpack to the Minecraft folder and puts back the mods
    /// that were there before one was applied.
    pub async fn clear_applied_modpack(&self) -> Result<()> {
        self.inner.places.require_others()?;
        // Older clears left an empty pack applied. There is none the first time.
        let _ = self.erase_free_modpack();
        clear_applied(&self.get_minecraft_folder()?)?;
        settle_games(&self.inner.config_store);
        Ok(())
    }

    /// Exports a modpack without what is turned off and without its server.
    pub async fn export_modpack_to(&self, modpack: String, destination: PathBuf) -> Result<()> {
        self.export_modpack_with(modpack, destination, Extras::default())
            .await
    }

    /// [`Self::export_modpack_to`] with what `extras` says. Dropping the future
    /// gives up.
    pub async fn export_modpack_with(
        &self,
        modpack: String,
        destination: PathBuf,
        extras: Extras,
    ) -> Result<()> {
        let extras = self.extras_to_give(extras);
        let mc_folder = self.get_minecraft_folder()?;
        let event_sink = self.inner.events.clone();
        let give_up = GiveUp::default();
        let _gives_up = give_up.when_dropped();
        tokio::task::spawn_blocking(move || {
            export_modpack_to(
                &mc_folder,
                &modpack,
                &destination,
                extras,
                &give_up,
                &event_sink,
            )
        })
        .await?
    }

    /// Records the file hashes older manifests lack. Hosts run it in the
    /// background at every launch; see [`backfill_mod_hashes`].
    pub async fn backfill_mod_hashes(&self) -> Result<usize> {
        backfill_mod_hashes(&self.get_minecraft_folder()?).await
    }

    pub async fn sync_modpack(&self, modpack: LocalModpack, overwrite: bool) -> Result<()> {
        self.inner.pushes.push(&modpack, overwrite).await
    }

    pub async fn delete_synced_modpack(&self, modpack_id: String) -> Result<()> {
        self.inner.pushes.delete(&modpack_id).await
    }

    pub fn set_modpack_sync_date(
        &self,
        time: u64,
        modpack: String,
        modpack_id: Option<String>,
    ) -> Result<()> {
        set_modpack_sync_date(
            &self.get_minecraft_folder()?,
            time,
            &modpack,
            modpack_id.as_deref(),
        )
    }

    /// Shares a modpack without what is turned off and without its server.
    pub async fn share_modpack(
        &self,
        modpack_name: String,
    ) -> Result<QuadrantShareSubmissionResponse> {
        self.share_modpack_with(&modpack_name, Extras::default())
            .await
    }

    /// [`Self::share_modpack`] with what `extras` says. Whoever installs it has
    /// all of its mods turned on.
    pub async fn share_modpack_with(
        &self,
        modpack_name: &str,
        extras: Extras,
    ) -> Result<QuadrantShareSubmissionResponse> {
        let mut modpack = require_modpack(&self.inner.config_store, modpack_name).await?;
        modpack.ensure_manifest_readable()?;
        if !extras.off {
            modpack.leave_out_off();
        }
        if !self.extras_to_give(extras).server {
            modpack.server = None;
        }
        self.share_modpack_raw(modpack.into()).await
    }

    pub async fn share_modpack_raw(
        &self,
        mut mod_config: InstalledModpack,
    ) -> Result<QuadrantShareSubmissionResponse> {
        // Renderer-built configs (e.g. the Sync tab) omit the manifest metadata,
        // which serde otherwise defaults to a V1 config.
        mod_config.mod_config_version = "2".to_string();
        mod_config.quadrant_version = quadrant_core::models::quadrant_version();
        let response = self
            .account()
            .share_modpack_raw(&self.inner.config_store, &mod_config)
            .await?;
        self.inner
            .events
            .publish(HostEvent::ModpackShared(response.clone()));
        if let Err(error) = self.send_telemetry().await {
            log::warn!("Share succeeded but follow-up telemetry failed: {error}");
        }
        Ok(response)
    }
}

/// The named modpack as the listing shows it, or `ModpackMissing`.
pub(crate) async fn require_modpack(config: &ConfigStore, name: &str) -> Result<LocalModpack> {
    Ok(get_modpack(&config.minecraft_folder()?, name)
        .await?
        .ok_or(ErrorCode::ModpackMissing)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{Fixture, Folders, PACK};
    use httpmock::Method::GET;
    use quadrant_core::{entries::Kept, models::modpack_path};
    use serde_json::json;
    use std::time::Instant;

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn clearing_puts_back_the_mods_that_applying_set_aside() {
        let fixture = Fixture::new();
        let host = &fixture.host;
        let mods = fixture.folders.mc_folder.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("loose.jar"), "jar").unwrap();
        host.frontend_apply_modpack(PACK.to_string()).unwrap();
        assert!(mods.is_symlink());

        host.clear_applied_modpack().await.unwrap();

        assert!(!mods.is_symlink());
        assert!(mods.join("loose.jar").is_file());
        let packs = host.get_modpacks(false).await.unwrap();
        assert!(packs.iter().all(|pack| !pack.is_applied), "{packs:?}");
        assert!(
            packs
                .iter()
                .all(|pack| pack.name != quadrant_core::modpacks::FREE_MODPACK
                    && !pack.name.starts_with("mods-backup-")),
            "{packs:?}"
        );
    }

    #[tokio::test]
    async fn clearing_does_not_wait_for_a_connection() {
        let fixture = Fixture::new();
        fixture
            .host
            .frontend_apply_modpack(PACK.to_string())
            .unwrap();
        fixture.server.mock(|when, then| {
            when.method(GET).path("/v2/tag/game_version");
            then.status(200)
                .delay(std::time::Duration::from_secs(20))
                .json_body(json!([]));
        });

        let started = Instant::now();
        fixture.host.clear_applied_modpack().await.unwrap();

        assert!(started.elapsed() < std::time::Duration::from_secs(10));
        assert!(
            fixture
                .host
                .get_modpacks(false)
                .await
                .unwrap()
                .iter()
                .all(|pack| !pack.is_applied)
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn deleting_a_modpack_gives_its_prism_instances_their_mods_back() {
        let folders = Folders::new();
        let host = folders.host();
        let instance = folders.write_instance("alpha", "Alpha");
        // "pack" has no manifest, so it reports version "-" and applying it
        // syncs no components and resolves no loader build.
        let mods_path = instance.join("minecraft").join("mods");
        std::fs::create_dir_all(&mods_path).unwrap();
        std::fs::write(mods_path.join("loose.jar"), "jar").unwrap();
        folders.use_prism(true);
        host.apply_modpack_to_prism_instance("pack".to_string(), "alpha".to_string())
            .await
            .unwrap();
        // Unlinking is maintenance, so it happens with the feature off too.
        folders.use_prism(false);

        host.delete_modpack("pack".to_string()).await.unwrap();

        assert!(!mods_path.is_symlink());
        assert!(mods_path.join("loose.jar").exists());
        assert!(
            !instance
                .join(quadrant_core::prism::PACK_MANIFEST_BACKUP)
                .exists()
        );
        assert!(!modpack_path(&folders.mc_folder, "pack").exists());
    }

    #[cfg(all(feature = "launcher", not(target_os = "windows")))]
    #[tokio::test]
    async fn a_deleted_modpack_comes_back_to_the_instances_that_had_it() {
        use quadrant_core::launcher::{instance::NewInstance, options::InstanceOptions};

        let folders = Folders::new();
        let host = folders.host();
        folders.write_pack(&[]);
        for name in ["a", "b", "c"] {
            let new = NewInstance {
                name: name.to_string(),
                minecraft_version: "1.21.1".to_string(),
                loader: None,
                options: InstanceOptions::default(),
            };
            host.launcher().create(new).unwrap();
        }
        let applied = |id: &str| host.launcher().get(id).unwrap().modpack;
        for id in ["a", "b", "c"] {
            let mods = host.launcher().game_folder(id).unwrap().join("mods");
            std::fs::create_dir_all(&mods).unwrap();
            std::fs::write(mods.join("own.jar"), "jar").unwrap();
            let apply = host.launcher().apply_modpack(id, "pack", false);
            apply.await.unwrap();
        }
        host.launcher().bind_modpack("pack", Some("a")).unwrap();

        let deleted = host.move_modpack_to_deleted("pack").unwrap();
        assert_eq!(applied("a"), None);
        host.create_modpack(
            "pack".to_string(),
            "1.21.1".to_string(),
            quadrant_core::models::ModLoader::Fabric,
        )
        .await
        .unwrap();
        let apply = host.launcher().apply_modpack("b", "pack", false);
        apply.await.unwrap();
        host.launcher().erase("c").await.unwrap();

        let name = host.restore_deleted(&deleted.id).await.unwrap().name;
        assert_eq!(name, "pack (2)");
        assert_eq!(applied("a"), Some(name.clone()));
        assert_eq!(applied("b").as_deref(), Some("pack"));
        assert_eq!(host.launcher().for_modpack(&name).unwrap().id(), "a");
        host.launcher().detach_modpack("a").await.unwrap();
        let own = host
            .launcher()
            .game_folder("a")
            .unwrap()
            .join("mods/own.jar");
        assert!(own.is_file());
    }

    /// Before Quadrant knew Prism, the way to use both was to choose an
    /// instance's folder as the Minecraft folder.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn deleting_a_modpack_keeps_the_mods_of_an_instance_that_is_the_minecraft_folder() {
        let folders = Folders::new();
        let host = folders.host();
        let mc_folder = folders.write_instance("alpha", "Alpha").join("minecraft");
        folders.set(
            &quadrant_core::settings::MC_FOLDER,
            mc_folder.to_string_lossy().into_owned(),
        );
        std::fs::create_dir_all(modpack_path(&mc_folder, "pack")).unwrap();
        let mods_path = mc_folder.join("mods");
        std::fs::create_dir_all(&mods_path).unwrap();
        std::fs::write(mods_path.join("loose.jar"), "jar").unwrap();
        host.apply_modpack_to_prism_instance("pack".to_string(), "alpha".to_string())
            .await
            .unwrap();
        assert!(host.get_modpacks(false).await.unwrap()[0].is_applied);

        host.delete_modpack("pack".to_string()).await.unwrap();

        assert!(mods_path.join("loose.jar").exists());
        assert!(!modpack_path(&mc_folder, "pack").exists());
    }

    /// The modpack is only found by that name where case doesn't count.
    #[tokio::test]
    async fn a_failed_rename_of_a_name_in_another_case_costs_no_modpack_its_group() {
        let folders = Folders::new();
        let host = folders.host();
        host.create_modpack("Other".into(), "1.21.1".into(), ModLoader::Fabric)
            .await
            .unwrap();
        let group = |name: &str| Kept {
            group: Some(name.to_string()),
            ..Kept::default()
        };
        let of = |pack: &str| entries::kept(&folders.config, &EntryKey::pack(pack));
        for pack in [PACK, "Other"] {
            entries::give(&folders.config, &EntryKey::pack(pack), &group(pack));
        }
        host.update_modpack("PACK".to_string(), Some("Other".to_string()), None, None)
            .await
            .unwrap_err();
        assert_eq!((of(PACK), of("Other")), (group(PACK), group("Other")));

        let is_found = modpack_path(&folders.mc_folder, "PACK").is_dir();
        let renamed = host.update_modpack("PACK".into(), Some("renamed".into()), None, None);
        assert_eq!(renamed.await.is_ok(), is_found);
        let now = if is_found { "renamed" } else { PACK };
        assert_eq!(of(now), group(PACK));
    }

    #[tokio::test]
    async fn renaming_a_modpack_follows_it_in_every_prism_instance() {
        let folders = Folders::new();
        let host = folders.host();
        let instance = folders.write_instance("alpha", "Alpha");
        folders.use_prism(true);
        host.apply_modpack_to_prism_instance("pack".to_string(), "alpha".to_string())
            .await
            .unwrap();
        folders.use_prism(false);

        host.update_modpack("pack".to_string(), Some("renamed".to_string()), None, None)
            .await
            .unwrap();

        let mods_path = instance.join("minecraft").join("mods");
        assert_eq!(
            mods_path.read_link().unwrap(),
            modpack_path(&folders.mc_folder, "renamed")
        );
        folders.use_prism(true);
        assert_eq!(
            host.get_prism_instances().unwrap()[0]
                .applied_modpack
                .as_deref(),
            Some("renamed")
        );
    }

    #[tokio::test]
    async fn modpack_lifecycle_link_maintenance_is_a_no_op_without_prism() {
        let folders = Folders::new();
        let host = folders.host();
        std::fs::remove_dir_all(&folders.prism_dir).unwrap();

        host.update_modpack("pack".to_string(), Some("renamed".to_string()), None, None)
            .await
            .unwrap();
        host.delete_modpack("renamed".to_string()).await.unwrap();

        assert!(!modpack_path(&folders.mc_folder, "renamed").exists());
    }
}
