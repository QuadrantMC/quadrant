//! Which other launchers there are for Quadrant: Minecraft Launcher and Prism
//! Launcher. Whatever offers, reads or changes a game of theirs asks here, and
//! the app follows [`QuadrantHost::other_launchers`](crate::QuadrantHost::other_launchers).
//!
//! The setting `launcherOnly` takes both away while Quadrant can start games
//! itself. It is never synced, as that would take them away on every computer.

use quadrant_core::{Result, error::ErrorCode, ports::SettingsStore as _, settings};

#[cfg(feature = "launcher")]
use crate::launcher::Launcher;

use crate::config_store::ConfigStore;

/// The other launchers that modpacks and packs can go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OtherLaunchers {
    pub minecraft: bool,
    /// Whether the user lets Quadrant use it, installed or not.
    pub prism: bool,
}

impl OtherLaunchers {
    /// Whether the user only plays in Quadrant.
    pub fn is_none(self) -> bool {
        self == Self::NONE
    }

    const NONE: Self = Self {
        minecraft: false,
        prism: false,
    };
}

#[derive(Clone)]
pub(crate) struct Places {
    config: ConfigStore,
    #[cfg(feature = "launcher")]
    launcher: Launcher,
}

impl Places {
    pub(crate) fn new(
        config: ConfigStore,
        #[cfg(feature = "launcher")] launcher: Launcher,
    ) -> Self {
        Self {
            config,
            #[cfg(feature = "launcher")]
            launcher,
        }
    }

    pub(crate) fn others(&self) -> Result<OtherLaunchers> {
        if self.is_launcher_only()? {
            return Ok(OtherLaunchers::NONE);
        }
        Ok(OtherLaunchers {
            minecraft: true,
            prism: self.config.get(&settings::PRISM_LAUNCHER)?,
        })
    }

    /// Fails with [`ErrorCode::LauncherOnly`] while there is no other launcher.
    pub(crate) fn require_others(&self) -> Result<()> {
        if self.is_launcher_only()? {
            return Err(ErrorCode::LauncherOnly.into());
        }
        Ok(())
    }

    /// See [`Launcher::is_only`].
    pub(crate) fn is_launcher_only(&self) -> Result<bool> {
        #[cfg(feature = "launcher")]
        return self.launcher.decide_only();
        #[cfg(not(feature = "launcher"))]
        Ok(false)
    }
}

#[cfg(all(test, feature = "launcher"))]
mod tests {
    use std::fs;

    #[cfg(not(target_os = "windows"))]
    use quadrant_core::{
        content::ContentLocationKind, pack_export::ExportFormat, prism::PrismInstance,
    };
    use quadrant_core::{
        events::{HostEvent, LauncherAccess},
        game_dir::GameDir,
        give_up::GiveUp,
        models::{ModLoader, ModType},
    };
    use serde_json::json;

    use super::*;
    use crate::{
        QuadrantHost,
        testing::{Folders, PACK},
    };

    const BOTH: OtherLaunchers = OtherLaunchers {
        minecraft: true,
        prism: true,
    };

    fn only_quadrant(host: &QuadrantHost, on: bool) {
        host.change_settings(|values| settings::LAUNCHER_ONLY.write(values, on))
            .unwrap();
    }

    fn code<T: std::fmt::Debug>(result: Result<T>) -> ErrorCode {
        ErrorCode::classify(&result.unwrap_err()).unwrap()
    }

    #[cfg(not(target_os = "windows"))]
    fn kinds(host: &QuadrantHost) -> Vec<ContentLocationKind> {
        let locations = host.get_installed_content(false).unwrap().into_iter();
        locations.map(|location| location.kind).collect()
    }

    #[test]
    fn the_setting_counts_only_where_quadrant_can_start_a_game() {
        let folders = Folders::new();
        let shown = folders.host();
        let others = |host: &QuadrantHost| host.other_launchers().unwrap();
        assert_eq!(others(&shown), BOTH, "it is off by default");
        only_quadrant(&shown, true);
        assert!(others(&shown).is_none());

        let hidden = folders.host_with(&[]);
        assert_eq!(others(&hidden), BOTH);
        // Everybody has the launcher, but nobody is signed in.
        folders
            .config
            .edit(|values| {
                let answer = json!({ "login": null, "features": ["launcher"], "at": 0 });
                values.insert("featuresOfAll".to_string(), answer);
            })
            .unwrap();
        let signed_out = folders.host_with(&[]);
        assert_eq!(
            signed_out.launcher().access(),
            LauncherAccess::NeedsQuadrantId
        );
        assert_eq!(others(&signed_out), BOTH);

        // Prism's own switch is as it was afterwards.
        folders.use_prism(false);
        assert!(others(&shown).is_none());
        only_quadrant(&shown, false);
        assert_eq!(
            others(&shown),
            OtherLaunchers {
                prism: false,
                ..BOTH
            }
        );
    }

    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn the_other_launchers_are_no_places_until_it_is_off_again() {
        use ContentLocationKind::{Instance, Minecraft, Prism};
        let folders = Folders::new();
        folders.write_pack(&[]);
        folders.write_instance("alpha", "Alpha");
        let host = folders.host();
        host.frontend_apply_modpack(PACK.to_string()).unwrap();
        let apply = || host.apply_modpack_to_prism_instance(PACK.to_string(), "alpha".to_string());
        apply().await.unwrap();
        let is_applied = async || {
            let listed = host.get_modpacks(false).await.unwrap()[0].is_applied;
            assert_eq!(host.get_modpack(PACK).await.unwrap().is_applied, listed);
            assert_eq!(host.summarize_modpacks().unwrap()[0].is_applied, listed);
            listed
        };
        let runs_it = |instances: &[PrismInstance]| {
            let applied = instances.iter().map(|it| it.applied_modpack.as_deref());
            applied.collect::<Vec<_>>() == [Some(PACK)]
        };
        assert!(is_applied().await);
        assert_eq!(kinds(&host), [Minecraft, Prism]);

        only_quadrant(&host, true);

        assert!(!is_applied().await);
        assert!(kinds(&host).is_empty());
        assert!(host.get_prism_instances().unwrap().is_empty());
        assert!(
            host.get_prism_sync_plans(PACK.to_string())
                .await
                .unwrap()
                .is_empty()
        );
        let refused = [
            code(host.frontend_apply_modpack(PACK.to_string())),
            code(host.clear_applied_modpack().await),
            code(apply().await),
            code(host.detach_prism_instance("alpha".to_string())),
            code(host.content_folder("minecraft", ModType::ShaderPack)),
            code(host.content_folder("prism:alpha", ModType::ShaderPack)),
        ];
        assert_eq!(refused, [ErrorCode::LauncherOnly; 6]);
        let target = |modpack| {
            let content = &host.inner.content;
            content.install_target(ModType::ShaderPack, modpack, None)
        };
        assert_eq!(code(target(None)), ErrorCode::NoGameYet);
        assert_eq!(code(target(Some(PACK))), ErrorCode::NoGameYet);
        // It has no game, which nothing but packs need.
        assert!(host.missing_files(PACK).await.unwrap().is_empty());
        host.plan_export(PACK, ExportFormat::Modrinth)
            .await
            .unwrap();
        host.launcher().for_modpack(PACK).unwrap();
        assert!(target(Some(PACK)).is_ok(), "Quadrant's own game has it");
        assert_eq!(kinds(&host), [Instance]);

        only_quadrant(&host, false);

        assert!(is_applied().await);
        assert!(runs_it(&host.get_prism_instances().unwrap()));
        assert_eq!(kinds(&host), [Minecraft, Instance, Prism]);
    }

    /// Its instance has another one that was played since.
    #[tokio::test]
    async fn a_modpack_that_shares_an_instance_has_it_as_its_game() {
        let folders = Folders::new();
        folders.write_pack(&[]);
        let host = folders.host();
        let launcher = host.launcher();
        let shared = launcher.for_modpack(PACK).unwrap();
        host.create_modpack("other".into(), "1.21.1".into(), ModLoader::Fabric)
            .await
            .unwrap();
        for pack in [PACK, "other"] {
            launcher.bind_modpack(pack, Some(shared.id())).unwrap();
        }
        let is_shared = || {
            let content = &host.inner.content;
            let games = content.games_of(Some(PACK), None).unwrap();
            let game = launcher.game_folder(shared.id()).unwrap();
            games.iter().map(GameDir::root).eq([game.as_path()])
        };
        assert!(is_shared());
        launcher
            .apply_modpack(shared.id(), "other", false)
            .await
            .unwrap();
        assert!(
            is_shared(),
            "it is played there, not in the Minecraft folder"
        );
        only_quadrant(&host, true);
        assert!(is_shared());
    }

    #[test]
    fn a_change_is_told_whoever_made_it() {
        let folders = Folders::new();
        let host = folders.host();
        let mut events = host.subscribe_events();
        let mut told = || {
            let told = std::iter::from_fn(|| events.try_recv().ok());
            told.filter_map(|event| match event {
                HostEvent::LauncherOnly(on) => Some(on),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        only_quadrant(&host, true);
        only_quadrant(&host, true);
        assert_eq!((told(), host.launcher().is_only()), (vec![true], true));
        // Another process, whose change shows once this one looks.
        only_quadrant(&folders.host(), false);
        host.other_launchers().unwrap();
        assert_eq!((told(), host.launcher().is_only()), (vec![false], false));
    }

    /// Its links are kept right, as they are while Prism is switched off.
    #[cfg(not(target_os = "windows"))]
    #[tokio::test]
    async fn a_modpack_renamed_meanwhile_is_still_applied_elsewhere() {
        let folders = Folders::new();
        folders.write_pack(&[]);
        folders.write_instance("alpha", "Alpha");
        let host = folders.host();
        host.frontend_apply_modpack(PACK.to_string()).unwrap();
        host.apply_modpack_to_prism_instance(PACK.to_string(), "alpha".to_string())
            .await
            .unwrap();
        only_quadrant(&host, true);
        host.update_modpack(PACK.to_string(), Some("renamed".to_string()), None, None)
            .await
            .unwrap();
        only_quadrant(&host, false);
        assert!(host.get_modpack("renamed").await.unwrap().is_applied);
        let instances = host.get_prism_instances().unwrap();
        assert_eq!(instances[0].applied_modpack.as_deref(), Some("renamed"));
    }

    #[tokio::test]
    async fn what_was_deleted_from_their_games_waits_and_a_modpack_does_not() {
        let folders = Folders::new();
        let host = folders.host();
        for game in [
            folders.mc_folder.clone(),
            folders.write_instance("alpha", "Alpha").join("minecraft"),
        ] {
            fs::create_dir_all(game.join("shaderpacks")).unwrap();
            fs::write(game.join("shaderpacks/Bliss.zip"), "shader").unwrap();
        }
        let mut packs = Vec::new();
        for location in ["minecraft", "prism:alpha"] {
            let names = vec!["Bliss.zip".to_string()];
            let deleted = host.delete_content(location, ModType::ShaderPack, names);
            packs.extend(deleted.await.unwrap().deleted);
        }
        let modpack = host.move_modpack_to_deleted(PACK).unwrap();

        only_quadrant(&host, true);
        assert_eq!(
            host.recently_deleted().await.unwrap(),
            std::slice::from_ref(&modpack)
        );
        let restored = host.restore_deleted(&packs[0].id).await;
        assert_eq!(code(restored), ErrorCode::DeletedMissing);
        host.restore_deleted(&modpack.id).await.unwrap();

        only_quadrant(&host, false);
        assert_eq!(host.recently_deleted().await.unwrap().len(), 2);
        for pack in packs {
            host.restore_deleted(&pack.id).await.unwrap();
        }
    }

    #[tokio::test]
    async fn prisms_instances_can_still_be_copied() {
        let folders = Folders::new();
        folders.write_instance("alpha", "Alpha");
        let host = folders.host();
        let choices = || host.launcher().prism_instances().unwrap().len();
        // Its own switch isn't there to turn back on.
        folders.use_prism(false);
        assert_eq!(choices(), 0);
        only_quadrant(&host, true);
        assert_eq!(choices(), 1);
        let ids = vec!["alpha".to_string()];
        let import = host.launcher().import_prism(ids, GiveUp::default());
        assert_eq!(import.await.unwrap().made.len(), 1);
    }
}
