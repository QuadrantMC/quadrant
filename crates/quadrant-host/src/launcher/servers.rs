//! The servers of an instance. Its game writes its own list over any change
//! that is made while it runs, so none is.

use quadrant_core::{
    Result,
    launcher::servers::{self, Server, ServerRow},
};

use super::Launcher;

impl Launcher {
    /// Gives the server of a modpack to every instance that plays it. One that is
    /// busy gets it when it starts.
    pub(crate) async fn give_server_of(&self, modpack: &str) {
        let Ok(mc_folder) = self.inner.config.minecraft_folder() else {
            return;
        };
        for id in self.running_pack(modpack) {
            if matches!(
                self.inner.instances.has_server_to_give(&id, &mc_folder),
                Ok(true)
            ) && let Ok(_slot) = self.claim(&id).await
            {
                self.give_server(&id);
            }
        }
    }

    /// See [`Instances::give_server`](quadrant_core::launcher::instance::Instances::give_server).
    /// The instance is good without it, so a failure is only logged. Whoever
    /// calls it holds the instance.
    pub(super) fn give_server(&self, id: &str) {
        let given = self.inner.config.minecraft_folder();
        let given = given.and_then(|folder| self.inner.instances.give_server(id, &folder));
        if let Err(error) = given {
            log::warn!("{id:?} didn't get the server of its modpack: {error:#}");
        }
    }

    /// In the order of the game's list.
    /// [`ping`](quadrant_core::launcher::servers::ping::ping) asks one how it is.
    pub async fn servers(&self, id: &str) -> Result<Vec<Server>> {
        self.read(id, servers::list).await
    }

    /// Adds a server at the end.
    pub async fn add_server(&self, id: &str, name: &str, address: &str) -> Result<()> {
        let (name, address) = (name.to_string(), address.to_string());
        self.hold(id, move |held| {
            servers::add(&held.game_folder, &name, &address)
        })
        .await
    }

    /// See [`servers::edit`].
    pub async fn edit_server(
        &self,
        id: &str,
        row: ServerRow,
        name: &str,
        address: &str,
    ) -> Result<()> {
        let (name, address) = (name.to_string(), address.to_string());
        self.hold(id, move |held| {
            servers::edit(&held.game_folder, &row, &name, &address)
        })
        .await
    }

    pub async fn remove_server(&self, id: &str, row: ServerRow) -> Result<()> {
        self.hold(id, move |held| servers::remove(&held.game_folder, &row))
            .await
    }

    /// See [`servers::reorder`].
    pub async fn reorder_server(&self, id: &str, row: ServerRow, to: usize) -> Result<()> {
        self.hold(id, move |held| {
            servers::reorder(&held.game_folder, &row, to)
        })
        .await
    }
}
