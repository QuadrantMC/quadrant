//! Going back in the history of a modpack. Core keeps it as the modpack changes;
//! here it is made sure that nobody plays the modpack meanwhile, and that its
//! games and its cloud copy follow.

use quadrant_core::{
    Result,
    modpacks::history::{self, PastChange},
    pack_dir::PackDir,
};
use tokio::task::spawn_blocking;

use crate::QuadrantHost;

impl QuadrantHost {
    /// The changes of a modpack that [`Self::go_back`] can take back, the latest
    /// first.
    pub async fn modpack_history(&self, modpack: &str) -> Result<Vec<PastChange>> {
        let pack = self.pack_dir(modpack)?;
        spawn_blocking(move || history::history(&pack)).await?
    }

    /// Makes a modpack again what it was before the change `point`, and returns
    /// the point that leads forward again. `None` when it is that already. For
    /// Quadrant Sync it is an edit like any other.
    pub async fn go_back(&self, modpack: &str, point: u32) -> Result<Option<u32>> {
        self.take_back(modpack, point, history::go_back).await
    }

    /// [`Self::go_back`] only if `point` is from the modpack's last change, so
    /// that this takes nothing else back.
    pub async fn undo_change(&self, modpack: &str, point: u32) -> Result<Option<u32>> {
        self.take_back(modpack, point, history::undo).await
    }

    /// Does the rest of a way back of `modpack` that a crash cut short. Until then
    /// it can't be changed, so whatever changes one calls this first. Not while it
    /// is played.
    pub(crate) async fn finish_going_back(&self, modpack: &str) -> Result<()> {
        // What isn't there yet was never anything else.
        let Ok(pack) = self.pack_dir(modpack) else {
            return Ok(());
        };
        if !history::is_unfinished(&pack) {
            return Ok(());
        }
        self.require_stopped(modpack)?;
        spawn_blocking(move || history::finish(&pack)).await?
    }

    /// See [`history::tidy_histories`].
    pub(crate) async fn tidy_histories(&self) -> Result<()> {
        let (mc_folder, host) = (self.get_minecraft_folder()?, self.clone());
        let is_played = move |modpack: &str| host.require_stopped(modpack).is_err();
        spawn_blocking(move || history::tidy_histories(&mc_folder, is_played)).await?
    }

    async fn take_back(
        &self,
        modpack: &str,
        point: u32,
        go: fn(&PackDir, u32) -> Result<Option<u32>>,
    ) -> Result<Option<u32>> {
        self.require_stopped(modpack)?;
        let pack = self.pack_dir(modpack)?;
        let went = spawn_blocking(move || go(&pack, point)).await?;
        match &went {
            Ok(None) => {}
            Ok(Some(_)) => self.modpack_changed(modpack).await,
            // It is as it was, but its files were moved.
            Err(_) => self.inner.content.refresh(modpack).await,
        }
        went
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::{
        account::quadrant_sync::SyncedModpack, error::ErrorCode, models::ModLoader,
        modpacks::items::PackItem, pack_dir::history::Reason,
    };

    use crate::testing::{CLOUD_PACK, Fixture, PACK, SYNCED_AT, named_mod};

    fn items(ids: &[&str]) -> Vec<PackItem> {
        ids.iter().map(|id| PackItem::of(&named_mod(id))).collect()
    }

    fn with_files(fixture: &Fixture, ids: &[&str]) {
        let mods: Vec<_> = ids.iter().map(|id| named_mod(id)).collect();
        fixture.folders.write_pack(&mods);
        for id in ids {
            let name = format!("{id}.jar");
            std::fs::write(fixture.folders.pack_file(&name), id).unwrap();
        }
    }

    async fn mods(fixture: &Fixture) -> Vec<String> {
        let pack = fixture.folders.pack(PACK).await;
        pack.mods.into_iter().map(|entry| entry.id).collect()
    }

    #[tokio::test]
    async fn going_back_is_pushed_like_an_edit_and_can_be_undone() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let (host, folders) = (&fixture.host, &fixture.folders);
        with_files(&fixture, &["a", "b", "c"]);

        let point = host.delete_mods(PACK, items(&["a", "b"])).await.unwrap();
        assert_eq!(pushes.last_mods(), ["c"]);
        let back = host.undo_change(PACK, point.unwrap()).await.unwrap();
        assert_eq!(pushes.count(), 2);
        assert_eq!(pushes.last_mods(), ["a", "b", "c"]);
        assert!(folders.pack_file("a.jar").is_file());

        let history = host.modpack_history(PACK).await.unwrap();
        let reasons: Vec<_> = history.iter().map(|change| change.reason).collect();
        assert_eq!(reasons, [Reason::WentBack, Reason::Deleted]);
        assert_eq!(history[1].changed.removed.len(), 2);
        assert!(history[1].going_back.is_empty());

        host.go_back(PACK, back.unwrap()).await.unwrap();
        assert_eq!(pushes.last_mods(), ["c"]);
        assert_eq!(mods(&fixture).await, ["c"]);
    }

    #[tokio::test]
    async fn what_a_crash_cut_short_is_finished_before_the_next_change() {
        let fixture = Fixture::new();
        fixture.accept_pushes();
        let (host, folders) = (&fixture.host, &fixture.folders);
        with_files(&fixture, &["a", "b"]);
        let point = host.delete_mods(PACK, items(&["a"])).await.unwrap();
        let note = format!(r#"{{"to":{},"link":"stays"}}"#, point.unwrap());
        let crash = || {
            let history = folders.pack_file(".quadrantHistory");
            std::fs::write(history.join("goingBack.json"), &note).unwrap();
        };
        crash();
        host.switch_mods(PACK, items(&["a", "b"]), false)
            .await
            .unwrap();
        assert!(folders.pack_file("a.jar.disabled").is_file());
        crash();
        host.tidy_histories().await.unwrap();
        assert!(folders.pack_file("b.jar").is_file());
    }

    #[tokio::test]
    async fn undo_leaves_what_was_done_since_alone() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let host = &fixture.host;
        with_files(&fixture, &["a", "b"]);

        let point = host.delete_mods(PACK, items(&["a"])).await.unwrap();
        host.switch_mods(PACK, items(&["b"]), false).await.unwrap();
        let refused = host.undo_change(PACK, point.unwrap()).await.unwrap_err();
        assert_eq!(
            ErrorCode::classify(&refused),
            Some(ErrorCode::ModpackChangedSince)
        );
        assert_eq!(mods(&fixture).await, ["b"]);
        assert_eq!(pushes.count(), 1);
    }

    #[tokio::test]
    async fn an_update_from_the_cloud_goes_back_and_the_cloud_copy_with_it() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let host = &fixture.host;
        with_files(&fixture, &["kept"]);
        let synced = SyncedModpack {
            name: PACK.to_string(),
            minecraft_version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: "[]".to_string(),
            owners: Vec::new(),
            last_synced: SYNCED_AT,
            modpack_id: CLOUD_PACK.to_string(),
        };
        let emptied = synced.to_installed(PACK).unwrap();
        host.install_synced_modpack(emptied, &synced.link())
            .await
            .unwrap();
        assert!(mods(&fixture).await.is_empty());

        let history = host.modpack_history(PACK).await.unwrap();
        assert_eq!(history[0].reason, Reason::Synced);
        host.go_back(PACK, history[0].point).await.unwrap();
        assert_eq!(mods(&fixture).await, ["kept"]);
        assert_eq!(pushes.last_mods(), ["kept"]);
        assert_eq!(pushes.last()["modpack_id"], CLOUD_PACK);
    }
}
