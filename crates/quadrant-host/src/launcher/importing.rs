//! The instance that a modpack from a file gets.

use quadrant_core::{
    Result,
    game_dir::GameDir,
    install::modpack::PackImport,
    launcher::{
        instance::{InstanceLoader, LoaderVersion, NewInstance, PreparedInstance},
        options::InstanceOptions,
        platform::total_memory,
    },
    modpacks::edit::erase_modpack,
};

use super::{InstanceInfo, Launcher, PackGame};

impl Launcher {
    /// An instance for the pack to fill, or `None` if no instance can play it:
    /// it names no version of Minecraft, or a loader that Quadrant can't
    /// install. Of what the pack says about starting the game only `memory`, in
    /// MB, gets in, and no more of it than the computer can spare.
    pub(crate) fn prepare_for(
        &self,
        import: &PackImport,
        memory: Option<u64>,
    ) -> Result<Option<PreparedInstance>> {
        let pack = &import.pack;
        let version = pack.minecraft_version.as_deref().unwrap_or_default();
        let game = match PackGame::stated(version, pack.mod_loader) {
            Ok(game) => game,
            Err(error) => {
                log::warn!("No instance can play {:?}: {error}", import.name);
                return Ok(None);
            }
        };
        let loader = game.loader.map(|kind| InstanceLoader {
            kind,
            version: pack
                .loader_version
                .clone()
                .map_or(LoaderVersion::Latest, |version| LoaderVersion::Exact {
                    version,
                }),
        });
        let prepared = self.inner.instances.prepare(NewInstance {
            name: import.name.clone(),
            minecraft_version: game.minecraft_version,
            loader,
            options: InstanceOptions {
                max_memory: memory.map(|asked| spare(asked, total_memory())),
                ..InstanceOptions::default()
            },
        })?;
        Ok(Some(prepared))
    }

    /// Makes `prepared` an instance that plays `modpack`, which was made for
    /// it. When that fails there is neither. Returns the instance's id.
    pub(crate) fn finish_import(
        &self,
        prepared: PreparedInstance,
        modpack: &str,
    ) -> Result<String> {
        let mc_folder = self.inner.config.minecraft_folder()?;
        let instances = &self.inner.instances;
        let finished = prepared.finish().and_then(|instance| {
            let instance = self.as_new(instance);
            let applied = instances.apply_modpack(instance.id(), &mc_folder, modpack);
            if applied.is_err() {
                instances.erase(instance.id())?;
            }
            applied?;
            self.give_server(instance.id());
            Ok(instance.id().to_string())
        });
        if finished.is_err() {
            erase_modpack(&mc_folder, None, modpack)?;
        }
        finished
    }

    /// The folder of the instance that plays `modpack`, for its settings, and
    /// the version of the loader if the instance is set to one.
    pub(crate) fn game_to_export(
        &self,
        modpack: &str,
    ) -> Result<Option<(GameDir, Option<String>)>> {
        let Some(instances) = self.shown_instances() else {
            return Ok(None);
        };
        let mc_folder = self.inner.config.minecraft_folder()?;
        let running = instances.running_pack(&mc_folder, modpack)?;
        let running = running.iter().filter_map(|id| self.get(id).ok());
        let Some(info) = running.max_by_key(InstanceInfo::suits_its_modpack) else {
            return Ok(None);
        };
        // The version of another loader is no use to the modpack.
        let loader = info.instance.loader.as_ref();
        let loader = loader.filter(|_| info.made_for.is_none());
        let version = loader.and_then(|loader| match &loader.version {
            LoaderVersion::Exact { version } => Some(version.clone()),
            LoaderVersion::Latest | LoaderVersion::Recommended => None,
        });
        Ok(Some((instances.game_dir(info.instance.id())?, version)))
    }
}

/// `asked`, or three quarters of what the computer has if that is less: the
/// system needs some too. Never so little that no game starts.
fn spare(asked: u64, total: Option<u64>) -> u64 {
    const LEAST: u64 = 512;
    const MOST: u64 = 1024 * 1024;
    let most = total.map_or(MOST, |total| total / 4 * 3);
    asked.min(most).max(LEAST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pack_never_gets_more_memory_than_there_is() {
        assert_eq!(spare(8192, Some(32768)), 8192);
        assert_eq!(spare(8192, Some(8192)), 6144);
        assert_eq!(spare(8192, None), 8192);
        assert_eq!(spare(1, None), 512);
        assert_eq!(spare(u64::MAX, None), 1024 * 1024);
    }
}
