//! What the host's tests share. No test reaches the real keyring.

use std::{
    fs,
    io::Write as _,
    path::{Path, PathBuf},
    time::Duration,
};

#[cfg(all(feature = "launcher", unix))]
use quadrant_core::launcher::shared::Shared;
use quadrant_core::{
    account::{client::AppCredentials, quadrant_sync::SyncedModpack},
    events::HostEvent,
    models::{
        InstalledMod, InstalledModpack, LocalModpack, ModLoader, ModSource, ModType, Notification,
        modpack_path,
    },
    modpacks::edit::set_modpack_sync_date,
    ports::{SecretStore as _, SettingsStore as _},
    settings::{self, Setting, SettingValue},
};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};
use tokio::sync::broadcast;
use uuid::Uuid;

use crate::{
    QuadrantHost, QuadrantHostOptions,
    config_store::ConfigStore,
    content::InstalledContent,
    keyring::{self, Account, KeyringSecretStore},
    modpacks::require_modpack,
    prism::PrismLauncher,
};

mod cloud;
#[cfg(all(feature = "launcher", unix))]
mod games;
mod library;
#[cfg(feature = "launcher")]
mod minecraft;
#[cfg(feature = "launcher")]
mod skins;

pub(crate) use cloud::{ApiBase, Fixture};
#[cfg(all(feature = "launcher", unix))]
pub(crate) use games::serve_version;
pub(crate) use library::FakeLibrary;
#[cfg(feature = "launcher")]
pub(crate) use minecraft::{FakeMinecraft, JEB, Looks, NOTCH, skin, uuid};
#[cfg(feature = "launcher")]
pub(crate) use skins::{Api as SkinsApi, FakeSkins, kept as kept_skin};

/// The one modpack here, and its id in the cloud once it is synced.
pub(crate) const PACK: &str = "pack";
pub(crate) const CLOUD_PACK: &str = "modpack-7";
/// When it was last synced, in seconds.
pub(crate) const SYNCED_AT: i64 = 1_762_000_000;

/// A Minecraft folder with the modpack [`PACK`], which has no manifest, beside
/// a Prism Launcher without instances. The settings name both, and nobody is
/// signed in.
pub(crate) struct Folders {
    pub(crate) config: ConfigStore,
    pub(crate) mc_folder: PathBuf,
    pub(crate) prism_dir: PathBuf,
    keyring_service: String,
    dir: TempDir,
}

impl Folders {
    pub(crate) fn new() -> Self {
        keyring::use_memory();
        let dir = tempdir().unwrap();
        let mc_folder = dir.path().join(".minecraft");
        let prism_dir = dir.path().join("PrismLauncher");
        fs::create_dir_all(modpack_path(&mc_folder, PACK)).unwrap();
        fs::create_dir_all(prism_dir.join("instances")).unwrap();
        fs::create_dir_all(dir.path().join("data")).unwrap();

        let folders = Self {
            config: ConfigStore::open(dir.path().join("data").join("config.json")).unwrap(),
            mc_folder,
            prism_dir,
            keyring_service: format!("quadrant-test-{}", Uuid::now_v7()),
            dir,
        };
        let text = |path: &Path| path.to_string_lossy().into_owned();
        folders.set(&settings::MC_FOLDER, text(&folders.mc_folder));
        folders.set(
            &settings::PRISM_LAUNCHER_FOLDER,
            Some(text(&folders.prism_dir)),
        );
        folders
    }

    pub(crate) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(crate) fn set<T: SettingValue>(&self, setting: &Setting<T>, value: T) {
        self.config.set(setting, value).unwrap();
    }

    pub(crate) fn use_prism(&self, on: bool) {
        self.set(&settings::PRISM_LAUNCHER, on);
    }

    pub(crate) fn prism(&self) -> PrismLauncher {
        self.host().inner.prism.clone()
    }

    pub(crate) fn content(&self) -> InstalledContent {
        self.host().inner.content.clone()
    }

    /// A host on these folders with everything shown. A second one is like
    /// another process.
    pub(crate) fn host(&self) -> QuadrantHost {
        self.host_with(&["launcher"])
    }

    /// One that shows only `features` whatever the server says.
    pub(crate) fn host_with(&self, features: &[&str]) -> QuadrantHost {
        QuadrantHost::new(self.options(features)).unwrap()
    }

    /// One whose games come from `server`.
    #[cfg(all(feature = "launcher", unix))]
    pub(crate) fn host_from(&self, server: &str, features: &[&str]) -> QuadrantHost {
        let options = self.options(features);
        let sources = quadrant_core::launcher::sources::Sources::at(server);
        let shared = Shared::with_sources(&options.data_dir, sources);
        QuadrantHost::with(options, shared).unwrap()
    }

    fn options(&self, features: &[&str]) -> QuadrantHostOptions {
        let mut options =
            QuadrantHostOptions::new(self.path().join("data"), "client", "secret", "api-key");
        options.keyring_service_name = self.keyring_service.clone();
        options.features = features.iter().map(ToString::to_string).collect();
        options
    }

    /// The keyring entries, which every Quadrant process shares.
    pub(crate) fn secrets(&self) -> KeyringSecretStore {
        KeyringSecretStore::new(self.keyring_service.clone())
    }

    pub(crate) fn account(&self) -> Account {
        let app = AppCredentials {
            user_agent: "Quadrant tests".to_string(),
            client_id: "client".to_string(),
            client_secret: "secret".to_string(),
            api_key: "api-key".to_string(),
        };
        Account::new(self.secrets(), app)
    }

    pub(crate) fn sign_in(&self) {
        self.store_tokens("access");
        // Not due for a refresh.
        self.secrets()
            .set_secret("accountTokenRefreshAt", &i64::MAX.to_string())
            .unwrap();
    }

    pub(crate) fn store_tokens(&self, access_token: &str) {
        let secrets = self.secrets();
        secrets.set_secret("accountToken", access_token).unwrap();
        secrets.set_secret("refreshToken", "refresh").unwrap();
    }

    pub(crate) fn delete_tokens(&self) {
        let secrets = self.secrets();
        secrets.delete_secret("accountToken").unwrap();
        secrets.delete_secret("refreshToken").unwrap();
    }

    /// An instance on Minecraft 1.21.1 without a mod loader.
    pub(crate) fn write_instance(&self, id: &str, name: &str) -> PathBuf {
        let instance = self.prism_dir.join("instances").join(id);
        fs::create_dir_all(instance.join("minecraft")).unwrap();
        fs::write(instance.join("instance.cfg"), format!("name={name}\n")).unwrap();
        write_components(
            &instance,
            json!([{ "uid": "net.minecraft", "version": "1.21.1" }]),
        );
        instance
    }

    pub(crate) fn pack_file(&self, name: &str) -> PathBuf {
        modpack_path(&self.mc_folder, PACK).join(name)
    }

    pub(crate) fn write_pack(&self, mods: &[InstalledMod]) {
        let manifest = InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: PACK.to_string(),
            version: "1.21.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: mods.to_vec(),
            server: None,
        };
        fs::write(
            self.pack_file("modConfigV2.json"),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
    }

    /// Makes the pack a synced one, or one an old version synced without an id.
    /// Has the modpack list these resource packs, each with its name in it.
    pub(crate) fn write_resource_packs(&self, names: &[&str]) {
        let entry = |name: &&str| InstalledMod {
            mod_type: ModType::ResourcePack.into(),
            download_url: format!("https://cdn.modrinth.com/data/a/versions/b/{name}"),
            ..named_mod(name)
        };
        self.write_pack(&names.iter().map(entry).collect::<Vec<_>>());
        let folder = modpack_path(&self.mc_folder, PACK).join("resourcepacks");
        fs::create_dir_all(&folder).unwrap();
        for name in names {
            fs::write(folder.join(name), name).unwrap();
        }
    }

    pub(crate) fn link(&self, modpack_id: Option<&str>) {
        set_modpack_sync_date(&self.mc_folder, SYNCED_AT as u64, PACK, modpack_id).unwrap();
    }

    pub(crate) async fn pack(&self, name: &str) -> LocalModpack {
        require_modpack(&self.config, name).await.unwrap()
    }
}

/// Makes `components` everything a Prism instance consists of.
pub(crate) fn write_components(instance: &Path, components: Value) {
    fs::write(
        instance.join("mmc-pack.json"),
        json!({ "formatVersion": 1, "components": components }).to_string(),
    )
    .unwrap();
}

/// An entry with a name, so nothing looks it up on Modrinth.
pub(crate) fn named_mod(id: &str) -> InstalledMod {
    InstalledMod {
        name: id.to_string(),
        ..InstalledMod::minimal(
            id.to_string(),
            ModSource::Modrinth,
            format!("https://cdn.modrinth.com/data/{id}/versions/1/{id}.jar"),
        )
    }
}

/// The jar of a Fabric mod that says `about` of itself.
#[cfg(feature = "launcher")]
pub(crate) fn jar_about(about: &Value) -> Vec<u8> {
    let mut jar = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    jar.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())
        .unwrap();
    jar.write_all(about.to_string().as_bytes()).unwrap();
    jar.finish().unwrap().into_inner()
}

pub(crate) fn jar() -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file(
        "fabric.mod.json",
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(b"{}").unwrap();
    zip.finish().unwrap().into_inner()
}

/// The process has one proxy, so one test at a time changes it.
pub(crate) static PROXY: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Tells an account that `pushed` is the newest version of a cloud modpack.
pub(crate) fn update_notification(id: &str, pushed: &SyncedModpack) -> Notification {
    let message = json!({ "notification_type": "modpack_sync", "modpack": pushed });
    Notification {
        notification_type: Some("modpack_sync".to_string()),
        resource_id: Some(pushed.modpack_id.clone()),
        message: message.to_string(),
        ..notification(id)
    }
}

pub(crate) fn notification(id: &str) -> Notification {
    Notification {
        notification_id: id.to_string(),
        user_id: "user".to_string(),
        notification_type: None,
        resource_id: None,
        message: "{}".to_string(),
        created_at: "2026-12-01T00:00:00Z".to_string(),
        created_at_unix: 1_796_083_200,
        read: false,
    }
}

/// Whether an event so far tells the frontend that the cloud pack changed.
pub(crate) fn lists_the_cloud_pack_again(events: &mut broadcast::Receiver<HostEvent>) -> bool {
    let changed = HostEvent::SyncedModpacksChanged {
        modpack_id: Some(CLOUD_PACK.to_string()),
    };
    std::iter::from_fn(|| events.try_recv().ok()).any(|event| event == changed)
}

pub(crate) async fn next_event(
    events: &mut broadcast::Receiver<HostEvent>,
    wanted: impl Fn(&HostEvent) -> bool,
) -> HostEvent {
    let next = async {
        loop {
            let event = events.recv().await.unwrap();
            if wanted(&event) {
                break event;
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(90), next)
        .await
        .expect("no such event")
}
