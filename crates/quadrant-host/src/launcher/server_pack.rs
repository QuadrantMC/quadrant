//! Server packs of modpacks.

use quadrant_core::{
    Result,
    events::{HostEvent, Progress},
    launcher::server_pack::{self, Destination, ServerOptions, ServerPlan},
    pack_dir::PackDir,
    ports::{EventSink as _, SettingsStore as _},
    twins::enabled_providers,
};

use super::{GiveUp, Launcher};

impl Launcher {
    /// What a server of `modpack` would have. What its mods are set to comes
    /// from the instance that plays it, which also says which version of the
    /// loader if it is set to one. See [`server_pack::plan`].
    pub async fn plan_server_pack(&self, modpack: &str) -> Result<ServerPlan> {
        let pack = PackDir::open(&self.inner.config.minecraft_folder()?, modpack)?;
        let (game, loader) = self.game_to_export(modpack)?.unzip();
        let providers = enabled_providers(&self.inner.config.entries()?);
        let (shared, loader) = (self.shared(), loader.flatten());
        server_pack::plan(shared, &pack, game.as_ref(), loader, &providers).await
    }

    /// Makes the server pack, and tells how far it is as
    /// [`HostEvent::ExportProgress`]. Given up, it fails and leaves nothing. See
    /// [`server_pack::write`].
    pub async fn write_server_pack(
        &self,
        plan: &ServerPlan,
        options: &ServerOptions,
        to: &Destination,
        give_up: GiveUp,
    ) -> Result<()> {
        let _copying = self.copying(&give_up);
        let events = &self.inner.events;
        events.publish(HostEvent::ExportProgress(Progress::START));
        let write = server_pack::write(self.shared(), plan, options, to, events);
        give_up.or(write).await
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::Folders;

    use super::*;

    #[tokio::test]
    async fn a_server_can_be_given_up() {
        let folders = Folders::new();
        let host = folders.host();
        let launcher = host.launcher();
        let plan: ServerPlan = serde_json::from_value(serde_json::json!({
            "modpack": "Alpha", "minecraftVersion": "1.21.1", "modLoader": "Fabric",
            "loaderVersion": "0.20.1", "java": 21, "mods": [], "missing": [], "silent": [],
        }))
        .unwrap();
        let give_up = GiveUp::default();
        give_up.now();
        let to = Destination::Folder(folders.path().join("server"));
        let options = plan.usual();
        let made = launcher.write_server_pack(&plan, &options, &to, give_up);
        assert!(made.await.is_err());
        assert!(!to.path().exists() && !launcher.is_copying());
    }
}
