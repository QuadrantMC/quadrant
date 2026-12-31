//! Where a modpack keeps its files. Mods are at the top of its folder, since
//! that is what a game's `mods` is made a link to. Resource packs and shaders
//! are in folders of their own there, called as in a game's folder.
//!
//! Older versions put them at the top too. They are found there, and
//! the next change to the modpack moves them.

use std::{
    fmt,
    path::{Path, PathBuf},
};

use super::ModType;
use crate::fs::is_single_path_component;

/// What a game loads besides mods, from a folder of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentKind {
    ResourcePack,
    ShaderPack,
}

impl ContentKind {
    /// In the order every listing reports them.
    pub const ALL: [Self; 2] = [Self::ResourcePack, Self::ShaderPack];

    /// `None` for a type game folders have no folder for.
    pub fn of(mod_type: ModType) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| kind.mod_type() == mod_type)
    }

    pub fn mod_type(self) -> ModType {
        match self {
            Self::ResourcePack => ModType::ResourcePack,
            Self::ShaderPack => ModType::ShaderPack,
        }
    }

    /// What its folder is called, in a game's folder and in a modpack's.
    pub fn folder(self) -> &'static str {
        match self {
            Self::ResourcePack => "resourcepacks",
            Self::ShaderPack => "shaderpacks",
        }
    }
}

/// A file of a modpack: a jar at the top, or a pack in its kind's folder. As
/// text, which is how [`PackItem::File`](crate::modpacks::items::PackItem)
/// names one, it is `Sodium.jar` or `resourcepacks/Faithful.zip`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct FileInPack {
    /// `None` for a mod.
    pub kind: Option<ContentKind>,
    /// Never a path.
    pub name: String,
}

impl FileInPack {
    /// `None` if the name can't be that of a file in a folder.
    pub fn new(mod_type: ModType, name: &str) -> Option<Self> {
        is_single_path_component(name).then(|| Self {
            kind: ContentKind::of(mod_type),
            name: name.to_string(),
        })
    }

    /// Reads what [`Self`] is as text, or a path like that from an archive.
    pub fn read(text: &str) -> Option<Self> {
        let in_folder = text.split_once('/').and_then(|(folder, name)| {
            let mut kinds = ContentKind::ALL.into_iter();
            Some((
                kinds.find(|kind| kind.folder().eq_ignore_ascii_case(folder))?,
                name,
            ))
        });
        match in_folder {
            Some((kind, name)) => Self::new(kind.mod_type(), name),
            None => Self::new(ModType::Mod, text),
        }
    }

    pub fn mod_type(&self) -> ModType {
        self.kind.map_or(ModType::Mod, ContentKind::mod_type)
    }

    /// The folder it belongs into in the modpack's.
    pub fn folder_in(&self, pack_folder: &Path) -> PathBuf {
        match self.kind {
            Some(kind) => pack_folder.join(kind.folder()),
            None => pack_folder.to_path_buf(),
        }
    }

    /// Where it belongs in the modpack's folder.
    pub fn path_in(&self, pack_folder: &Path) -> PathBuf {
        self.folder_in(pack_folder).join(&self.name)
    }

    /// The same for two files that can't both be there on every system.
    pub fn key(&self) -> String {
        self.to_string().to_lowercase()
    }

    /// The same file under another name, which is no path either.
    pub fn renamed(&self, name: String) -> Self {
        Self {
            kind: self.kind,
            name,
        }
    }
}

impl fmt::Display for FileInPack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            Some(kind) => write!(f, "{}/{}", kind.folder(), self.name),
            None => f.write_str(&self.name),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_of_a_pack_is_named_by_its_folder_and_never_leaves_it() {
        for (text, mod_type) in [
            ("Sodium.jar", ModType::Mod),
            ("resourcepacks/Faithful.zip", ModType::ResourcePack),
            ("shaderpacks/Bliss.zip", ModType::ShaderPack),
        ] {
            let file = FileInPack::read(text).unwrap();
            assert_eq!(file.mod_type(), mod_type);
            assert_eq!(file.to_string(), text);
            assert_eq!(
                file.path_in(Path::new("pack")),
                Path::new("pack").join(text)
            );
        }
        assert_eq!(
            FileInPack::read("ShaderPacks/Bliss.zip"),
            FileInPack::read("shaderpacks/Bliss.zip")
        );
        for text in [
            "",
            "..",
            "/etc/passwd",
            "config/a.toml",
            "resourcepacks/",
            "resourcepacks/..",
            "resourcepacks/../a.jar",
            "resourcepacks/deep/a.zip",
            "resourcepacks//etc/passwd",
        ] {
            assert_eq!(FileInPack::read(text), None, "{text:?}");
        }
    }
}
