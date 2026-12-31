//! What a mod's jar says of itself: its name, its version and the game it is
//! for.

use std::path::Path;

use serde_json::Value;

use super::ranges;
use crate::{archive::Archive, models::ModLoader};

const FABRIC: &str = "fabric.mod.json";
const QUILT: &str = "quilt.mod.json";
const FORGE: &str = "META-INF/mods.toml";
const NEOFORGE: &str = "META-INF/neoforge.mods.toml";
const OLD_FORGE: &str = "mcmod.info";
const LITELOADER: &str = "litemod.json";
/// The files that only a mod has, in lowercase.
pub(super) const FILES: [&str; 6] = [
    FABRIC,
    QUILT,
    "meta-inf/mods.toml",
    "meta-inf/neoforge.mods.toml",
    OLD_FORGE,
    LITELOADER,
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct JarInfo {
    pub name: Option<String>,
    pub version: Option<String>,
    /// The loaders it has a file for, in no case an empty promise: a jar
    /// without any may still be a mod of an old Forge.
    pub loaders: Vec<ModLoader>,
    /// The Minecraft versions it asks for, as it writes them.
    minecraft: Vec<Range>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Range {
    Fabric(String),
    Maven(String),
}

impl JarInfo {
    /// Reads it from the jar at `path`. One that says nothing, or can't be
    /// read, has an empty one.
    pub fn read(path: &Path) -> Self {
        let Ok(mut archive) = Archive::open(path) else {
            return Self::default();
        };
        let mut info = Self::default();
        if let Some(text) = text(&mut archive, FABRIC) {
            info.fabric(&text);
        }
        if let Some(text) = text(&mut archive, QUILT) {
            info.quilt(&text);
        }
        for (file, is_neoforge) in [(NEOFORGE, true), (FORGE, false)] {
            if let Some(text) = text(&mut archive, file) {
                info.forge(&text, is_neoforge, &mut archive);
            }
        }
        if let Some(text) = text(&mut archive, OLD_FORGE) {
            info.old_forge(&text);
        }
        if archive.has(LITELOADER) {
            info.loaders.push(ModLoader::LiteLoader);
        }
        info
    }

    /// Whether a pack with `loader` can load it. A jar that doesn't say, and a
    /// pack without a loader, get no objection.
    pub fn suits_loader(&self, loader: ModLoader, minecraft: &str) -> bool {
        if self.loaders.is_empty() || loader == ModLoader::Unknown {
            return true;
        }
        let also = match loader {
            // These load Fabric's mods too.
            ModLoader::Quilt
            | ModLoader::LegacyFabric
            | ModLoader::Ornithe
            | ModLoader::Babric
            | ModLoader::BtaBabric => Some(ModLoader::Fabric),
            // NeoForge began as a Forge of another name.
            ModLoader::NeoForge if minecraft == "1.20.1" => Some(ModLoader::Forge),
            _ => None,
        };
        self.loaders
            .iter()
            .any(|own| *own == loader || Some(*own) == also)
    }

    /// Whether it says that it isn't for this Minecraft version.
    pub fn refuses_minecraft(&self, version: &str) -> bool {
        let allows: Vec<_> = self
            .minecraft
            .iter()
            .map(|range| match range {
                Range::Fabric(predicate) => ranges::fabric_allows(predicate, version),
                Range::Maven(range) => ranges::maven_allows(range, version),
            })
            .collect();
        !allows.is_empty() && allows.iter().all(|allows| *allows == Some(false))
    }

    /// The versions it asks for, for people to read.
    pub fn minecraft(&self) -> Option<String> {
        let texts: Vec<_> = self
            .minecraft
            .iter()
            .map(|(Range::Fabric(text) | Range::Maven(text))| text.as_str())
            .collect();
        (!texts.is_empty()).then(|| texts.join(", "))
    }

    fn named(&mut self, name: Option<&str>, version: Option<&str>) {
        let said = |text: &str| {
            let text = text.trim();
            (!text.is_empty() && !text.contains("${")).then(|| text.chars().take(200).collect())
        };
        if self.name.is_none() {
            self.name = name.and_then(said);
        }
        if self.version.is_none() {
            self.version = version.and_then(said);
        }
    }

    fn fabric(&mut self, text: &str) {
        self.loaders.push(ModLoader::Fabric);
        let Some(mod_) = lenient_json(text) else {
            return;
        };
        self.named(
            mod_["name"].as_str().or(mod_["id"].as_str()),
            mod_["version"].as_str(),
        );
        self.minecraft
            .extend(strings(&mod_["depends"]["minecraft"]).map(Range::Fabric));
    }

    fn quilt(&mut self, text: &str) {
        self.loaders.push(ModLoader::Quilt);
        let Some(mod_) = lenient_json(text) else {
            return;
        };
        let loader = &mod_["quilt_loader"];
        self.named(
            loader["metadata"]["name"]
                .as_str()
                .or(loader["id"].as_str()),
            loader["version"].as_str(),
        );
        // A jar for both has the same in Fabric's file.
        let depends = loader["depends"].as_array().into_iter().flatten();
        if self.minecraft.is_empty() {
            let minecraft = depends.filter(|it| it["id"] == "minecraft");
            self.minecraft.extend(
                minecraft
                    .flat_map(|it| strings(&it["versions"]))
                    .map(Range::Fabric),
            );
        }
    }

    fn forge(&mut self, text: &str, is_neoforge: bool, archive: &mut Archive) {
        let mods: toml::Table = text.parse().unwrap_or_default();
        let tables = |value: Option<&toml::Value>| -> Vec<toml::Table> {
            let list = value.and_then(toml::Value::as_array).into_iter().flatten();
            list.filter_map(|it| it.as_table().cloned()).collect()
        };
        let string = |table: &toml::Table, key: &str| Some(table.get(key)?.as_str()?.to_string());
        let first = tables(mods.get("mods")).into_iter().next();
        let first = first.unwrap_or_default();
        let version = string(&first, "version");
        let version = match version {
            Some(version) if version.contains("${file.jarVersion}") => jar_version(archive),
            version => version,
        };
        let name = string(&first, "displayName").or_else(|| string(&first, "modId"));
        self.named(name.as_deref(), version.as_deref());

        let of_mod = |of_mod: &toml::Value| tables(Some(of_mod));
        let dependencies: Vec<_> = mods
            .get("dependencies")
            .and_then(toml::Value::as_table)
            .into_iter()
            .flat_map(|dependencies| dependencies.values().flat_map(of_mod))
            .collect();
        let needs = |id: &str| {
            dependencies
                .iter()
                .find(|it| string(it, "modId").as_deref() == Some(id))
        };
        // NeoForge had Forge's file name until Minecraft 1.20.4.
        self.loaders
            .push(if is_neoforge || needs("neoforge").is_some() {
                ModLoader::NeoForge
            } else {
                ModLoader::Forge
            });
        let range = needs("minecraft").and_then(|it| string(it, "versionRange"));
        self.minecraft.extend(range.map(Range::Maven));
    }

    fn old_forge(&mut self, text: &str) {
        if !self.loaders.contains(&ModLoader::Forge) {
            self.loaders.push(ModLoader::Forge);
        }
        let Some(info) = lenient_json(text) else {
            return;
        };
        let list = info.as_array().or(info["modList"].as_array());
        if let Some(first) = list.and_then(|list| list.first()) {
            self.named(first["name"].as_str(), first["version"].as_str());
        }
    }
}

fn text(archive: &mut Archive, file: &str) -> Option<String> {
    let bytes = archive.read(file).ok()??;
    let text = String::from_utf8_lossy(&bytes);
    Some(text.trim_start_matches('\u{feff}').to_string())
}

/// Reads JSON that has line breaks within its strings, which the loaders put
/// up with.
fn lenient_json(text: &str) -> Option<Value> {
    serde_json::from_str(&text.replace(|c: char| c.is_control(), " ")).ok()
}

/// A string, or those of a list, any of which will do.
fn strings(value: &Value) -> impl Iterator<Item = String> {
    let list = match value {
        Value::Array(list) => list.as_slice(),
        value => std::slice::from_ref(value),
    };
    list.iter().filter_map(|it| it.as_str().map(String::from))
}

fn jar_version(archive: &mut Archive) -> Option<String> {
    let manifest = text(archive, "META-INF/MANIFEST.MF")?;
    let version = manifest
        .lines()
        .find_map(|line| line.strip_prefix("Implementation-Version:"))?;
    Some(version.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::zip_of;

    fn read(files: &[(&str, &str)]) -> JarInfo {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.jar");
        let files: Vec<_> = files
            .iter()
            .map(|(name, text)| (*name, text.as_bytes()))
            .collect();
        std::fs::write(&path, zip_of(&files)).unwrap();
        JarInfo::read(&path)
    }

    #[test]
    fn a_fabric_mod_says_what_it_is() {
        let info = read(&[(
            "fabric.mod.json",
            "{ \"id\": \"modmenu\", \"name\": \"Mod Menu\", \"version\": \"11.0.3\",
               \"description\": \"Two\nlines\",
               \"depends\": { \"minecraft\": [\"1.21\", \"1.21.1\"] } }",
        )]);
        assert_eq!(info.name.as_deref(), Some("Mod Menu"));
        assert_eq!(info.version.as_deref(), Some("11.0.3"));
        assert_eq!(info.loaders, [ModLoader::Fabric]);
        assert!(!info.refuses_minecraft("1.21.1"));
        assert!(info.refuses_minecraft("1.20.1"));
        assert!(!info.refuses_minecraft("25w10a"), "nobody can tell");
        assert!(info.suits_loader(ModLoader::Quilt, "1.21.1"));
        assert!(!info.suits_loader(ModLoader::Forge, "1.21.1"));
        assert_eq!(info.minecraft().as_deref(), Some("1.21, 1.21.1"));
    }

    #[test]
    fn a_forge_mod_takes_its_version_from_the_jar() {
        let toml = r#"
            modLoader = "javafml"
            [[mods]]
            modId = "jei"
            displayName = "Just Enough Items"
            version = "${file.jarVersion}"
            [[dependencies.jei]]
            modId = "forge"
            [[dependencies.jei]]
            modId = "minecraft"
            versionRange = "[1.20.1, 1.20.2)"
        "#;
        let info = read(&[
            ("META-INF/mods.toml", toml),
            (
                "META-INF/MANIFEST.MF",
                "Manifest-Version: 1.0\r\nImplementation-Version: 15.3\r\n",
            ),
        ]);
        assert_eq!(info.name.as_deref(), Some("Just Enough Items"));
        assert_eq!(info.version.as_deref(), Some("15.3"));
        assert_eq!(info.loaders, [ModLoader::Forge]);
        assert!(info.refuses_minecraft("1.20.2") && !info.refuses_minecraft("1.20.1"));
        assert!(info.suits_loader(ModLoader::NeoForge, "1.20.1"));
        assert!(!info.suits_loader(ModLoader::NeoForge, "1.21.1"));
    }

    #[test]
    fn neoforge_is_told_from_forge_whatever_the_file_is_called() {
        let old = "[[mods]]\nmodId = \"a\"\n[[dependencies.a]]\nmodId = \"neoforge\"";
        assert_eq!(
            read(&[("META-INF/mods.toml", old)]).loaders,
            [ModLoader::NeoForge]
        );
        let both = [
            ("META-INF/mods.toml", "[[mods]]\nmodId = \"a\""),
            ("META-INF/neoforge.mods.toml", "[[mods]]\nmodId = \"a\""),
        ];
        assert_eq!(read(&both).loaders, [ModLoader::NeoForge, ModLoader::Forge]);
    }

    #[test]
    fn a_jar_that_says_nothing_or_nonsense_gets_no_objection() {
        for files in [
            &[("Mod.class", "")][..],
            &[("fabric.mod.json", "not json")],
            &[("META-INF/mods.toml", "= nonsense")],
        ] {
            let info = read(files);
            assert_eq!((info.name.as_ref(), info.minecraft()), (None, None));
            assert!(!info.refuses_minecraft("1.20.1"));
        }
        assert!(read(&[("Mod.class", "")]).suits_loader(ModLoader::Fabric, "1.20.1"));
    }
}
