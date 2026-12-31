//! Installing what was pushed to a synced modpack from somewhere else, as the
//! notifications about it arrive.

use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use anyhow::anyhow;
use quadrant_core::{
    Result,
    account::{
        notice::{Body, Notice},
        quadrant_sync::SyncedModpack,
    },
    events::{HostEvent, ModpackSyncWarning},
    install::modpack::{CloudInstall, update_synced_modpack},
    models::{InstalledMod, LocalModpack, ModSource, Notification},
    modpacks::{get_modpacks, review::review_incoming_mods},
    ports::{EventSink as _, SettingsStore as _},
    settings,
};

use crate::{
    config_store::ConfigStore, content::InstalledContent, events::Events, keyring::Account,
    pack_pushes::PackPushes,
};

/// How long after an update failed it is tried again. Each failure doubles it.
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
const LONGEST_RETRY: Duration = Duration::from_secs(4 * 60 * 60);

/// The last update of a modpack, which failed.
struct Failed {
    update: Notification,
    wait: Duration,
    retry_at: Instant,
}

/// Keeps the synced modpacks here up to date with their cloud copies.
pub(crate) struct PackUpdates {
    account: Arc<Account>,
    config: ConfigStore,
    events: Events,
    pushes: Arc<PackPushes>,
    content: InstalledContent,
    /// The versions of the notifications carried out, since the history can
    /// bring one again.
    done: Mutex<HashSet<(String, String)>>,
    /// By modpack, as only its last update matters.
    failed: Mutex<HashMap<String, Failed>>,
}

impl PackUpdates {
    pub(crate) fn new(
        account: Arc<Account>,
        config: ConfigStore,
        events: Events,
        pushes: Arc<PackPushes>,
        content: InstalledContent,
    ) -> Self {
        Self {
            account,
            config,
            events,
            pushes,
            content,
            done: Mutex::default(),
            failed: Mutex::default(),
        }
    }

    /// The notifications of `history` still to carry out, which is only the
    /// last one for each modpack. The history runs from old to new.
    pub(crate) fn pending(&self, history: &[Notification]) -> Vec<Notification> {
        let done = self.done();
        let mut pending: Vec<&Notification> = Vec::new();
        for notification in history.iter().filter(|it| is_update(it)) {
            if !done.contains(&notification.version()) {
                let modpack = modpack_key(notification);
                pending.retain(|earlier| modpack_key(earlier) != modpack);
                pending.push(notification);
            }
        }
        pending.into_iter().cloned().collect()
    }

    /// Updates the modpack a notification is about, if it is linked here and
    /// `autoQuadrantSync` is on. One that fails is left to [`Self::retry`].
    pub(crate) async fn carry_out(&self, notification: &Notification) {
        let applied = self.update_linked_pack(notification).await;
        // The cloud copy is newer whatever became of the update here, and the
        // list of cloud packs is where the user can install it.
        self.events
            .synced_modpacks_changed(notification.resource_id.clone());
        match applied {
            Ok(()) => {
                self.done().insert(notification.version());
                self.failed().remove(modpack_key(notification));
            }
            Err(error) => {
                log::warn!("Failed to process a modpack sync notification: {error:#}");
                self.remember_failure(notification);
            }
        }
    }

    /// Carries out again the failed updates whose time has come.
    pub(crate) async fn retry(&self, now: Instant) {
        let due: Vec<Notification> = self
            .failed()
            .values()
            .filter(|failed| failed.retry_at <= now)
            .map(|failed| failed.update.clone())
            .collect();
        for update in due {
            self.carry_out(&update).await;
        }
    }

    /// Whether an update failed and didn't succeed since.
    pub(crate) fn has_failed(&self) -> bool {
        !self.failed().is_empty()
    }

    fn remember_failure(&self, update: &Notification) {
        let mut failed = self.failed();
        let wait = match failed.get(modpack_key(update)) {
            Some(before) if before.update.version() == update.version() => {
                (before.wait * 2).min(LONGEST_RETRY)
            }
            _ => RETRY_AFTER,
        };
        let failure = Failed {
            update: update.clone(),
            wait,
            retry_at: Instant::now() + wait,
        };
        failed.insert(modpack_key(update).to_string(), failure);
    }

    /// Forgets what was carried out, for the next account.
    pub(crate) fn reset(&self) {
        self.done().clear();
        self.failed().clear();
    }

    fn failed(&self) -> MutexGuard<'_, HashMap<String, Failed>> {
        self.failed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn done(&self) -> MutexGuard<'_, HashSet<(String, String)>> {
        self.done.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn update_linked_pack(&self, notification: &Notification) -> Result<()> {
        let synced = self.announced_pack(notification).await?;
        if self.config.get(&settings::AUTO_QUADRANT_SYNC)?
            && let Some(local) = self.linked_pack(&synced.modpack_id).await?
        {
            self.update(&local, &synced).await?;
        }
        Ok(())
    }

    async fn announced_pack(&self, notification: &Notification) -> Result<SyncedModpack> {
        if let Body::ModpackUpdate {
            modpack: Some(modpack),
            ..
        } = Notice::from(notification).body
        {
            return Ok(*modpack);
        }

        let resource_id = notification
            .resource_id
            .as_deref()
            .ok_or_else(|| anyhow!("modpack sync notification missing resource_id"))?;
        self.account
            .get_synced_modpacks(false, Some(resource_id))
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| anyhow!("modpack sync fallback fetch returned no modpack"))
    }

    /// Only a local pack recording the synced pack's id takes its updates
    /// unasked. A pack that merely shares its name may be a different one.
    async fn linked_pack(&self, modpack_id: &str) -> Result<Option<LocalModpack>> {
        Ok(get_modpacks(&self.config.minecraft_folder()?, true)
            .await?
            .into_iter()
            .find(|modpack| modpack.modpack_id.as_deref() == Some(modpack_id)))
    }

    async fn update(&self, local: &LocalModpack, synced: &SyncedModpack) -> Result<()> {
        let link = synced.link();
        if link.synced_at.timestamp() <= local.last_synced / 1000 {
            return Ok(());
        }

        local.ensure_manifest_readable()?;
        let remote = synced.to_installed(&local.name)?;
        // Whoever can push to a pack decides which files its members run, so
        // a link to an arbitrary host, or a file someone else uploaded, waits
        // for the user to apply it.
        let own_uploads = if remote
            .mods
            .iter()
            .any(|mod_| mod_.source == ModSource::Quadrant)
        {
            self.account.own_upload_hashes().await
        } else {
            Default::default()
        };
        let review = review_incoming_mods(&local.mods, &remote.mods, &own_uploads);
        let warning = |applied| {
            let names = |mods: &[InstalledMod]| {
                mods.iter()
                    .map(|mod_| mod_.display_name().to_string())
                    .collect()
            };
            HostEvent::ModpackSyncWarning(ModpackSyncWarning {
                modpack_id: synced.modpack_id.clone(),
                name: local.name.clone(),
                applied,
                online_mods: names(&review.online),
                unverified_mods: names(&review.unverified),
                uploaded_mods: names(&review.uploaded_by_others),
            })
        };
        if !review.online.is_empty() || !review.uploaded_by_others.is_empty() {
            log::warn!(
                "Held back a synced update of \"{}\": it adds or changes Online or uploaded mods",
                local.name
            );
            self.events.publish(warning(false));
            return Ok(());
        }

        let updated = update_synced_modpack(
            &self.config.minecraft_folder()?,
            remote,
            &link,
            &self.config,
            &self.events,
        )
        .await?;
        self.content.refresh(&local.name).await;
        if updated == CloudInstall::Mended {
            self.pushes.push_change(&local.name).await;
        }
        if updated == CloudInstall::HeldBack {
            log::warn!(
                "Held back a synced update of \"{}\": it was changed here and that isn't synced",
                local.name
            );
            self.events.publish(warning(false));
        } else if !review.unverified.is_empty() {
            self.events.publish(warning(true));
        }
        Ok(())
    }
}

/// Whether a notification says that a cloud modpack has a new version.
pub(crate) fn is_update(notification: &Notification) -> bool {
    notification.notification_type.as_deref() == Some("modpack_sync")
}

fn modpack_key(notification: &Notification) -> &str {
    notification
        .resource_id
        .as_deref()
        .unwrap_or(&notification.notification_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{
        CLOUD_PACK, Fixture, Folders, PACK, SYNCED_AT, lists_the_cloud_pack_again, named_mod,
        next_event, update_notification,
    };
    use quadrant_core::models::ModLoader;
    use serde_json::json;
    use std::fs;

    /// The synced modpack is linked here, and nobody is signed in.
    fn synced_folders(mods: &[InstalledMod]) -> Folders {
        let folders = Folders::new();
        folders.set(&settings::AUTO_QUADRANT_SYNC, true);
        folders.write_pack(mods);
        folders.link(Some(CLOUD_PACK));
        folders
    }

    fn updates(folders: &Folders) -> PackUpdates {
        let account = Arc::new(folders.account());
        let (config, events) = (folders.config.clone(), Events::new());
        let connection = "connection".to_string();
        let pushes = PackPushes::new(account.clone(), config.clone(), events.clone(), connection);
        PackUpdates::new(account, config, events, Arc::new(pushes), folders.content())
    }

    fn pushed_elsewhere(mods: &[InstalledMod]) -> SyncedModpack {
        SyncedModpack {
            name: PACK.to_string(),
            minecraft_version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: serde_json::to_string(mods).unwrap(),
            owners: Vec::new(),
            last_synced: SYNCED_AT + 100,
            modpack_id: CLOUD_PACK.to_string(),
        }
    }

    #[tokio::test]
    async fn an_update_with_online_mods_waits_for_the_user() {
        let kept = named_mod("kept");
        let folders = synced_folders(std::slice::from_ref(&kept));
        let updates = updates(&folders);
        let mut events = updates.events.subscribe();
        let planted = InstalledMod {
            name: "Sodium".to_string(),
            ..InstalledMod::minimal(
                "sodium".to_string(),
                ModSource::Online,
                "https://evil.example/sodium.jar".to_string(),
            )
        };

        let update = update_notification("update", &pushed_elsewhere(&[kept, planted]));
        updates.carry_out(&update).await;

        assert_eq!(
            events.recv().await.unwrap(),
            HostEvent::ModpackSyncWarning(ModpackSyncWarning {
                modpack_id: CLOUD_PACK.to_string(),
                name: PACK.to_string(),
                applied: false,
                online_mods: vec!["Sodium".to_string()],
                unverified_mods: vec!["Sodium".to_string()],
                uploaded_mods: Vec::new(),
            })
        );
        assert!(lists_the_cloud_pack_again(&mut events));
        assert_unchanged(&folders).await;
    }

    #[tokio::test]
    async fn an_update_with_someone_elses_upload_waits_for_the_user() {
        let kept = named_mod("kept");
        let folders = synced_folders(std::slice::from_ref(&kept));
        let updates = updates(&folders);
        let mut events = updates.events.subscribe();
        // Signed out, so no upload counts as this account's own.
        let uploaded = InstalledMod {
            name: "Shared.jar".to_string(),
            sha512: Some("abc".to_string()),
            ..InstalledMod::minimal(
                "abc".to_string(),
                ModSource::Quadrant,
                "https://api.usequadrant.dev/api/v3/quadrant/uploads/files/abc/Shared.jar"
                    .to_string(),
            )
        };

        let update = update_notification("update", &pushed_elsewhere(&[kept, uploaded]));
        updates.carry_out(&update).await;

        let HostEvent::ModpackSyncWarning(warning) = events.recv().await.unwrap() else {
            panic!("no warning");
        };
        assert!(!warning.applied);
        assert_eq!(warning.uploaded_mods, ["Shared.jar"]);
        assert_unchanged(&folders).await;
    }

    #[tokio::test]
    async fn an_update_that_cant_be_read_changes_nothing_and_stays_pending() {
        let folders = synced_folders(&[named_mod("kept")]);
        fs::write(folders.pack_file("kept.jar"), b"jar").unwrap();
        let updates = updates(&folders);
        let mut from_a_newer_quadrant = pushed_elsewhere(&[]);
        from_a_newer_quadrant.mods =
            r#"[{"id":"new","source":"ModSource.future","downloadUrl":"https://x/new.jar"}]"#
                .to_string();

        let error = updates
            .update(&folders.pack(PACK).await, &from_a_newer_quadrant)
            .await
            .unwrap_err();
        assert_eq!(
            crate::user_facing(error).to_string(),
            "errorUnreadableCloudModpack"
        );

        let update = update_notification("update", &from_a_newer_quadrant);
        updates.carry_out(&update).await;
        assert!(folders.pack_file("kept.jar").exists());
        assert_unchanged(&folders).await;
        assert_eq!(updates.pending(std::slice::from_ref(&update)), [update]);
    }

    /// The history can still bring one from before the last push made here.
    #[tokio::test]
    async fn an_update_older_than_the_pack_here_is_ignored() {
        let folders = synced_folders(&[named_mod("kept")]);
        let mut older = pushed_elsewhere(&[]);
        older.last_synced = SYNCED_AT - 100;

        let update = update_notification("update", &older);
        updates(&folders).carry_out(&update).await;

        assert_unchanged(&folders).await;
    }

    /// Also when the last sync was by a version that didn't record what it synced.
    #[tokio::test]
    async fn an_update_waits_for_the_user_when_a_change_here_was_never_pushed() {
        for linked_by_an_old_version in [false, true] {
            let fixture = Fixture::new();
            let folders = &fixture.folders;
            if linked_by_an_old_version {
                let link = json!({ "last_synced": SYNCED_AT, "modpack_id": CLOUD_PACK });
                fs::write(folders.pack_file("quadrantSync.json"), link.to_string()).unwrap();
            }
            // The cloud is out of reach, so the push fails.
            *fixture.cloud.lock().unwrap() = None;
            fixture
                .host
                .register_mod(named_mod("mine"), PACK.to_string())
                .await
                .unwrap();
            let updates = updates(folders);
            let mut events = updates.events.subscribe();

            let update = update_notification("update", &pushed_elsewhere(&[named_mod("kept")]));
            updates.carry_out(&update).await;

            let HostEvent::ModpackSyncWarning(warning) = events.recv().await.unwrap() else {
                panic!("no warning");
            };
            assert!(!warning.applied);
            let pack = folders.pack(PACK).await;
            assert_eq!(pack.last_synced, SYNCED_AT * 1000);
            assert!(pack.mods.iter().any(|installed| installed.id == "mine"));
        }
    }

    #[tokio::test]
    async fn a_failed_update_is_tried_again_later_and_later_until_it_succeeds() {
        let folders = synced_folders(&[]);
        let updates = updates(&folders);
        let added = named_mod("added");
        let update = update_notification("update", &pushed_elsewhere(std::slice::from_ref(&added)));
        // The pack can't be updated while its manifest can't be read.
        let manifest = folders.pack_file("modConfigV2.json");
        let readable = fs::read(&manifest).unwrap();
        fs::write(&manifest, "{").unwrap();
        updates.carry_out(&update).await;
        assert!(updates.has_failed());

        let start = Instant::now();
        updates.retry(start).await;
        assert_eq!(updates.failed()[CLOUD_PACK].wait, RETRY_AFTER, "too early");
        updates.retry(start + RETRY_AFTER).await;
        assert_eq!(updates.failed()[CLOUD_PACK].wait, RETRY_AFTER * 2);

        // The file is already there under the same download, so nothing is fetched.
        fs::write(&manifest, readable).unwrap();
        folders.write_pack(std::slice::from_ref(&added));
        folders.link(Some(CLOUD_PACK));
        fs::write(folders.pack_file("added.jar"), b"jar").unwrap();
        updates.retry(Instant::now() + RETRY_AFTER * 2).await;
        assert!(!updates.has_failed());
        assert_eq!(
            folders.pack(PACK).await.last_synced,
            (SYNCED_AT + 100) * 1000
        );
        assert!(updates.pending(&[update]).is_empty());
    }

    /// The mod is here from both providers, so neither download fetches it.
    #[tokio::test]
    async fn a_cloud_copy_that_lists_a_mod_twice_is_mended_here_and_there() {
        for asked in [false, true] {
            let fixture = Fixture::new();
            let pushes = fixture.accept_pushes();
            let folders = &fixture.folders;
            let modrinth = named_mod("mouse");
            let curseforge = InstalledMod::minimal(
                "60089".to_string(),
                ModSource::CurseForge,
                "https://edge.forgecdn.net/files/1/2/mouse.jar".to_string(),
            );
            folders.write_pack(&[modrinth.clone(), curseforge.clone()]);
            folders.link(Some(CLOUD_PACK));
            fs::write(folders.pack_file("mouse.jar"), b"jar").unwrap();
            let synced = pushed_elsewhere(&[curseforge, modrinth]);

            if asked {
                let modpack = synced.to_installed(PACK).unwrap();
                let link = synced.link();
                let installed = fixture.host.install_synced_modpack(modpack, &link);
                installed.await.unwrap();
            } else {
                let update = update_notification("update", &synced);
                updates(folders).carry_out(&update).await;
            }

            let pack = folders.pack(PACK).await;
            let ids: Vec<_> = pack.mods.iter().map(|installed| &installed.id).collect();
            assert_eq!(ids, ["mouse"], "Modrinth is preferred");
            assert_eq!(pushes.last_mods(), ["mouse"]);
            assert_eq!(pushes.count(), 1);
        }
    }

    async fn assert_unchanged(folders: &Folders) {
        let pack = folders.pack(PACK).await;
        assert_eq!(pack.last_synced, SYNCED_AT * 1000);
        let ids: Vec<_> = pack.mods.iter().map(|installed| &installed.id).collect();
        assert_eq!(ids, ["kept"]);
    }

    #[tokio::test]
    async fn an_update_with_unhashed_mods_is_applied_with_a_warning() {
        let folders = synced_folders(&[]);
        let updates = updates(&folders);
        let mut events = updates.events.subscribe();
        // The file is already in the pack under the same download, so the
        // install needs no network. The listing predates the entry, so the
        // review sees it as new.
        let listed = folders.pack(PACK).await;
        let added = named_mod("added");
        folders.write_pack(std::slice::from_ref(&added));
        folders.link(Some(CLOUD_PACK));
        fs::write(folders.pack_file("added.jar"), b"jar").unwrap();

        updates
            .update(&listed, &pushed_elsewhere(&[added]))
            .await
            .unwrap();

        let warning = next_event(&mut events, |event| {
            matches!(event, HostEvent::ModpackSyncWarning(_))
        });
        assert_eq!(
            warning.await,
            HostEvent::ModpackSyncWarning(ModpackSyncWarning {
                modpack_id: CLOUD_PACK.to_string(),
                name: PACK.to_string(),
                applied: true,
                online_mods: Vec::new(),
                unverified_mods: vec!["added".to_string()],
                uploaded_mods: Vec::new(),
            })
        );
        let updated = folders.pack(PACK).await;
        assert_eq!(updated.last_synced, (SYNCED_AT + 100) * 1000);
        assert!(updated.mods[0].sha512.is_some());
    }

    #[tokio::test]
    async fn updates_reach_only_the_pack_recording_the_synced_id() {
        let folders = synced_folders(&[]);
        let updates = updates(&folders);
        assert!(updates.linked_pack(CLOUD_PACK).await.unwrap().is_some());

        // Synced once under the same name, but recording no id.
        folders.link(None);
        assert!(updates.linked_pack(CLOUD_PACK).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_update_from_the_cloud_is_not_pushed_back() {
        let fixture = Fixture::new();
        let pushes = fixture.accept_pushes();
        // Already in the pack under the same download, so nothing is fetched.
        let added = named_mod("added");
        fixture
            .folders
            .write_pack(&[named_mod("kept"), added.clone()]);
        fixture.folders.link(Some(CLOUD_PACK));
        fs::write(fixture.folders.pack_file("added.jar"), b"jar").unwrap();
        let update = update_notification("update", &pushed_elsewhere(&[added]));
        fixture.serve_history("access", &update);

        let mut events = fixture.host.subscribe_events();
        fixture.host.start_background_workers().await.unwrap();
        next_event(&mut events, |event| {
            matches!(event, HostEvent::SyncedModpacksChanged { .. })
        })
        .await;

        let updated = fixture.folders.pack(PACK).await;
        assert_eq!(updated.last_synced, (SYNCED_AT + 100) * 1000);
        assert_eq!(updated.mods.len(), 1);
        assert_eq!(pushes.count(), 0);
    }

    #[tokio::test]
    async fn only_the_last_update_of_each_pack_is_carried_out_and_only_once() {
        let folders = Folders::new();
        let updates = updates(&folders);
        let announce = |minute: u32, modpack_id: &str| {
            let mut pack = pushed_elsewhere(&[]);
            pack.modpack_id = modpack_id.to_string();
            Notification {
                created_at: format!("2026-12-01T00:{minute:02}:00Z"),
                ..update_notification(modpack_id, &pack)
            }
        };
        let history = [announce(1, "a"), announce(2, "b"), announce(3, "a")];
        let [_, other, last] = history.clone();
        let both = [other.clone(), last.clone()];
        assert_eq!(updates.pending(&history), both);

        updates.carry_out(&last).await;
        assert_eq!(updates.pending(&history[1..]), [other]);
        let next = announce(4, "a");
        assert_eq!(updates.pending(std::slice::from_ref(&next)), [next]);

        updates.reset();
        assert_eq!(updates.pending(&history), both);
    }
}
