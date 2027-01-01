//! What only the pictures ask of the tab: servers that nobody asks, and its
//! dialogs without a press.

use gpui::{Context, Entity, Window};
use quadrant_core::launcher::{
    servers::ping::ServerStatus,
    worlds::{World, backups::Backup},
};

use super::{DataPacks, Game, Inside, Ping, Worlds, dialogs};
use crate::loadable::Loadable;

impl Worlds {
    /// Has each of these servers answer so, or not at all.
    pub fn preview_answers(
        &mut self,
        answers: impl IntoIterator<Item = (String, Option<ServerStatus>)>,
        cx: &mut Context<Self>,
    ) {
        for (address, status) in answers {
            self.asked.insert(address.clone());
            let ping = status.map_or(Ping::Silent, Ping::Online);
            self.pings.insert(address, ping);
        }
        cx.notify();
    }

    fn world(&self, folder: &str) -> Option<World> {
        let Loadable::Ready(Game { worlds, .. }) = &self.game else {
            return None;
        };
        worlds.iter().find(|world| world.folder == folder).cloned()
    }

    /// Asks how to copy a world into the instance `to`.
    pub fn preview_copy(
        &mut self,
        folder: &str,
        to: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(world) = self.world(folder) {
            let form = dialogs::copy_world(self.id.clone(), &world, window, cx);
            form.update(cx, |form, cx| form.preview_choose(to, window, cx));
        }
    }

    pub fn preview_server(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        dialogs::describe_server(self.id.clone(), None, window, cx);
    }

    pub fn preview_delete(&mut self, folder: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(world) = self.world(folder) {
            dialogs::delete_world(self.id.clone(), &world, window, cx);
        }
    }

    /// Opens the data packs of a world.
    pub fn preview_packs(
        &mut self,
        folder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DataPacks>> {
        let world = self.world(folder)?;
        self.open_packs(world, window, cx);
        match &self.inside {
            Some(Inside::Packs(packs)) => Some(packs.clone()),
            _ => None,
        }
    }

    /// Opens the backups of a world, or of all.
    pub fn preview_backups(
        &mut self,
        folder: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let world = folder.and_then(|folder| self.world(folder));
        self.open_backups(world, window, cx);
    }

    /// Asks how to restore `backup`.
    pub fn preview_restore(
        &self,
        backup: &Backup,
        in_place: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let of = self.id.clone();
        match in_place {
            true => dialogs::restore_in_place(of, backup, window, cx),
            false => dialogs::restore_as_new(of, backup, window, cx),
        }
    }
}
