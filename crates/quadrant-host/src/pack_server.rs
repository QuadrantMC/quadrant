//! The server that a modpack is for. Only the launcher does something with it,
//! so while that isn't shown a modpack that comes from elsewhere loses it: its
//! address couldn't be shown to whoever gets it.

use quadrant_core::{
    Result,
    models::PackServer,
    modpacks::{export::Extras, set_server},
};

use crate::QuadrantHost;

impl QuadrantHost {
    /// Says which server a modpack is for, or that it is for none. The instances
    /// that play it get a new one in their list, which keeps one that is removed
    /// here. This doesn't end with `modpack_changed`, since the files of its games
    /// stay the same and Quadrant Sync doesn't carry the server.
    pub async fn set_modpack_server(
        &self,
        modpack: &str,
        server: Option<PackServer>,
    ) -> Result<()> {
        set_server(&self.get_minecraft_folder()?, modpack, server)?;
        #[cfg(feature = "launcher")]
        self.launcher().give_server_of(modpack).await;
        Ok(())
    }

    /// `server`, which came with a modpack from elsewhere, if the user can have
    /// seen it.
    pub(crate) fn server_to_take(&self, server: Option<PackServer>) -> Option<PackServer> {
        server.filter(|_| self.shows_launcher())
    }

    /// What goes along, where nobody can be asked about a server.
    pub(crate) fn extras_to_give(&self, extras: Extras) -> Extras {
        Extras {
            server: extras.server && self.shows_launcher(),
            ..extras
        }
    }
}

#[cfg(all(test, feature = "launcher", not(target_os = "windows")))]
mod tests {
    use quadrant_core::{install::modpack::PackImport, launcher::servers::Server};

    use super::*;
    use crate::testing::{Folders, PACK};

    #[tokio::test]
    async fn a_server_goes_from_a_modpack_to_whoever_gets_it_and_into_their_game() {
        let (ours, theirs) = (Folders::new(), Folders::new());
        ours.write_pack(&[]);
        let host = ours.host();
        let instance = host.launcher().for_modpack(PACK).unwrap();
        let server = PackServer::new("Ours", "play.example.net").unwrap();
        let listed = Server {
            name: "Ours".to_string(),
            address: "play.example.net".to_string(),
            icon: None,
        };
        host.set_modpack_server(PACK, Some(server.clone()))
            .await
            .unwrap();
        let servers = host.launcher().servers(instance.id()).await.unwrap();
        assert_eq!(servers, std::slice::from_ref(&listed));

        let exported = async |host: &QuadrantHost, server| {
            let file = ours.path().join("pack.zip");
            let extras = Extras { off: false, server };
            let export = host.export_modpack_with(PACK.to_string(), file.clone(), extras);
            export.await.unwrap();
            host.read_pack_file(file).await.unwrap()
        };
        assert_eq!(exported(&host, false).await.server, None);
        let hidden = ours.host_with(&[]);
        assert_eq!(exported(&hidden, true).await.server, None);
        let pack = exported(&host, true).await;
        assert_eq!(pack.server.as_ref(), Some(&server));

        let import = |name: &str| PackImport {
            pack: pack.clone(),
            name: name.to_string(),
            turn_on_optional: false,
            icon: None,
        };
        let friend = theirs.host();
        let made = friend.import_modpack(import("New"), None).await.unwrap();
        let servers = friend.launcher().servers(&made.instance.unwrap()).await;
        assert_eq!(servers.unwrap(), [listed]);
        let has = friend.get_modpack("New").await.unwrap().server;
        assert_eq!(has, Some(server));

        let hidden = theirs.host_with(&[]);
        hidden.import_modpack(import("Other"), None).await.unwrap();
        assert_eq!(hidden.get_modpack("Other").await.unwrap().server, None);
    }
}
