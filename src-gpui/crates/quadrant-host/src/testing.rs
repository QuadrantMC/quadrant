//! What the host's tests share.

use std::{
    fs,
    path::{Path, PathBuf},
};

use quadrant_core::{
    models::modpack_path,
    ports::SettingsStore as _,
    settings::{self, Setting, SettingValue},
};
use serde_json::{Value, json};
use tempfile::{TempDir, tempdir};

use crate::{
    QuadrantHost, QuadrantHostOptions, config_store::ConfigStore, content::InstalledContent,
    prism::PrismLauncher,
};

/// A Minecraft folder with the modpack `pack`, which has no manifest, beside a
/// Prism Launcher without instances, and the settings that name both.
pub(crate) struct Folders {
    pub(crate) config: ConfigStore,
    pub(crate) mc_folder: PathBuf,
    pub(crate) prism_dir: PathBuf,
    dir: TempDir,
}

impl Folders {
    pub(crate) fn new() -> Self {
        let dir = tempdir().unwrap();
        let mc_folder = dir.path().join(".minecraft");
        let prism_dir = dir.path().join("PrismLauncher");
        fs::create_dir_all(modpack_path(&mc_folder, "pack")).unwrap();
        fs::create_dir_all(prism_dir.join("instances")).unwrap();
        fs::create_dir_all(dir.path().join("data")).unwrap();

        let folders = Self {
            config: ConfigStore::open(dir.path().join("data").join("config.json")).unwrap(),
            mc_folder,
            prism_dir,
            dir,
        };
        folders.set(&settings::MC_FOLDER, path_string(&folders.mc_folder));
        folders.set(
            &settings::PRISM_LAUNCHER_FOLDER,
            Some(path_string(&folders.prism_dir)),
        );
        folders
    }

    pub(crate) fn set<T: SettingValue>(&self, setting: &Setting<T>, value: T) {
        self.config.set(setting, value).unwrap();
    }

    pub(crate) fn use_prism(&self, on: bool) {
        self.set(&settings::PRISM_LAUNCHER, on);
    }

    pub(crate) fn prism(&self) -> PrismLauncher {
        PrismLauncher::new(self.config.clone())
    }

    pub(crate) fn content(&self) -> InstalledContent {
        InstalledContent::new(self.config.clone(), self.prism())
    }

    /// A host with these settings.
    pub(crate) fn host(&self) -> QuadrantHost {
        QuadrantHost::new(QuadrantHostOptions::new(
            self.dir.path().join("data"),
            "client",
            "secret",
            "api-key",
        ))
        .unwrap()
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
}

/// Makes `components` everything a Prism instance consists of.
pub(crate) fn write_components(instance: &Path, components: Value) {
    fs::write(
        instance.join("mmc-pack.json"),
        json!({ "formatVersion": 1, "components": components }).to_string(),
    )
    .unwrap();
}

pub(crate) fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
