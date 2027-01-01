//! Taking a modpack to another Minecraft version or loader, as a copy beside it.

use quadrant_core::{
    Result,
    entries::EntryKey,
    install::moving::{self, MovePlan, MoveTarget, Moved, WithoutFile},
    models::{LocalModpack, stated_version},
};

use crate::{QuadrantHost, entries};

impl QuadrantHost {
    /// What there is for `target` of everything in the modpack. Changes nothing,
    /// and asks only for what a plan from `before` doesn't know.
    pub async fn plan_move(
        &self,
        modpack: &str,
        target: &MoveTarget,
        before: Option<&MovePlan>,
    ) -> Result<MovePlan> {
        let settings = &self.inner.config_store;
        moving::plan_move(&self.pack_dir(modpack)?, target, before, settings).await
    }

    /// Makes the copy that `plan` is about, in the same group and with the same
    /// icon. It is all of it or nothing, also when the future is dropped.
    pub async fn move_modpack(
        &self,
        modpack: &str,
        plan: &MovePlan,
        name: &str,
        without_file: WithoutFile,
    ) -> Result<Moved> {
        let (settings, events) = (&self.inner.config_store, &self.inner.events);
        let pack = self.pack_dir(modpack)?;
        let moved = moving::move_modpack(&pack, plan, name, without_file, settings, events).await?;
        let (from, to) = (EntryKey::pack(modpack), EntryKey::pack(&moved.name));
        entries::copy_entry(settings, &from, &to);
        Ok(moved)
    }

    /// A name for the copy that no modpack has yet.
    pub fn name_for_moved(&self, pack: &LocalModpack, target: &MoveTarget) -> Result<String> {
        let from = MoveTarget {
            minecraft: stated_version(&pack.version)
                .unwrap_or_default()
                .to_string(),
            loader: pack.mod_loader,
        };
        self.free_pack_name(&moving::suggested_name(&pack.name, &from, target))
    }
}

#[cfg(test)]
mod tests {
    use httpmock::Method::GET;
    use quadrant_core::{
        entries::Kept,
        install::moving::Fate,
        models::{InstalledMod, ModLoader},
    };
    use serde_json::json;

    use super::*;
    use crate::testing::{Fixture, PACK, named_mod};

    fn to(minecraft: &str) -> MoveTarget {
        MoveTarget {
            minecraft: minecraft.to_string(),
            loader: ModLoader::Fabric,
        }
    }

    #[test]
    fn a_moved_modpack_is_beside_the_old_one_in_its_group() {
        let fixture = Fixture::new();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        fixture.server.mock(|when, then| {
            when.method(GET).path_includes("/version");
            then.status(200).json_body(json!([]));
        });
        fixture.server.mock(|when, then| {
            when.method(GET).path("/v2/projects");
            then.status(200).json_body(json!([]));
        });
        let link = InstalledMod {
            download_url: "https://example.com/link.jar".to_string(),
            source: quadrant_core::models::ModSource::Online,
            ..named_mod("link")
        };
        fixture.folders.write_pack(&[link]);
        std::fs::write(fixture.folders.pack_file("link.jar"), "jar").unwrap();
        let host = &fixture.host;
        let kept = Kept {
            group: Some("Testing".to_string()),
            ..Kept::default()
        };
        let config = &host.inner.config_store;
        entries::give(config, &EntryKey::pack(PACK), &kept);

        runtime.block_on(async {
            let plan = host.plan_move(PACK, &to("1.21.4"), None).await.unwrap();
            assert!(matches!(plan.mods[0].fate, Fate::Unknown { .. }));
            let old = fixture.folders.pack(PACK).await;
            let name = host.name_for_moved(&old, &to("1.21.4")).unwrap();
            assert_eq!(name, "pack 1.21.4");
            let moved = host.move_modpack(PACK, &plan, &name, WithoutFile::Off);
            assert_eq!(moved.await.unwrap().off, ["link"]);

            let copy = fixture.folders.pack(&name).await;
            assert_eq!((&*copy.version, copy.modpack_id), ("1.21.4", None));
            assert_eq!(fixture.folders.pack(PACK).await.version, "1.21.1");
            assert_eq!(entries::kept(config, &EntryKey::pack(&name)), kept);
            let again = host.name_for_moved(&old, &to("1.21.4")).unwrap();
            assert_ne!(again, name);
        });
    }
}
