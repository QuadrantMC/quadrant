//! The server of a modpack in the list of the instance that plays it. It gets
//! there once: a player who deletes it there doesn't want it back.

use std::path::Path;

use serde::{Deserialize, Serialize};

use super::Instances;
use crate::{Result, launcher::servers, models::PackServer, pack_dir::PackDir};

/// The server of a modpack that an instance had last.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(super) struct Given {
    address: String,
    /// Whether Quadrant put it into the list. Otherwise the player had it there,
    /// and it isn't changed when the modpack's moves.
    was_added: bool,
}

/// A server that an instance hasn't got from its modpack yet.
struct ToGive {
    modpack: String,
    server: PackServer,
    before: Option<Given>,
}

impl Instances {
    pub fn has_server_to_give(&self, id: &str, mc_folder: &Path) -> Result<bool> {
        Ok(self.server_to_give(id, mc_folder)?.is_some())
    }

    /// Adds the server of the instance's modpack to the game's list, or has the
    /// one there follow it to its new address. The caller keeps the game from
    /// running meanwhile.
    pub fn give_server(&self, id: &str, mc_folder: &Path) -> Result<()> {
        let Some(new) = self.server_to_give(id, mc_folder)? else {
            return Ok(());
        };
        let (game_dir, server) = (self.game_dir(id)?, new.server);
        let before = new.before.as_ref().filter(|before| before.was_added);
        let before = before.map(|before| &*before.address);
        let was_added = servers::give(game_dir.root(), &server, before)?;
        self.edit(id, |instance| {
            let address = server.address().to_string();
            let given = Given { address, was_added };
            instance.given_servers.insert(new.modpack, given);
        })?;
        Ok(())
    }

    fn server_to_give(&self, id: &str, mc_folder: &Path) -> Result<Option<ToGive>> {
        let Some(modpack) = self.game_dir(id)?.applied_pack(mc_folder) else {
            return Ok(None);
        };
        let manifest = PackDir::open(mc_folder, &modpack)?.manifest()?;
        let Some(server) = manifest.and_then(|manifest| manifest.server) else {
            return Ok(None);
        };
        let before = self.get(id)?.given_servers.remove(&modpack);
        let is_new = before.as_ref().map(|before| &*before.address) != Some(server.address());
        Ok(is_new.then_some(ToGive {
            modpack,
            server,
            before,
        }))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::{
        launcher::{
            instance::NewInstance,
            options::InstanceOptions,
            servers::{ServerRow, add, list, remove},
        },
        models::ModLoader,
        modpacks::{
            edit::{PackChange, create_modpack, update_modpack},
            set_server,
        },
    };

    #[test]
    fn an_instance_gets_the_server_of_its_modpack_once() {
        let dir = tempfile::tempdir().unwrap();
        let mc_folder = dir.path().join(".minecraft");
        std::fs::create_dir_all(mc_folder.join("modpacks")).unwrap();
        create_modpack(&mc_folder, "alpha", "1.21.1", ModLoader::Fabric).unwrap();
        let instances = Instances::new(dir.path());
        let new = NewInstance {
            name: "a".to_string(),
            minecraft_version: "1.21.1".to_string(),
            loader: None,
            options: InstanceOptions::default(),
        };
        let id = instances.create(new).unwrap().id().to_string();
        let game = instances.game_dir(&id).unwrap().root().to_path_buf();
        add(&game, "Mine", "mine.example").unwrap();
        let set_of = |pack: &str, name: &str, address: &str| {
            let server = PackServer::new(name, address).unwrap();
            set_server(&mc_folder, pack, Some(server)).unwrap();
        };
        let set = |name: &str, address: &str| set_of("alpha", name, address);
        let servers = || {
            instances.give_server(&id, &mc_folder).unwrap();
            assert!(!instances.has_server_to_give(&id, &mc_folder).unwrap());
            let list = list(&game).unwrap().into_iter();
            list.map(|it| (it.name, it.address)).collect::<Vec<_>>()
        };
        let row = |name: &str, address: &str| (name.to_string(), address.to_string());
        let mine = row("Mine", "mine.example");

        set("Ours", "10.0.0.7");
        assert_eq!(servers(), [mine.clone()], "it doesn't play the modpack");
        instances.apply_modpack(&id, &mc_folder, "alpha").unwrap();
        assert!(instances.has_server_to_give(&id, &mc_folder).unwrap());
        assert_eq!(servers(), [mine.clone(), row("Ours", "10.0.0.7")]);
        set("Ours", "10.0.0.8");
        assert_eq!(servers(), [mine.clone(), row("Ours", "10.0.0.8")]);

        let ours = ServerRow {
            index: 1,
            address: "10.0.0.8".to_string(),
        };
        remove(&game, &ours).unwrap();
        assert_eq!(servers(), [mine.clone()], "it was deleted");
        let change = PackChange {
            name: Some("beta".into()),
            ..PackChange::default()
        };
        update_modpack(&mc_folder, None, "alpha", change).unwrap();
        instances.apply_modpack(&id, &mc_folder, "beta").unwrap();
        instances.follow_name("alpha", Some("beta")).unwrap();
        assert_eq!(servers(), [mine.clone()], "it only has another name");
        instances.follow_name("beta", None).unwrap();
        assert!(instances.get(&id).unwrap().given_servers.is_empty());

        set_of("beta", "Theirs", "MINE.example");
        assert_eq!(servers(), [mine.clone()], "it is there");
        set_of("beta", "Theirs", "new.example");
        let theirs = row("Theirs", "new.example");
        assert_eq!(servers(), [mine, theirs], "the player's stays");
    }
}
