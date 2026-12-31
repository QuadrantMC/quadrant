//! A mod, a resource pack or a shader pack, and the loader it needs.

use serde::{Deserialize, Serialize};

use super::ContentKind;
use crate::fs::Hashes;

/// Broad category of downloadable Minecraft content.
#[derive(Debug, Clone, Serialize, Deserialize, Eq, PartialEq, Copy, Default)]
pub enum ModType {
    Mod,
    ResourcePack,
    /// Older frontends send `Shader`, so both labels have
    /// to arrive as a shader pack.
    #[serde(alias = "Shader")]
    ShaderPack,
    Modpack,
    DataPack,
    #[default]
    Unknown,
}

impl From<String> for ModType {
    fn from(value: String) -> Self {
        match value.to_lowercase().as_str() {
            "shader" | "shaderpack" => Self::ShaderPack,
            "mod" => Self::Mod,
            "resourcepack" => Self::ResourcePack,
            "modpack" => Self::Modpack,
            "datapack" => Self::DataPack,
            _ => Self::Unknown,
        }
    }
}

impl ModType {
    /// Whether a modpack can have it: a mod, a resource pack or a shader.
    pub fn is_in_modpacks(self) -> bool {
        self == Self::Mod || ContentKind::of(self).is_some()
    }

    /// Returns the CurseForge class identifier for this content type.
    pub fn curseforge_id(&self) -> i32 {
        match *self {
            Self::Mod => 6,
            Self::ResourcePack => 12,
            Self::ShaderPack => 6552,
            Self::Modpack => 4471,
            Self::DataPack => 6945,
            Self::Unknown => 999,
        }
    }

    /// Modrinth's word for this content type, in its searches and page links.
    pub fn modrinth_name(self) -> &'static str {
        match self {
            Self::Mod => "mod",
            Self::ResourcePack => "resourcepack",
            Self::ShaderPack => "shader",
            Self::Modpack => "modpack",
            Self::DataPack => "datapack",
            Self::Unknown => "unknown",
        }
    }

    /// Maps a CurseForge class identifier into a `ModType`.
    pub fn from_curseforge_class(class_id: i64) -> Self {
        match class_id {
            6 => Self::Mod,
            12 => Self::ResourcePack,
            6552 => Self::ShaderPack,
            4471 => Self::Modpack,
            6945 => Self::DataPack,
            _ => Self::Unknown,
        }
    }
}

/// Source provider for a mod or downloadable file.
#[derive(Serialize, Deserialize, Debug, Clone, Eq, PartialEq, Hash)]
pub enum ModSource {
    #[serde(rename = "ModSource.curseForge")]
    CurseForge,
    #[serde(rename = "ModSource.modRinth")]
    Modrinth,
    #[serde(rename = "ModSource.online")]
    Online,
    /// A file uploaded to the Quadrant API. The entry's `id` is the file's
    /// SHA-512, which is the API's id for it.
    #[serde(rename = "ModSource.quadrant")]
    Quadrant,
}

/// Persisted representation of an installed mod entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledMod {
    /// Human-readable mod name.
    #[serde(default)]
    pub name: String,
    /// Provider-specific mod identifier.
    pub id: String,
    /// Aggregate download count from the upstream provider.
    #[serde(default)]
    pub download_count: i64,
    /// Mod version label (e.g. "1.2.3").
    #[serde(default)]
    pub version: String,
    /// The word for its content type, which [`Self::content_type`] reads.
    #[serde(default)]
    pub mod_type: RecordedType,
    /// Source provider of the mod.
    pub source: ModSource,
    /// Provider slug used to build URLs.
    #[serde(default)]
    pub slug: String,
    /// Preview image URLs exposed by the provider.
    #[serde(default)]
    pub thumbnail_urls: Vec<String>,
    /// Human-readable description.
    #[serde(default)]
    pub description: String,
    /// License label, if known.
    #[serde(default)]
    pub license: String,
    /// Primary icon URL.
    #[serde(default)]
    pub mod_icon_url: String,
    /// URL of the installed file that was selected for this mod.
    pub download_url: String,
    /// Lowercase hex SHA-512 of the file as installed. Manifests, shares and
    /// synced packs from older versions have none, so it stays optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
}

/// A content type as a manifest has it: empty in an entry that was never
/// enriched, and in one of another version maybe a word this one doesn't know,
/// which has to outlive a change made here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct RecordedType(String);

impl RecordedType {
    pub(crate) fn known(&self) -> Option<ModType> {
        Some(ModType::from(self.0.clone())).filter(|known| *known != ModType::Unknown)
    }
}

impl From<ModType> for RecordedType {
    fn from(mod_type: ModType) -> Self {
        let word = match mod_type {
            ModType::Mod => "Mod",
            ModType::ResourcePack => "ResourcePack",
            ModType::ShaderPack => "ShaderPack",
            ModType::Modpack => "Modpack",
            ModType::DataPack => "DataPack",
            ModType::Unknown => "Unknown",
        };
        Self(word.to_string())
    }
}

impl InstalledMod {
    /// Whether `other` is the same mod, so installing one supersedes the other.
    ///
    /// The same mod from the other provider ships a different id, so slugs are
    /// compared too, or both jars end up installed at once. An entry can
    /// also be recorded under its Modrinth slug instead of the project's id.
    /// `testdata/same_mod_cases.json` holds test cases for the rule.
    pub fn is_same_mod(&self, other: &InstalledMod) -> bool {
        self.is_mod(&other.id, &other.source, &other.slug, other.content_type())
    }

    /// Whether this is the entry of the mod with these. A mod and a resource
    /// pack of two providers can share a slug and are two things.
    pub(crate) fn is_mod(
        &self,
        id: &str,
        source: &ModSource,
        slug: &str,
        mod_type: ModType,
    ) -> bool {
        let is = |a: &str, b: &str| {
            let a = a.trim();
            !a.is_empty() && a.to_lowercase() == b.trim().to_lowercase()
        };
        let named_by_slug = *source == ModSource::Modrinth
            && self.source == ModSource::Modrinth
            && (is(&self.id, slug) || is(&self.slug, id));
        self.id == id
            || named_by_slug
            || (self.source != *source && self.content_type() == mod_type && is(&self.slug, slug))
    }

    /// Creates an `InstalledMod` with only the required fields populated;
    /// all optional fields default to empty/zero values.
    pub fn minimal(id: String, source: ModSource, download_url: String) -> Self {
        Self {
            id,
            source,
            download_url,
            name: String::new(),
            download_count: 0,
            version: String::new(),
            mod_type: RecordedType::default(),
            slug: String::new(),
            thumbnail_urls: Vec::new(),
            description: String::new(),
            license: String::new(),
            mod_icon_url: String::new(),
            sha512: None,
        }
    }

    /// What the entry installs. One that was never enriched doesn't say, and
    /// a modpack holds mods.
    pub fn content_type(&self) -> ModType {
        self.mod_type.known().unwrap_or(ModType::Mod)
    }

    /// The name shown for this entry, which may never have been enriched with
    /// one.
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() {
            &self.id
        } else {
            &self.name
        }
    }
}

/// Supported mod loader families used throughout Quadrant.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, Eq, PartialEq)]
pub enum ModLoader {
    #[serde(rename = "Forge")]
    Forge,
    #[serde(rename = "Fabric")]
    Fabric,
    #[serde(rename = "NeoForge")]
    NeoForge,
    #[serde(rename = "Babric")]
    Babric,
    #[serde(rename = "BTA (Babric)")]
    BtaBabric,
    #[serde(rename = "Java Agent")]
    JavaAgent,
    #[serde(rename = "Legacy Fabric")]
    LegacyFabric,
    #[serde(rename = "LiteLoader")]
    LiteLoader,
    #[serde(rename = "Risugami's ModLoader")]
    RisugamisModLoader,
    #[serde(rename = "NilLoader")]
    NilLoader,
    #[serde(rename = "Ornithe")]
    Ornithe,
    #[serde(rename = "Quilt")]
    Quilt,
    #[serde(rename = "Rift")]
    Rift,
    #[serde(rename = "Unknown")]
    Unknown,
}

impl From<String> for ModLoader {
    fn from(value: String) -> Self {
        match value.trim().to_lowercase().as_str() {
            "forge" => Self::Forge,
            "fabric" => Self::Fabric,
            "neoforge" => Self::NeoForge,
            "babric" => Self::Babric,
            "bta (babric)" | "bta-babric" | "bta babric" => Self::BtaBabric,
            "java agent" | "java-agent" => Self::JavaAgent,
            "legacy fabric" | "legacy-fabric" => Self::LegacyFabric,
            "liteloader" | "lite loader" | "lite-loader" => Self::LiteLoader,
            "risugami's modloader" | "risugamis modloader" | "risugami modloader" | "modloader" => {
                Self::RisugamisModLoader
            }
            "nilloader" | "nil loader" | "nil-loader" => Self::NilLoader,
            "ornithe" => Self::Ornithe,
            "quilt" => Self::Quilt,
            "rift" => Self::Rift,
            _ => Self::Unknown,
        }
    }
}

impl ModLoader {
    /// Every loader but [`Self::Unknown`], in the order they are offered.
    pub const KNOWN: [Self; 13] = [
        Self::Fabric,
        Self::Forge,
        Self::NeoForge,
        Self::Babric,
        Self::BtaBabric,
        Self::JavaAgent,
        Self::LegacyFabric,
        Self::LiteLoader,
        Self::RisugamisModLoader,
        Self::NilLoader,
        Self::Ornithe,
        Self::Quilt,
        Self::Rift,
    ];

    /// Returns the Modrinth loader/category slug used by provider queries.
    /// Display labels intentionally differ from API slugs for hyphenated loaders.
    pub fn modrinth_slug(&self) -> Option<&'static str> {
        match self {
            Self::Forge => Some("forge"),
            Self::Fabric => Some("fabric"),
            Self::NeoForge => Some("neoforge"),
            Self::Babric => Some("babric"),
            Self::BtaBabric => Some("bta-babric"),
            Self::JavaAgent => Some("java-agent"),
            Self::LegacyFabric => Some("legacy-fabric"),
            Self::LiteLoader => Some("liteloader"),
            Self::RisugamisModLoader => Some("modloader"),
            Self::NilLoader => Some("nilloader"),
            Self::Ornithe => Some("ornithe"),
            Self::Quilt => Some("quilt"),
            Self::Rift => Some("rift"),
            Self::Unknown => None,
        }
    }

    /// Returns the CurseForge mod loader identifier used by provider queries.
    pub fn curseforge_id(&self) -> Option<i64> {
        match self {
            Self::Forge => Some(1),
            Self::LiteLoader => Some(3),
            Self::Fabric => Some(4),
            Self::Quilt => Some(5),
            Self::NeoForge => Some(6),
            Self::Babric
            | Self::BtaBabric
            | Self::JavaAgent
            | Self::LegacyFabric
            | Self::RisugamisModLoader
            | Self::NilLoader
            | Self::Ornithe
            | Self::Rift
            | Self::Unknown => None,
        }
    }
}

impl std::fmt::Display for ModLoader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let label = match self {
            Self::Forge => "Forge",
            Self::Fabric => "Fabric",
            Self::NeoForge => "NeoForge",
            Self::Babric => "Babric",
            Self::BtaBabric => "BTA (Babric)",
            Self::JavaAgent => "Java Agent",
            Self::LegacyFabric => "Legacy Fabric",
            Self::LiteLoader => "LiteLoader",
            Self::RisugamisModLoader => "Risugami's ModLoader",
            Self::NilLoader => "NilLoader",
            Self::Ornithe => "Ornithe",
            Self::Quilt => "Quilt",
            Self::Rift => "Rift",
            Self::Unknown => "Unknown",
        };
        f.write_str(label)
    }
}

/// Provider-agnostic downloadable file representation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UniversalModFile {
    /// Optional provider-specific file identifier.
    pub id: Option<String>,
    /// File name to store locally.
    pub file_name: String,
    /// Direct download URL, empty when the author bars other apps from
    /// downloading the file.
    pub download_url: String,
    /// Expected SHA-1 file hash.
    pub sha1: String,
    /// Expected SHA-512 file hash, which only Modrinth publishes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
    /// Expected file size in bytes.
    pub size: u64,
}

impl UniversalModFile {
    /// Whether its author bars other apps from downloading it.
    pub fn is_barred(&self) -> bool {
        self.download_url.trim().is_empty()
    }

    #[cfg(test)]
    fn matches(&self, bytes: &[u8]) -> bool {
        self.matches_hashes(&Hashes::of(bytes))
    }

    /// Whether the bytes with these hashes are this file. Every provider file
    /// names at least one hash, so a file without any is refused rather than
    /// trusted.
    pub(crate) fn matches_hashes(&self, hashes: &Hashes) -> bool {
        let sha1_matches = self.sha1.is_empty() || hashes.sha1.eq_ignore_ascii_case(&self.sha1);
        let sha512_matches = self
            .sha512
            .as_ref()
            .is_none_or(|expected| hashes.sha512.eq_ignore_ascii_case(expected));
        (!self.sha1.is_empty() || self.sha512.is_some()) && sha1_matches && sha512_matches
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{cache::file_hash, fs::sha512_hex};
    use serde_json::json;

    #[test]
    fn mod_type_reads_every_label_a_frontend_sends() {
        for (label, expected) in [
            ("\"Mod\"", ModType::Mod),
            ("\"ResourcePack\"", ModType::ResourcePack),
            ("\"ShaderPack\"", ModType::ShaderPack),
            ("\"Shader\"", ModType::ShaderPack),
            ("\"DataPack\"", ModType::DataPack),
            ("\"Unknown\"", ModType::Unknown),
        ] {
            assert_eq!(
                serde_json::from_str::<ModType>(label).unwrap(),
                expected,
                "{label}"
            );
        }
        assert_eq!(
            serde_json::to_string(&ModType::ShaderPack).unwrap(),
            "\"ShaderPack\""
        );
    }

    #[test]
    fn mod_type_from_string_covers_aliases_and_fallback() {
        let cases = [
            ("mod", ModType::Mod),
            ("Mod", ModType::Mod),
            ("shader", ModType::ShaderPack),
            ("shaderpack", ModType::ShaderPack),
            ("ShaderPack", ModType::ShaderPack),
            ("resourcepack", ModType::ResourcePack),
            ("modpack", ModType::Modpack),
            ("datapack", ModType::DataPack),
            ("", ModType::Unknown),
            ("plugin", ModType::Unknown),
        ];
        for (input, expected) in cases {
            assert_eq!(ModType::from(input.to_string()), expected, "{input:?}");
        }
    }

    #[test]
    fn mod_type_curseforge_class_ids_round_trip() {
        let cases = [
            (ModType::Mod, 6),
            (ModType::ResourcePack, 12),
            (ModType::ShaderPack, 6552),
            (ModType::Modpack, 4471),
            (ModType::DataPack, 6945),
        ];
        for (mod_type, class_id) in cases {
            assert_eq!(mod_type.curseforge_id(), class_id as i32);
            assert_eq!(ModType::from_curseforge_class(class_id), mod_type);
        }
        assert_eq!(ModType::Unknown.curseforge_id(), 999);
        assert_eq!(ModType::from_curseforge_class(0), ModType::Unknown);
        assert_eq!(ModType::from_curseforge_class(999), ModType::Unknown);
    }

    #[test]
    fn modrinth_has_a_word_for_every_content_type() {
        assert_eq!(ModType::Mod.modrinth_name(), "mod");
        assert_eq!(ModType::ResourcePack.modrinth_name(), "resourcepack");
        assert_eq!(ModType::ShaderPack.modrinth_name(), "shader");
        assert_eq!(ModType::Modpack.modrinth_name(), "modpack");
        assert_eq!(ModType::DataPack.modrinth_name(), "datapack");
        assert_eq!(ModType::Unknown.modrinth_name(), "unknown");
    }

    #[test]
    fn an_entry_recorded_by_its_slug_is_the_project_with_that_slug() {
        let entry = |id: &str, source, slug: &str| InstalledMod {
            slug: slug.to_string(),
            ..InstalledMod::minimal(id.to_string(), source, String::new())
        };
        let sodium = entry("AANobbMI", ModSource::Modrinth, "sodium");
        for (other, same) in [
            (entry("Sodium", ModSource::Modrinth, "sodium"), true),
            // Its details were never fetched.
            (entry("sodium", ModSource::Modrinth, ""), true),
            (entry("sodium-extra", ModSource::Modrinth, ""), false),
            (entry("sodium", ModSource::Online, ""), false),
        ] {
            assert_eq!(sodium.is_same_mod(&other), same, "{other:?}");
            assert_eq!(other.is_same_mod(&sodium), same, "{other:?}");
        }
    }

    #[test]
    fn is_same_mod_matches_the_shared_cases() {
        #[derive(Deserialize)]
        struct Entry {
            id: String,
            source: ModSource,
            slug: String,
        }
        #[derive(Deserialize)]
        struct Case {
            name: String,
            a: Entry,
            b: Entry,
            same: bool,
        }
        let entry = |entry: Entry| InstalledMod {
            slug: entry.slug,
            ..InstalledMod::minimal(entry.id, entry.source, String::new())
        };

        let cases: Vec<Case> =
            serde_json::from_str(include_str!("../../testdata/same_mod_cases.json")).unwrap();
        for case in cases {
            let (a, b) = (entry(case.a), entry(case.b));
            assert_eq!(a.is_same_mod(&b), case.same, "{}", case.name);
            assert_eq!(b.is_same_mod(&a), case.same, "{} (reversed)", case.name);
        }
    }

    fn all_loaders() -> impl Iterator<Item = ModLoader> {
        ModLoader::KNOWN.into_iter().chain([ModLoader::Unknown])
    }

    #[test]
    fn mod_loader_from_string_covers_all_variants_and_aliases() {
        let cases = [
            ("forge", ModLoader::Forge),
            ("Forge", ModLoader::Forge),
            ("  fabric  ", ModLoader::Fabric),
            ("neoforge", ModLoader::NeoForge),
            ("babric", ModLoader::Babric),
            ("BTA (Babric)", ModLoader::BtaBabric),
            ("bta-babric", ModLoader::BtaBabric),
            ("bta babric", ModLoader::BtaBabric),
            ("Java Agent", ModLoader::JavaAgent),
            ("java-agent", ModLoader::JavaAgent),
            ("Legacy Fabric", ModLoader::LegacyFabric),
            ("legacy-fabric", ModLoader::LegacyFabric),
            ("LiteLoader", ModLoader::LiteLoader),
            ("lite loader", ModLoader::LiteLoader),
            ("lite-loader", ModLoader::LiteLoader),
            ("Risugami's ModLoader", ModLoader::RisugamisModLoader),
            ("risugamis modloader", ModLoader::RisugamisModLoader),
            ("risugami modloader", ModLoader::RisugamisModLoader),
            ("modloader", ModLoader::RisugamisModLoader),
            ("NilLoader", ModLoader::NilLoader),
            ("nil loader", ModLoader::NilLoader),
            ("nil-loader", ModLoader::NilLoader),
            ("ornithe", ModLoader::Ornithe),
            ("quilt", ModLoader::Quilt),
            ("rift", ModLoader::Rift),
            ("Unknown", ModLoader::Unknown),
            ("", ModLoader::Unknown),
            ("paper", ModLoader::Unknown),
        ];
        for (input, expected) in cases {
            assert_eq!(ModLoader::from(input.to_string()), expected, "{input:?}");
        }
    }

    #[test]
    fn mod_loader_display_round_trips_through_from() {
        for loader in all_loaders() {
            assert_eq!(ModLoader::from(loader.to_string()), loader);
        }
    }

    #[test]
    fn mod_loader_modrinth_slugs() {
        let cases = [
            (ModLoader::Forge, Some("forge")),
            (ModLoader::Fabric, Some("fabric")),
            (ModLoader::NeoForge, Some("neoforge")),
            (ModLoader::Babric, Some("babric")),
            (ModLoader::BtaBabric, Some("bta-babric")),
            (ModLoader::JavaAgent, Some("java-agent")),
            (ModLoader::LegacyFabric, Some("legacy-fabric")),
            (ModLoader::LiteLoader, Some("liteloader")),
            (ModLoader::RisugamisModLoader, Some("modloader")),
            (ModLoader::NilLoader, Some("nilloader")),
            (ModLoader::Ornithe, Some("ornithe")),
            (ModLoader::Quilt, Some("quilt")),
            (ModLoader::Rift, Some("rift")),
            (ModLoader::Unknown, None),
        ];
        for (loader, expected) in cases {
            assert_eq!(loader.modrinth_slug(), expected, "{loader}");
        }
    }

    #[test]
    fn mod_loader_curseforge_ids() {
        assert_eq!(ModLoader::Forge.curseforge_id(), Some(1));
        assert_eq!(ModLoader::LiteLoader.curseforge_id(), Some(3));
        assert_eq!(ModLoader::Fabric.curseforge_id(), Some(4));
        assert_eq!(ModLoader::Quilt.curseforge_id(), Some(5));
        assert_eq!(ModLoader::NeoForge.curseforge_id(), Some(6));
        for loader in [
            ModLoader::Babric,
            ModLoader::BtaBabric,
            ModLoader::JavaAgent,
            ModLoader::LegacyFabric,
            ModLoader::RisugamisModLoader,
            ModLoader::NilLoader,
            ModLoader::Ornithe,
            ModLoader::Rift,
            ModLoader::Unknown,
        ] {
            assert_eq!(loader.curseforge_id(), None, "{loader}");
        }
    }

    #[test]
    fn mod_loader_serde_uses_display_labels() {
        for loader in all_loaders() {
            let serialized = serde_json::to_value(loader).unwrap();
            assert_eq!(serialized, json!(loader.to_string()));
            let round_tripped: ModLoader = serde_json::from_value(serialized).unwrap();
            assert_eq!(round_tripped, loader);
        }
    }

    #[test]
    fn mod_source_serde_uses_dart_style_names() {
        assert_eq!(
            serde_json::to_value(ModSource::CurseForge).unwrap(),
            json!("ModSource.curseForge")
        );
        assert_eq!(
            serde_json::to_value(ModSource::Modrinth).unwrap(),
            json!("ModSource.modRinth")
        );
        assert_eq!(
            serde_json::to_value(ModSource::Online).unwrap(),
            json!("ModSource.online")
        );
        assert_eq!(
            serde_json::to_value(ModSource::Quadrant).unwrap(),
            json!("ModSource.quadrant")
        );
        assert_eq!(
            serde_json::from_value::<ModSource>(json!("ModSource.quadrant")).unwrap(),
            ModSource::Quadrant
        );
        assert_eq!(
            serde_json::from_value::<ModSource>(json!("ModSource.curseForge")).unwrap(),
            ModSource::CurseForge
        );
        assert!(serde_json::from_value::<ModSource>(json!("curseForge")).is_err());
    }

    #[test]
    fn installed_mod_serializes_camel_case_fields() {
        let mod_ = InstalledMod {
            name: "Sodium".to_string(),
            id: "AANobbMI".to_string(),
            download_count: 7,
            version: "0.5.8".to_string(),
            mod_type: ModType::Mod.into(),
            source: ModSource::Modrinth,
            slug: "sodium".to_string(),
            thumbnail_urls: vec!["https://example.invalid/thumb.png".to_string()],
            description: "desc".to_string(),
            license: "LGPL-3.0".to_string(),
            mod_icon_url: "https://example.invalid/icon.png".to_string(),
            download_url: "https://cdn.modrinth.com/sodium.jar".to_string(),
            sha512: None,
        };
        let value = serde_json::to_value(&mod_).unwrap();
        assert!(value.get("sha512").is_none());
        assert_eq!(value["downloadCount"], json!(7));
        assert_eq!(value["modType"], json!("Mod"));
        assert_eq!(
            value["thumbnailUrls"],
            json!(["https://example.invalid/thumb.png"])
        );
        assert_eq!(
            value["modIconUrl"],
            json!("https://example.invalid/icon.png")
        );
        assert_eq!(
            value["downloadUrl"],
            json!("https://cdn.modrinth.com/sodium.jar")
        );
        assert_eq!(value["source"], json!("ModSource.modRinth"));

        let round_tripped: InstalledMod = serde_json::from_value(value).unwrap();
        assert_eq!(round_tripped.download_count, 7);
        assert_eq!(round_tripped.mod_icon_url, mod_.mod_icon_url);
    }

    #[test]
    fn installed_mod_deserializes_with_minimal_fields() {
        let mod_: InstalledMod = serde_json::from_value(json!({
            "id": "abc",
            "source": "ModSource.curseForge",
            "downloadUrl": "https://forgecdn.net/mod.jar"
        }))
        .unwrap();
        assert_eq!(mod_.id, "abc");
        assert_eq!(mod_.source, ModSource::CurseForge);
        assert_eq!(mod_.name, "");
        assert_eq!(mod_.download_count, 0);
        assert!(mod_.thumbnail_urls.is_empty());
        assert_eq!(mod_.sha512, None);

        let hashed = InstalledMod {
            sha512: Some("ab".repeat(64)),
            ..mod_
        };
        let value = serde_json::to_value(&hashed).unwrap();
        assert_eq!(value["sha512"], json!("ab".repeat(64)));
        let round_tripped: InstalledMod = serde_json::from_value(value).unwrap();
        assert_eq!(round_tripped.sha512, hashed.sha512);
    }

    #[test]
    fn a_manifest_entry_keeps_the_word_for_its_type() {
        for (word, content_type) in [
            ("Mod", ModType::Mod),
            ("ResourcePack", ModType::ResourcePack),
            ("ShaderPack", ModType::ShaderPack),
            ("Shader", ModType::ShaderPack),
            ("Unknown", ModType::Mod),
            ("", ModType::Mod),
            ("Plugin", ModType::Mod),
        ] {
            let entry: InstalledMod = serde_json::from_value(json!({
                "id": "abc",
                "source": "ModSource.modRinth",
                "downloadUrl": "https://cdn.modrinth.com/pack.zip",
                "modType": word
            }))
            .unwrap();
            assert_eq!(entry.content_type(), content_type, "{word:?}");
            let rewritten = serde_json::to_value(&entry).unwrap();
            assert_eq!(rewritten["modType"], word);
        }
        let sodium = RecordedType::from(ModType::Mod);
        assert_eq!(serde_json::to_value(sodium).unwrap(), "Mod");
    }

    #[test]
    fn a_provider_file_must_match_every_hash_it_names() {
        let file = |sha1: &str, sha512: Option<String>| UniversalModFile {
            id: None,
            file_name: "mod.jar".to_string(),
            download_url: "https://cdn.modrinth.com/mod.jar".to_string(),
            sha1: sha1.to_string(),
            sha512,
            size: 3,
        };
        let sha1 = file_hash(b"jar");
        let sha512 = Some(sha512_hex(b"jar"));
        assert!(file(&sha1, None).matches(b"jar"));
        assert!(file("", sha512.clone()).matches(b"jar"));
        assert!(file(&sha1, sha512.clone()).matches(b"jar"));
        assert!(!file(&sha1, Some(sha512_hex(b"other"))).matches(b"jar"));
        assert!(!file(&file_hash(b"other"), sha512).matches(b"jar"));
        assert!(!file("", None).matches(b"jar"));
    }
}
