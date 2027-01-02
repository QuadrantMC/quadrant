//! Pushing modpacks to Quadrant Sync, by hand and after each change made here.

use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::SystemTime,
};

use quadrant_core::{
    Result,
    error::{is_cloud_sync_conflict, is_modpack_missing, is_signed_out},
    events::HostEvent,
    models::{LocalModpack, modpack_path},
    modpacks::{
        check_manifest_readable,
        edit::{record_push, set_modpack_sync_date},
        get_modpacks,
    },
    pack_dir::PackDir,
    ports::{EventSink as _, SettingsStore as _},
    settings,
};
use tokio::sync::Mutex as AsyncMutex;

use crate::{
    config_store::ConfigStore, events::Events, keyring::Account, modpacks::require_modpack,
};

/// Keeps the cloud copies of the synced modpacks up to date.
pub(crate) struct PackPushes {
    account: Arc<Account>,
    config: ConfigStore,
    events: Events,
    /// Names this process to the API, which doesn't notify it of its own pushes.
    connection_id: String,
    /// How many times a modpack was changed here since the start.
    changes: AtomicU64,
    /// Up to which of those changes each modpack's last automatic push went.
    /// Locked for the whole push, so there is only ever one.
    pushed: AsyncMutex<HashMap<String, u64>>,
    /// The modpacks whose failed push was reported and that weren't pushed since.
    reported: Mutex<HashSet<String>>,
}

impl PackPushes {
    pub(crate) fn new(
        account: Arc<Account>,
        config: ConfigStore,
        events: Events,
        connection_id: String,
    ) -> Self {
        Self {
            account,
            config,
            events,
            connection_id,
            changes: AtomicU64::new(0),
            pushed: AsyncMutex::default(),
            reported: Mutex::default(),
        }
    }

    /// Pushes a modpack, which puts one in the cloud that isn't there yet.
    pub(crate) async fn push(&self, modpack: &LocalModpack, overwrite: bool) -> Result<()> {
        modpack.ensure_manifest_readable()?;
        let mc_folder = self.config.minecraft_folder()?;
        check_manifest_readable(&mc_folder, &modpack.name)?;
        let made = made_at(&modpack_path(&mc_folder, &modpack.name));
        let submission = self
            .account
            .sync_modpack(modpack, overwrite, &self.connection_id)
            .await?;
        self.reported().remove(&modpack.name);

        let link = |name: &str| {
            record_push(
                &mc_folder,
                submission.last_synced as u64,
                name,
                submission.modpack_id.as_deref(),
                modpack,
            )
        };
        let mut linked = link(&modpack.name);
        if linked.as_ref().is_err_and(is_modpack_missing)
            && let Some(renamed) = made.and_then(|made| only_pack_made_at(&mc_folder, made))
        {
            linked = link(renamed.name());
        }
        match linked {
            // Deleted while it synced.
            Err(error) if is_modpack_missing(&error) => {}
            linked => linked?,
        }

        self.events.synced_modpacks_changed(submission.modpack_id);
        Ok(())
    }

    /// Pushes a modpack that was just changed here, if it is a synced one and
    /// `autoQuadrantSync` is on. The change is on disk by now and stands
    /// whatever happens to the push, so a failure is an event and not an error.
    /// Only a push the user asks for may put a modpack in the cloud that isn't
    /// there.
    ///
    /// A push carries the whole modpack. Changes made while one is running
    /// wait for it, and the next push then takes all of them.
    pub(crate) async fn push_change(&self, modpack_name: &str) {
        // Before the push, which may fail or not be wanted.
        if let Err(error) = self.note_change(modpack_name) {
            log::debug!("Did not note a change to \"{modpack_name}\": {error:#}");
        }
        let change = self.changes.fetch_add(1, Ordering::SeqCst) + 1;
        let mut pushed = self.pushed.lock().await;
        if pushed.get(modpack_name).is_some_and(|last| *last >= change) {
            return;
        }
        let up_to = self.changes.load(Ordering::SeqCst);
        let result = self.push_if_synced(modpack_name).await;
        pushed.insert(modpack_name.to_string(), up_to);
        match result {
            Err(error) if is_signed_out(&error) => {
                log::debug!("Did not sync \"{modpack_name}\": signed out");
            }
            Err(error) if is_modpack_missing(&error) => {
                log::debug!("Did not sync \"{modpack_name}\": renamed or deleted since");
            }
            Err(error) => {
                log::error!("Failed to sync \"{modpack_name}\": {error:#}");
                let modpack = modpack_name.to_string();
                if self.reported().insert(modpack.clone()) {
                    self.events
                        .publish(HostEvent::ModpackPushFailed { modpack });
                }
            }
            Ok(()) => {
                self.reported().remove(modpack_name);
            }
        }
    }

    fn note_change(&self, modpack_name: &str) -> Result<()> {
        PackDir::open(&self.config.minecraft_folder()?, modpack_name)?.note_change()
    }

    async fn push_if_synced(&self, modpack_name: &str) -> Result<()> {
        if !self.config.get(&settings::AUTO_QUADRANT_SYNC)? {
            return Ok(());
        }
        let synced = PackDir::open(&self.config.minecraft_folder()?, modpack_name)?
            .sync_info()
            .filter(|sync_info| sync_info.last_synced != 0);
        let Some(synced) = synced else {
            return Ok(());
        };
        let Some(modpack_id) = synced.modpack_id else {
            log::warn!("Skipped auto sync of {modpack_name}: it isn't linked to a cloud modpack");
            return Ok(());
        };
        // The API stores a push for a modpack this account can't reach as a new
        // one. The link stays, since it may belong to another account.
        if self
            .account
            .get_synced_modpacks(false, Some(&modpack_id))
            .await?
            .is_empty()
        {
            log::warn!("Skipped auto sync of {modpack_name}: this account has no such modpack");
            return Ok(());
        }
        let modpack = require_modpack(&self.config, modpack_name).await?;

        match self.push(&modpack, false).await {
            // The refresh lets the user see the newer cloud copy and choose.
            Err(error) if is_cloud_sync_conflict(&error) => {
                log::warn!("Skipped auto sync of {modpack_name}: the cloud copy is newer");
                self.events.synced_modpacks_changed(Some(modpack_id));
                Ok(())
            }
            result => result,
        }
    }

    /// Deletes a modpack from the cloud and leaves the copy here.
    pub(crate) async fn delete(&self, modpack_id: &str) -> Result<()> {
        self.account.delete_synced_modpack(modpack_id).await?;
        if let Err(error) = self.unlink(modpack_id).await {
            log::error!("Failed to unlink the deleted modpack {modpack_id}: {error:#}");
        }
        Ok(())
    }

    /// Makes the local copy of a deleted cloud modpack an unsynced one. The
    /// API stores a push for a modpack it doesn't have as a new one, so the
    /// next automatic push would bring the deleted copy back.
    async fn unlink(&self, modpack_id: &str) -> Result<()> {
        let mc_folder = self.config.minecraft_folder()?;
        for modpack in get_modpacks(&mc_folder, false).await? {
            if modpack.modpack_id.as_deref() == Some(modpack_id) {
                set_modpack_sync_date(&mc_folder, 0, &modpack.name, None)?;
            }
        }
        Ok(())
    }

    fn reported(&self) -> MutexGuard<'_, HashSet<String>> {
        self.reported.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// When a folder was made. A rename doesn't change it, and nothing else tells
/// which modpack was pushed while none is linked to the cloud pack it became.
fn made_at(folder: &Path) -> Option<SystemTime> {
    fs::metadata(folder).ok()?.created().ok()
}

fn only_pack_made_at(mc_folder: &Path, made: SystemTime) -> Option<PackDir> {
    let mut packs = PackDir::all(mc_folder).ok()?;
    packs.retain(|pack| made_at(&pack.path()) == Some(made));
    // On a file system that gives every folder one time it tells nothing.
    if packs.len() > 1 {
        return None;
    }
    packs.pop()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{
        CLOUD_PACK, Fixture, Folders, PACK, SYNCED_AT, jar, lists_the_cloud_pack_again, named_mod,
    };
    use httpmock::Method::{DELETE, GET, POST, PUT};
    use quadrant_core::{
        account::mod_uploads::UploadOutcome,
        fs::sha512_hex,
        install::{FileChoice, ProjectRef},
        models::{ModLoader, ModType},
        modpacks::export::Extras,
        providers::Provider,
    };
    use serde_json::json;
    use std::time::Duration;
    use tokio::sync::broadcast;

    #[tokio::test]
    async fn installing_a_mod_pushes_the_synced_pack() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();

        fixture.install_file("picked", ModType::Mod).await;
        assert_eq!(pushes.last_mods(), ["kept", "picked"]);

        let file = fixture.cached_file("latest").await;
        fixture.server.mock(|when, then| {
            when.method(GET).path("/v2/project/latest/version");
            then.status(200).json_body(json!([{
                "id": "newest",
                "project_id": "latest",
                "date_published": "2026-01-01T00:00:00Z",
                "files": [{
                    "hashes": {
                        "sha1": file.sha1,
                        "sha512": sha512_hex(b"jar of latest"),
                    },
                    "url": file.download_url,
                    "filename": file.file_name,
                    "primary": true,
                    "size": file.size,
                }],
            }]));
        });
        fixture
            .host
            .install(
                &ProjectRef {
                    provider: Provider::Modrinth,
                    id: "latest".to_string(),
                },
                FileChoice::Newest {
                    minecraft: "1.21.1".to_string(),
                    loader: ModLoader::Fabric,
                    record: None,
                },
                ModType::Mod,
                Some(PACK),
                None,
            )
            .await
            .unwrap();

        assert_eq!(pushes.last_mods(), ["kept", "latest", "picked"]);
        assert_eq!(pushes.count(), 2);
        assert_eq!(*pushes.refused.lock().unwrap(), 0);
    }

    #[tokio::test]
    async fn every_other_change_to_a_synced_pack_is_pushed_too() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let host = &fixture.host;

        host.register_mod(named_mod("identified"), PACK.to_string())
            .await
            .unwrap();
        assert_eq!(pushes.last_mods(), ["identified", "kept"]);

        host.delete_mod(PACK.to_string(), "kept".to_string())
            .await
            .unwrap();
        assert_eq!(pushes.last_mods(), ["identified"]);

        host.update_modpack(PACK.to_string(), Some("renamed".to_string()), None, None)
            .await
            .unwrap();
        assert_eq!(pushes.last()["name"], "renamed");
        assert_eq!(pushes.count(), 3);
        assert_eq!(
            fixture.folders.pack("renamed").await.last_synced,
            (SYNCED_AT + 180) * 1000
        );
    }

    #[tokio::test]
    async fn an_uploaded_file_pushes_the_synced_pack_once_it_is_in_it() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let jar = jar();
        let sha512 = sha512_hex(&jar);
        let download_url = fixture
            .server
            .url(format!("/quadrant/uploads/files/{sha512}/mine.jar"));
        fs::write(fixture.folders.pack_file("mine.jar"), &jar).unwrap();
        let mock_limits = |file_count: u32| {
            fixture.server.mock(|when, then| {
                when.method(GET).path("/quadrant/uploads");
                then.status(200).json_body(json!({
                    "can_upload": true,
                    "limits": {
                        "max_file_size": 1000,
                        "max_file_count": 1,
                        "max_total_size": 1000,
                    },
                    "usage": { "file_count": file_count, "total_size": 0 },
                    "files": [],
                }));
            })
        };
        let mut full = mock_limits(1);
        fixture.server.mock(|when, then| {
            when.method(GET)
                .path(format!("/quadrant/uploads/lookup/{sha512}"));
            then.status(404).body("File not found");
        });
        let upload = || {
            fixture
                .host
                .upload_unknown_mod(PACK.to_string(), "mine.jar".to_string(), false)
        };

        let refused = upload().await.unwrap();
        assert!(
            matches!(refused, UploadOutcome::Refused { .. }),
            "{refused:?}"
        );
        assert_eq!(pushes.count(), 0);

        full.delete();
        mock_limits(0);
        fixture.server.mock(|when, then| {
            when.method(PUT).path(format!("/quadrant/uploads/{sha512}"));
            then.status(201).json_body(json!({
                "id": "upload-1",
                "sha512": sha512,
                "size": jar.len(),
                "file_name": "mine.jar",
                "created_at": "2026-12-18T00:00:00Z",
                "download_url": download_url,
            }));
        });
        let uploaded = upload().await.unwrap();
        assert!(
            matches!(uploaded, UploadOutcome::Uploaded { .. }),
            "{uploaded:?}"
        );
        let mut expected = [sha512, "kept".to_string()];
        expected.sort();
        assert_eq!(pushes.last_mods(), expected);
    }

    #[tokio::test]
    async fn a_change_is_pushed_only_for_a_synced_pack_with_auto_sync_on() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let host = &fixture.host;

        host.set_config_value("autoQuadrantSync", json!(false))
            .unwrap();
        fixture.install_file("quiet", ModType::Mod).await;

        host.set_config_value("autoQuadrantSync", json!(true))
            .unwrap();
        fs::remove_file(fixture.folders.pack_file("quadrantSync.json")).unwrap();
        fixture.install_file("local", ModType::Mod).await;

        assert_eq!(pushes.count(), 0);
    }

    #[tokio::test]
    async fn a_new_resource_pack_is_pushed_like_a_mod() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let kept = pushes.count();
        fixture
            .install_file("faithful", ModType::ResourcePack)
            .await;
        assert_eq!(pushes.count(), kept + 1);
        assert!(pushes.last_mods().contains(&"faithful".to_string()));
    }

    /// The API stores a push for a modpack it no longer has as a new one, so a
    /// link left behind would bring the deleted copy back.
    #[tokio::test]
    async fn a_pack_deleted_from_the_cloud_is_not_pushed_there_again() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        fixture.server.mock(|when, then| {
            when.method(DELETE)
                .path("/quadrant/sync/delete")
                .json_body(json!({ "modpack_id": CLOUD_PACK }));
            then.status(200);
        });

        fixture
            .host
            .delete_synced_modpack(CLOUD_PACK.to_string())
            .await
            .unwrap();
        fixture.install_file("later", ModType::Mod).await;

        assert_eq!(pushes.count(), 0);
        let pack = fixture.folders.pack(PACK).await;
        assert_eq!((pack.last_synced, pack.modpack_id), (0, None));
    }

    /// The API stores a push for a modpack this account can't reach as a new one.
    /// That is what it gets once the pack was deleted on another machine, the
    /// user was removed from it, or another account signed in here.
    #[tokio::test]
    async fn an_automatic_push_never_creates_a_cloud_pack() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let link = || async {
            let pack = fixture.folders.pack(PACK).await;
            (pack.last_synced, pack.modpack_id)
        };
        let linked = (SYNCED_AT * 1000, Some(CLOUD_PACK.to_string()));

        *fixture.cloud.lock().unwrap() = Some(vec!["someone-elses"]);
        fixture.install_file("out-of-reach", ModType::Mod).await;
        assert_eq!((pushes.count(), link().await), (0, linked.clone()));

        *fixture.cloud.lock().unwrap() = None;
        fixture.install_file("offline", ModType::Mod).await;
        assert_eq!((pushes.count(), link().await), (0, linked));

        // Back in reach, so the link still works.
        *fixture.cloud.lock().unwrap() = Some(vec![CLOUD_PACK]);
        fixture.install_file("back", ModType::Mod).await;
        assert_eq!(
            pushes.last_mods(),
            ["back", "kept", "offline", "out-of-reach"]
        );
    }

    /// A modpack synced by an old version has no cloud id, and the API would match
    /// it by name or store it as a new one.
    #[tokio::test]
    async fn a_synced_pack_without_a_cloud_id_is_only_pushed_by_hand() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        fixture.folders.link(None);

        fixture.install_file("later", ModType::Mod).await;
        assert_eq!(pushes.count(), 0);

        let pack = fixture.folders.pack(PACK).await;
        fixture.host.sync_modpack(pack, false).await.unwrap();
        let pack = fixture.folders.pack(PACK).await;
        assert_eq!(pack.modpack_id.as_deref(), Some("created"));
    }

    /// The change is on disk by then, so reporting it as failed would be wrong.
    #[tokio::test]
    async fn a_change_stands_when_its_push_fails() {
        let fixture = Fixture::new();
        let mut events = fixture.host.subscribe_events();

        let mut newer = fixture.server.mock(|when, then| {
            when.method(POST).path("/quadrant/sync/submit");
            then.status(409).body("Cloud sync is newer");
        });
        fixture.install_file("conflicting", ModType::Mod).await;
        newer.assert();
        assert!(lists_the_cloud_pack_again(&mut events));
        newer.delete();

        let broken = fixture.server.mock(|when, then| {
            when.method(POST).path("/quadrant/sync/submit");
            then.status(500).body("down");
        });
        fixture
            .host
            .delete_mod(PACK.to_string(), "kept".to_string())
            .await
            .unwrap();
        broken.assert();

        fixture.folders.delete_tokens();
        fixture
            .host
            .register_mod(named_mod("signed-out"), PACK.to_string())
            .await
            .unwrap();
        broken.assert();

        let pack = fixture.folders.pack(PACK).await;
        let ids: Vec<_> = pack.mods.iter().map(|installed| &installed.id).collect();
        assert_eq!(ids, ["conflicting", "signed-out"]);
        // The user is told of the server's failure alone.
        assert_eq!(failed_pushes(&mut events), [PACK]);
    }

    #[tokio::test]
    async fn a_failing_push_is_reported_once_until_a_push_goes_through() {
        let fixture = Fixture::new();
        let mut events = fixture.host.subscribe_events();
        let change = async |id: &str| {
            let added = named_mod(id);
            fixture.host.register_mod(added, PACK.to_string()).await
        };
        let pushes = fixture.accept_pushes();
        let away = || fixture.cloud.lock().unwrap().take();
        let reachable = away();

        change("first").await.unwrap();
        change("second").await.unwrap();
        assert_eq!(failed_pushes(&mut events), [PACK]);

        let by_hand = fixture.folders.pack(PACK).await;
        fixture.host.sync_modpack(by_hand, false).await.unwrap();
        change("third").await.unwrap();
        assert_eq!(failed_pushes(&mut events), [PACK]);

        *fixture.cloud.lock().unwrap() = reachable;
        change("fourth").await.unwrap();
        assert_eq!(
            pushes.last_mods(),
            ["first", "fourth", "kept", "second", "third"]
        );
        away();
        change("fifth").await.unwrap();
        assert_eq!(failed_pushes(&mut events), [PACK]);
    }

    #[tokio::test]
    async fn changes_made_at_once_are_pushed_together_and_without_a_conflict() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();

        let ids = ["a", "b", "c", "d", "e"];
        let changes = ids.map(|id| fixture.host.register_mod(named_mod(id), PACK.to_string()));
        for change in futures::future::join_all(changes).await {
            change.unwrap();
        }

        assert_eq!(pushes.last_mods(), ["a", "b", "c", "d", "e", "kept"]);
        assert_eq!(*pushes.refused.lock().unwrap(), 0);
        assert!(pushes.count() < ids.len(), "{}", pushes.count());
    }

    #[tokio::test]
    async fn a_pack_renamed_during_its_push_keeps_the_new_sync_time() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let host = &fixture.host;

        let rename_once_pushed = async {
            while pushes.count() == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            assert_eq!(
                fixture.folders.pack(PACK).await.last_synced,
                SYNCED_AT * 1000
            );
            host.update_modpack(PACK.to_string(), Some("renamed".to_string()), None, None)
                .await
        };
        let (registered, renamed) = tokio::join!(
            host.register_mod(named_mod("added"), PACK.to_string()),
            rename_once_pushed,
        );

        registered.unwrap();
        renamed.unwrap();
        assert_eq!(*pushes.refused.lock().unwrap(), 0);
        assert_eq!(pushes.accepted.lock().unwrap()[0]["name"], PACK);
        assert_eq!(pushes.last()["name"], "renamed");
        let pack = fixture.folders.pack("renamed").await;
        assert_eq!(pack.last_synced, (SYNCED_AT + 120) * 1000);
    }

    /// Without the link the next push by hand would make a second cloud pack.
    #[tokio::test]
    async fn a_pack_renamed_during_its_first_push_is_linked_to_its_cloud_pack() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        fixture.folders.link(None);
        // Some file systems' clocks move on only every few milliseconds.
        tokio::time::sleep(Duration::from_millis(50)).await;
        fs::create_dir(fixture.folders.pack_file("../another")).unwrap();
        let pack = fixture.folders.pack(PACK).await;
        let rename_once_pushed = async {
            while pushes.count() == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            let renamed = Some("renamed".to_string());
            fixture
                .host
                .update_modpack(PACK.to_string(), renamed, None, None)
                .await
        };

        let (pushed, renamed) =
            tokio::join!(fixture.host.sync_modpack(pack, false), rename_once_pushed);

        pushed.unwrap();
        renamed.unwrap();
        let link = async |name: &str| {
            let pack = fixture.folders.pack(name).await;
            (pack.last_synced, pack.modpack_id)
        };
        let created = Some("created".to_string());
        assert_eq!(link("renamed").await, ((SYNCED_AT + 60) * 1000, created));
        assert_eq!(link("another").await, (0, None));
    }

    /// The modpacks whose failed push was reported so far.
    fn failed_pushes(events: &mut broadcast::Receiver<HostEvent>) -> Vec<String> {
        std::iter::from_fn(|| events.try_recv().ok())
            .filter_map(|event| match event {
                HostEvent::ModpackPushFailed { modpack } => Some(modpack),
                _ => None,
            })
            .collect()
    }

    /// The listing the renderer sends can predate the damage, so the push
    /// checks the file itself, before it needs an account.
    #[tokio::test]
    async fn a_pack_with_an_unreadable_manifest_is_never_pushed() {
        let folders = Folders::new();
        let host = folders.host();
        let before = folders.pack(PACK).await;
        fs::write(folders.pack_file("modConfigV2.json"), "{not json").unwrap();
        let listed = folders.pack(PACK).await;

        for (modpack, overwrite) in [(before, false), (listed, true)] {
            let error = host.sync_modpack(modpack, overwrite).await.unwrap_err();
            assert!(error.to_string().contains("can't read"), "{error}");
        }
        let shared = host.share_modpack_with(PACK, Extras::default()).await;
        assert!(shared.is_err());
    }

    #[tokio::test]
    async fn a_pack_deleted_during_its_push_stays_deleted() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        let pack = fixture.folders.pack(PACK).await;
        let deleted_once_pushed = async {
            while pushes.count() == 0 {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            fixture.host.delete_modpack(PACK.to_string()).await
        };

        let (pushed, deleted) =
            tokio::join!(fixture.host.sync_modpack(pack, false), deleted_once_pushed);

        pushed.unwrap();
        deleted.unwrap();
        assert!(!fixture.folders.pack_file("").exists());
    }
}
