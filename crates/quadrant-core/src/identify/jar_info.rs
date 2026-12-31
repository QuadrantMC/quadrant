//! What a mod's jar says of itself: its name, its version and the game it is
//! for.

use std::path::Path;

use crate::{
    archive::Archive,
    jar::{
        about::{About, Format, MAX_ABOUT, Range},
        ranges,
    },
    models::ModLoader,
};

pub(super) const LITELOADER: &str = "litemod.json";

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

impl JarInfo {
    /// Reads it from the jar at `path`. One that says nothing, or can't be
    /// read, has an empty one.
    pub fn read(path: &Path) -> Self {
        let Ok(mut archive) = Archive::open(path) else {
            return Self::default();
        };
        let mut info = Self::default();
        for format in Format::ALL {
            if archive.has(format.file()) {
                let about = format.read_in(&mut archive).unwrap_or_default();
                info.add(format, about, &mut archive);
            }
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

    fn add(&mut self, format: Format, about: About, archive: &mut Archive) {
        // NeoForge had Forge's file name until Minecraft 1.20.4.
        let is_neoforge = || about.needs.iter().flatten().any(|id| id == "neoforge");
        let loader = match format {
            Format::Fabric => ModLoader::Fabric,
            Format::Quilt => ModLoader::Quilt,
            Format::NeoForge => ModLoader::NeoForge,
            Format::Forge if is_neoforge() => ModLoader::NeoForge,
            Format::Forge | Format::OldForge => ModLoader::Forge,
        };
        if !self.loaders.contains(&loader) {
            self.loaders.push(loader);
        }
        if let Some(own) = about.mods.into_iter().next() {
            self.name.get_or_insert_with(|| own.name().to_string());
            let is_forges = matches!(format, Format::NeoForge | Format::Forge);
            let of_jar = || is_forges.then(|| jar_version(archive)).flatten();
            self.version = self.version.take().or(own.version).or_else(of_jar);
        }
        // A jar for both has the same in Fabric's file.
        if format != Format::Quilt || self.minecraft.is_empty() {
            self.minecraft.extend(about.minecraft);
        }
    }
}

/// The version that a Forge mod means with `${file.jarVersion}`.
fn jar_version(archive: &mut Archive) -> Option<String> {
    let manifest = archive
        .read_up_to("META-INF/MANIFEST.MF", MAX_ABOUT)
        .ok()??;
    let manifest = String::from_utf8_lossy(&manifest);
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
