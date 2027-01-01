//! Comparing modpacks, wherever they are. Nothing is installed, and a share is
//! only looked at.

use std::path::PathBuf;

use quadrant_core::{
    Result,
    compare::{Comparable, Comparison, compare},
    error::ErrorCode,
};

use crate::{QuadrantHost, modpacks::require_modpack};

/// Where a modpack to compare is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackRef {
    /// On this computer, by name.
    Local(String),
    /// In Quadrant Sync, by id.
    Synced(String),
    /// Behind a share code.
    Shared(String),
    /// In a file, as another launcher or Quadrant exports it.
    File(PathBuf),
}

impl QuadrantHost {
    /// What makes the second modpack of the first.
    pub async fn compare_modpacks(&self, from: &PackRef, to: &PackRef) -> Result<Comparison> {
        let (from, to) = futures::try_join!(self.comparable(from), self.comparable(to))?;
        Ok(compare(&from, &to))
    }

    async fn comparable(&self, pack: &PackRef) -> Result<Comparable> {
        match pack {
            PackRef::Local(name) => {
                Comparable::local(&require_modpack(&self.inner.config_store, name).await?)
            }
            PackRef::Synced(id) => {
                let packs = self.account().get_synced_modpacks(false, Some(id)).await?;
                let pack = packs.into_iter().find(|pack| pack.modpack_id == *id);
                let pack = pack.ok_or(ErrorCode::ModpackMissing)?;
                let name = pack.name.clone();
                Comparable::manifest(pack.to_installed(&name)?)
            }
            PackRef::Shared(code) => {
                Comparable::manifest(self.account().preview_shared_modpack(code).await?)
            }
            PackRef::File(path) => {
                let file = self.read_pack_file(path.clone()).await?;
                Comparable::file(&file, &self.enabled_providers()?).await
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use httpmock::Method::GET;
    use serde_json::json;

    use super::*;
    use crate::testing::{CLOUD_PACK, Fixture, PACK, named_mod};

    #[test]
    fn a_modpack_is_compared_with_one_in_sync_and_one_that_is_shared() {
        let fixture = Fixture::new();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let share = fixture.server.mock(|when, then| {
            when.method(GET)
                .path_includes("/quadrant/share/get")
                .header("X-Quadrant-Share-Preview", "1");
            let mods = json!([named_mod("kept"), named_mod("theirs")]).to_string();
            then.status(200).json_body(json!({
                "code": 1234567, "uses_left": 1,
                "mod_config": json!({
                    "modConfigVersion": "2", "name": "Theirs", "version": "1.21.1",
                    "modLoader": "Fabric", "mods": serde_json::from_str::<serde_json::Value>(&mods).unwrap(),
                }).to_string(),
            }));
        });
        let mine = PackRef::Local(PACK.to_string());
        runtime.block_on(async {
            let host = &fixture.host;
            let synced = PackRef::Synced(CLOUD_PACK.to_string());
            let synced = host.compare_modpacks(&mine, &synced).await.unwrap();
            assert_eq!(synced.diff.removed.len(), 1);
            let gone = PackRef::Synced("gone".to_string());
            let gone = host.compare_modpacks(&mine, &gone).await.unwrap_err();
            assert_eq!(gone.to_string(), ErrorCode::ModpackMissing.to_string());

            let shared = PackRef::Shared("1234567".to_string());
            let shared = host.compare_modpacks(&mine, &shared).await.unwrap();
            assert_eq!(shared.to.name, "Theirs");
            assert_eq!(shared.diff.added[0].id, "theirs");
            assert!(shared.diff.removed.is_empty());
        });
        share.assert();
    }
}
