//! The servers of an instance. Its game writes its own list over any change
//! that is made while it runs, so none is.

use quadrant_core::{
    Result,
    launcher::servers::{self, Server, ServerRow},
};

use super::Launcher;

impl Launcher {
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
