//! A modpack as its folder and its manifest say.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, de::Error as DeError};
use serde_json::{Value, json};

use super::{InstalledMod, ModLoader, ModSource, ModType, PackNotes, PackServer};
use crate::fs::sha512_hex;

static QUADRANT_VERSION: OnceLock<String> = OnceLock::new();

pub fn set_quadrant_version(version: String) {
    let _ = QUADRANT_VERSION.set(version);
}

pub fn quadrant_version() -> String {
    QUADRANT_VERSION
        .get()
        .cloned()
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// The version of a modpack that has none, such as a folder without a manifest.
pub const NO_VERSION: &str = "-";

/// `version`, if a modpack with it says which Minecraft version it is for.
pub fn stated_version(version: &str) -> Option<&str> {
    (!version.is_empty() && version != NO_VERSION).then_some(version)
}

fn default_mod_config_version() -> String {
    "1".to_string()
}

/// On-disk modpack manifest representation.
#[derive(Serialize, Deserialize, Debug, Clone)]
#[serde(rename_all = "camelCase")]
pub struct InstalledModpack {
    /// Schema version of the mod config file.
    #[serde(default = "default_mod_config_version")]
    pub mod_config_version: String,
    /// Quadrant version under which this file was last saved.
    #[serde(default)]
    pub quadrant_version: String,
    /// Human-readable modpack name.
    pub name: String,
    /// Minecraft version the modpack targets.
    pub version: String,
    /// Mod loader the modpack requires.
    pub mod_loader: ModLoader,
    /// Mods currently registered in the modpack manifest.
    pub mods: Vec<InstalledMod>,
    /// The server it is for. An older Quadrant ignores it, and two modpacks
    /// that differ only in it have the same contents.
    #[serde(
        default,
        deserialize_with = "PackServer::read_lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub server: Option<PackServer>,
}

impl InstalledModpack {
    /// See [`contents_digest`].
    pub(crate) fn contents(&self) -> String {
        contents_digest(&self.version, self.mod_loader, &self.mods)
    }
}

/// Local modpack model enriched with frontend-oriented state.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LocalModpack {
    /// Human-readable modpack name.
    pub name: String,
    /// Minecraft version the modpack targets.
    pub version: String,
    /// Mod loader the modpack requires.
    pub mod_loader: ModLoader,
    /// Mods currently registered in the modpack manifest.
    pub mods: Vec<InstalledMod>,
    /// The server it is for. An older Quadrant ignores it, and two modpacks
    /// that differ only in it have the same contents.
    #[serde(
        default,
        deserialize_with = "PackServer::read_lenient",
        skip_serializing_if = "Option::is_none"
    )]
    pub server: Option<PackServer>,
    /// Whether the modpack directory holds jars, resource packs or shaders the
    /// manifest doesn't name.
    pub unknown_mods: bool,
    /// Those files, by name. A pack whose manifest can't be read says nothing
    /// of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unlisted: Vec<UnlistedFile>,
    /// Whether this modpack is currently applied as the active `mods` folder.
    pub is_applied: bool,
    /// Last successful sync time in milliseconds since the Unix epoch.
    #[serde(deserialize_with = "deserialize_integral_i64")]
    pub last_synced: i64,
    /// Stable synced modpack identifier when this modpack is linked to Quadrant Sync.
    pub modpack_id: Option<String>,
    /// Why the manifest could not be read. Such a pack lists no mods because
    /// none could be read, not because it has none, so nothing may write or
    /// sync it until the file parses again.
    #[serde(default)]
    pub manifest_error: Option<String>,
    /// What this computer has of its mods beside the manifest, for those that
    /// aren't just on and updated like all others. [`Self::state_of`] reads it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mod_states: Vec<ModState>,
    #[serde(default, skip_serializing_if = "PackNotes::is_empty")]
    pub notes: PackNotes,
}

/// A jar, resource pack or shader in a modpack's folder that its manifest
/// doesn't name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UnlistedFile {
    /// What a [`PackItem::File`](crate::modpacks::items::PackItem) calls it: a
    /// [`FileInPack`](super::FileInPack) as text, so with the folder of a resource
    /// pack or shader.
    pub name: String,
    pub mod_type: ModType,
    pub is_off: bool,
}

/// Whether prereleases of a mod are offered, where that isn't as the setting
/// `modPrereleases` says.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrereleaseChoice {
    #[default]
    AsInSettings,
    Always,
    Never,
}

impl PrereleaseChoice {
    /// Whether they are offered while the setting is `setting`.
    pub fn allows(self, setting: bool) -> bool {
        match self {
            Self::AsInSettings => setting,
            Self::Always => true,
            Self::Never => false,
        }
    }
}

/// How a modpack's mod is on this computer, which nobody else is told.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModState {
    pub source: ModSource,
    pub id: String,
    /// Whether its file is there and the game doesn't load it.
    pub is_off: bool,
    /// Whether no update of it is offered.
    pub locked: bool,
    pub prereleases: PrereleaseChoice,
}

impl ModState {
    /// That of a mod which is on and updated like all others.
    pub fn usual(entry: &InstalledMod) -> Self {
        Self {
            source: entry.source.clone(),
            id: entry.id.clone(),
            is_off: false,
            locked: false,
            prereleases: PrereleaseChoice::default(),
        }
    }
}

impl LocalModpack {
    /// How the pack's `entry` is on this computer.
    pub fn state_of(&self, entry: &InstalledMod) -> ModState {
        let mut states = self.mod_states.iter();
        states
            .find(|state| state.id == entry.id && state.source == entry.source)
            .cloned()
            .unwrap_or_else(|| ModState::usual(entry))
    }

    /// The mods that are turned off.
    pub fn mods_off(&self) -> impl Iterator<Item = &InstalledMod> {
        self.mods.iter().filter(|entry| self.state_of(entry).is_off)
    }

    /// Leaves out the mods that are turned off, for a copy meant for others.
    pub fn leave_out_off(&mut self) {
        let mut states = std::mem::take(&mut self.mod_states);
        states.retain(|state| state.is_off);
        self.mods.retain(|entry| {
            let is_its = |state: &ModState| state.id == entry.id && state.source == entry.source;
            !states.iter().any(is_its)
        });
    }

    /// See [`contents_digest`].
    pub(crate) fn contents(&self) -> String {
        contents_digest(&self.version, self.mod_loader, &self.mods)
    }

    /// When it was last synced, unless it never was.
    pub fn synced_at(&self) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp_millis(self.last_synced).filter(|_| self.last_synced > 0)
    }

    /// Whether a search of the list for `query` finds the pack.
    pub fn matches(&self, query: &str) -> bool {
        pack_matches(query, &self.name, &self.version, self.mod_loader)
            || self.notes.pack.matches(query)
    }

    /// Refuses a change to a pack whose manifest could not be read, which
    /// would otherwise replace the real file with this empty listing.
    pub fn ensure_manifest_readable(&self) -> crate::Result<()> {
        match &self.manifest_error {
            Some(reason) => Err(UnreadableManifest {
                modpack: self.name.clone(),
                reason: reason.clone(),
            }
            .into()),
            None => Ok(()),
        }
    }
}

/// A search looks at what a list shows of a pack, ignoring case.
pub(crate) fn pack_matches(query: &str, name: &str, version: &str, loader: ModLoader) -> bool {
    let query = query.trim().to_lowercase();
    [name, version, &loader.to_string()]
        .iter()
        .any(|field| field.to_lowercase().contains(&query))
}

/// A manifest that is there but doesn't parse. Nothing may overwrite it: it
/// may be one a newer Quadrant wrote, or a mistake the user can still fix.
#[derive(Debug)]
pub(crate) struct UnreadableManifest {
    pub modpack: String,
    pub reason: String,
}

impl std::fmt::Display for UnreadableManifest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Quadrant can't read the modConfigV2.json of \"{}\" ({}). Fix or remove it before changing or syncing this modpack.",
            self.modpack, self.reason
        )
    }
}

impl std::error::Error for UnreadableManifest {}

impl From<LocalModpack> for InstalledModpack {
    fn from(modpack: LocalModpack) -> Self {
        Self {
            mod_config_version: "2".to_string(),
            quadrant_version: quadrant_version(),
            name: modpack.name,
            version: modpack.version,
            mod_loader: modpack.mod_loader,
            mods: modpack.mods,
            server: modpack.server,
        }
    }
}

/// A digest of the files a modpack is made of, the same in whatever order they
/// are and whatever else its entries say. A pack with another one was changed.
/// It is kept on disk, so it is made of the words the manifest has.
fn contents_digest(version: &str, loader: ModLoader, mods: &[InstalledMod]) -> String {
    let mut files: Vec<_> = mods
        .iter()
        .map(|mod_| json!([mod_.source, mod_.id, mod_.download_url]).to_string())
        .collect();
    files.sort_unstable();
    sha512_hex(json!([version, loader, files]).to_string().as_bytes())
}

/// Sync metadata stored alongside a modpack.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct SyncInfo {
    /// Last successful sync time in seconds since the Unix epoch.
    pub last_synced: i64,
    /// Stable synced modpack identifier when known.
    #[serde(default)]
    pub modpack_id: Option<String>,
    /// A digest of what was synced, to tell a pack changed since. A pack last synced by an
    /// older version has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contents: Option<String>,
}

fn deserialize_integral_i64<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                return Ok(value);
            }
            if let Some(value) = number.as_u64() {
                return i64::try_from(value)
                    .map_err(|_| D::Error::custom("integer is out of range for i64"));
            }
            if let Some(value) = number.as_f64()
                && value.is_finite()
                && value.fract() == 0.0
                && value >= i64::MIN as f64
                && value <= i64::MAX as f64
            {
                return Ok(value as i64);
            }
            Err(D::Error::custom("expected an integer-valued number"))
        }
        other => Err(D::Error::custom(format!(
            "expected a number for integer deserialization, got {other}"
        ))),
    }
}

/// Returns the canonical filesystem path for a named modpack.
pub fn modpack_path(mc_folder: &Path, modpack_name: &str) -> PathBuf {
    mc_folder.join("modpacks").join(modpack_name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_modpack_is_read_whatever_its_server_is() {
        let read = |server: Value| {
            let manifest = json!({
                "name": "alpha", "version": "1.20.1", "modLoader": "Fabric", "mods": [],
                "server": server,
            });
            let manifest: InstalledModpack = serde_json::from_value(manifest).unwrap();
            let written = serde_json::to_value(&manifest).unwrap();
            (manifest.server, written.get("server").cloned())
        };
        let ours = json!({ "name": "Ours", "address": "play.example.net" });
        let (server, written) = read(ours.clone());
        assert_eq!(server.unwrap().address(), "play.example.net");
        assert_eq!(written, Some(ours));
        for wrong in [
            json!(null),
            json!(7),
            json!({ "address": "a b" }),
            json!({}),
        ] {
            assert_eq!(read(wrong), (None, None));
        }
    }

    #[test]
    fn installed_modpack_serde_pins_field_names_and_defaults() {
        let modpack = InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: "26.7.6".to_string(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::BtaBabric,
            mods: Vec::new(),
            server: None,
        };
        let value = serde_json::to_value(&modpack).unwrap();
        assert_eq!(value["modConfigVersion"], json!("2"));
        assert_eq!(value["quadrantVersion"], json!("26.7.6"));
        assert_eq!(value["modLoader"], json!("BTA (Babric)"));

        let legacy: InstalledModpack = serde_json::from_value(json!({
            "name": "legacy",
            "version": "1.12.2",
            "modLoader": "Forge",
            "mods": []
        }))
        .unwrap();
        assert_eq!(legacy.mod_config_version, "1");
        assert_eq!(legacy.quadrant_version, "");
    }

    #[test]
    fn local_modpack_serde_pins_field_names() {
        let modpack: LocalModpack = serde_json::from_value(json!({
            "name": "alpha",
            "version": "1.20.1",
            "modLoader": "Fabric",
            "mods": [],
            "unknownMods": true,
            "isApplied": false,
            "lastSynced": 42000,
            "modpackId": "pack-1"
        }))
        .unwrap();
        assert!(modpack.unknown_mods);
        assert!(!modpack.is_applied);
        assert_eq!(modpack.last_synced, 42_000);
        assert_eq!(modpack.modpack_id.as_deref(), Some("pack-1"));

        let value = serde_json::to_value(&modpack).unwrap();
        assert_eq!(value["unknownMods"], json!(true));
        assert_eq!(value["isApplied"], json!(false));
        assert_eq!(value["lastSynced"], json!(42_000));
        assert_eq!(value["modpackId"], json!("pack-1"));
    }

    #[test]
    fn local_modpack_last_synced_accepts_integral_numbers_only() {
        let base = |last_synced: Value| {
            json!({
                "name": "alpha",
                "version": "1.20.1",
                "modLoader": "Fabric",
                "mods": [],
                "unknownMods": false,
                "isApplied": false,
                "lastSynced": last_synced,
                "modpackId": null
            })
        };

        let from_int: LocalModpack = serde_json::from_value(base(json!(1234))).unwrap();
        assert_eq!(from_int.last_synced, 1234);
        let from_float: LocalModpack = serde_json::from_value(base(json!(1234.0))).unwrap();
        assert_eq!(from_float.last_synced, 1234);
        let from_negative: LocalModpack = serde_json::from_value(base(json!(-5.0))).unwrap();
        assert_eq!(from_negative.last_synced, -5);
        let from_u64: LocalModpack =
            serde_json::from_value(base(json!(u64::from(u32::MAX)))).unwrap();
        assert_eq!(from_u64.last_synced, i64::from(u32::MAX));

        assert!(serde_json::from_value::<LocalModpack>(base(json!(12.5))).is_err());
        assert!(serde_json::from_value::<LocalModpack>(base(json!(u64::MAX))).is_err());
        assert!(serde_json::from_value::<LocalModpack>(base(json!("42"))).is_err());
        assert!(serde_json::from_value::<LocalModpack>(base(json!(null))).is_err());
    }

    #[test]
    fn installed_modpack_from_local_modpack_stamps_versions() {
        let local = LocalModpack {
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Quilt,
            mods: vec![InstalledMod::minimal(
                "mod-1".to_string(),
                ModSource::Online,
                "https://example.invalid/mod.jar".to_string(),
            )],
            unknown_mods: true,
            unlisted: Vec::new(),
            is_applied: true,
            last_synced: 99,
            modpack_id: Some("pack-1".to_string()),
            manifest_error: None,
            mod_states: Vec::new(),
            server: None,
            notes: Default::default(),
        };
        let installed = InstalledModpack::from(local);
        assert_eq!(installed.mod_config_version, "2");
        assert_eq!(installed.quadrant_version, quadrant_version());
        assert_eq!(installed.name, "alpha");
        assert_eq!(installed.version, "1.20.1");
        assert_eq!(installed.mod_loader, ModLoader::Quilt);
        assert_eq!(installed.mods.len(), 1);
    }

    #[test]
    fn modpack_path_appends_modpacks_folder() {
        assert_eq!(
            modpack_path(Path::new("/mc"), "alpha"),
            PathBuf::from("/mc/modpacks/alpha")
        );
    }
}
