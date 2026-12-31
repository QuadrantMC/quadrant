//! Switching on what is new of a modpack, in a game that Quadrant starts itself.
//!
//! A resource pack is added to the ones the player uses, and the first shader is
//! chosen where none is. That happens once for each: the record remembers it, so
//! what the player turns off afterwards stays off.

use std::path::Path;

use anyhow::anyhow;
use serde::Deserialize;

use super::{
    GameDir,
    chosen::{INCOMPATIBLE, IRIS, OCULUS, RESOURCE_PACKS, Shaders, escape, read, split},
    placed::{Record, step},
};
use crate::{
    Result,
    archive::Archive,
    fs::{remembered_sha512, write_file_atomically},
    models::{ContentKind, ModLoader},
    pack_dir::lock_packs,
};

/// The game that is about to start.
#[derive(Debug, Clone, Copy)]
pub struct GameVersion<'a> {
    pub minecraft: &'a str,
    pub client_jar: &'a Path,
    pub loader: Option<ModLoader>,
}

impl GameDir {
    /// Switches on the resource packs and the shader of the applied modpack that
    /// never were before. Only while no game runs here, since a game writes its
    /// options when it ends.
    pub fn choose_new_content(&self, mc_folder: &Path, game: GameVersion<'_>) -> Result<()> {
        let is_new = |record: &Record| {
            let mut placed = record.placed.iter();
            placed.any(|placed| !record.chosen_once.contains(&placed.origin))
        };
        if !is_new(&Record::read(&self.root)) {
            return Ok(());
        }
        let _lock = lock_packs(mc_folder)?;
        let mut record = Record::read(&self.root);
        let old = record.clone();
        let (mut resource_packs, mut shaders) = (Vec::new(), Vec::new());
        for placed in &record.placed {
            let there = placed.find(&self.root, remembered_sha512);
            if record.chosen_once.contains(&placed.origin) || !there.is_some_and(|it| it.is_on) {
                continue;
            }
            let Some(file) = placed.file() else { continue };
            let new = (file.name, placed.origin.clone());
            match file.kind {
                Some(ContentKind::ResourcePack) => resource_packs.push(new),
                // Nothing plays shaders without a loader.
                Some(ContentKind::ShaderPack) if game.loader.is_some() => shaders.push(new),
                _ => {}
            }
        }
        let mut result = Ok(());
        if !resource_packs.is_empty() {
            let (names, origins): (Vec<_>, Vec<_>) = resource_packs.into_iter().unzip();
            result = self.use_resource_packs(&names, game);
            if result.is_ok() {
                record.chosen_once.extend(origins);
            }
        }
        if let Some((first, _)) = shaders.first() {
            let chosen = self.use_shader(first, game.loader);
            if chosen.is_ok() {
                let origins = shaders.into_iter().map(|(_, origin)| origin);
                record.chosen_once.extend(origins);
            }
            result = result.and(chosen);
        }
        if record != old {
            record.write(&self.root)?;
        }
        result
    }

    fn use_resource_packs(&self, names: &[String], game: GameVersion<'_>) -> Result<()> {
        let version = VersionFile::of(game.client_jar);
        let format = version.as_ref().and_then(|it| it.pack_version.format());
        // The formats before 1.14 aren't in the game's jar.
        let is_old = format.is_none() && is_before_1_13(game.minecraft);
        let format = format.unwrap_or(Format(4, 0));
        let folder = self.content_folder(ContentKind::ResourcePack);
        let (mut packs, mut incompatible) = (Vec::new(), Vec::new());
        for name in names {
            let pack = match is_old {
                true => name.clone(),
                false => format!("file/{name}"),
            };
            // The game drops a pack for another version that isn't in this list
            // too, and also one that is in it for no reason. The old ones only do
            // the first.
            if is_old || About::of(&folder.join(name)).is_some_and(|it| !it.is_for(format)) {
                incompatible.push(pack.clone());
            }
            packs.push(pack);
        }

        let path = self.root.join("options.txt");
        // Without its version the game takes the file for a very old one.
        let options = read(&path)?.unwrap_or_else(|| match version {
            Some(version) => format!("version:{}\n", version.world_version).into_bytes(),
            None => Vec::new(),
        });
        let with_packs = add_to_list(&options, RESOURCE_PACKS, &packs)?;
        let with_both = add_to_list(&with_packs, INCOMPATIBLE, &incompatible)?;
        if with_both != options {
            step();
            write_file_atomically(path, with_both)?;
        }
        Ok(())
    }

    fn use_shader(&self, name: &str, loader: Option<ModLoader>) -> Result<()> {
        let mut settings = Vec::new();
        for file in [IRIS, OCULUS] {
            let path = self.root.join(file);
            if let Some(raw) = read(&path)? {
                let shaders = Shaders::read(&path)?;
                let has_chosen = shaders.chosen.is_some_and(|chosen| {
                    let folder = self.content_folder(ContentKind::ShaderPack);
                    folder.join(chosen).exists()
                });
                if !shaders.is_on || has_chosen {
                    return Ok(());
                }
                settings.push((path, raw));
            }
        }
        if settings.is_empty() {
            let file = match loader {
                Some(ModLoader::Forge) => OCULUS,
                _ => IRIS,
            };
            settings.push((self.root.join(file), b"enableShaders=true\n".to_vec()));
        }
        for (path, raw) in settings {
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            step();
            write_file_atomically(path, with_line(&raw, b"shaderPack", b'=', &escape(name)))?;
        }
        Ok(())
    }
}

/// `options` with `packs` at the end of the list `key`, where they win over the
/// others. A list that nobody can read fails: what is in it is the player's.
fn add_to_list(options: &[u8], key: &[u8], packs: &[String]) -> Result<Vec<u8>> {
    let mut lines = options.split(|byte| *byte == b'\n');
    let list = lines.find_map(|line| {
        let (name, list) = split(line.trim_ascii_end(), b':')?;
        (name == key).then_some(list)
    });
    let mut list: Vec<String> = match list {
        None | Some(b"") => Vec::new(),
        Some(list) => serde_json::from_slice(list)
            .map_err(|error| anyhow!("options.txt has a list that can't be read: {error}"))?,
    };
    let before = list.len();
    for pack in packs {
        if !list.contains(pack) {
            list.push(pack.clone());
        }
    }
    if list.len() == before {
        return Ok(options.to_vec());
    }
    Ok(with_line(
        options,
        key,
        b':',
        &serde_json::to_string(&list)?,
    ))
}

/// The file with this value for `key`, in the line it had or at the end.
fn with_line(raw: &[u8], key: &[u8], separator: u8, value: &str) -> Vec<u8> {
    let new = [key, &[separator], value.as_bytes()].concat();
    let mut edited = Vec::with_capacity(raw.len() + new.len() + 2);
    let mut has_line = false;
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        let text = line.trim_ascii_end();
        if split(text, separator).is_some_and(|(name, _)| name.trim_ascii() == key) {
            edited.extend(&new);
            edited.extend(&line[text.len()..]);
            has_line = true;
        } else {
            edited.extend(line);
        }
    }
    if !has_line {
        if edited.last().is_some_and(|last| *last != b'\n') {
            edited.push(b'\n');
        }
        edited.extend(new);
        edited.push(b'\n');
    }
    edited
}

/// Until 1.13 `options.txt` has a pack's bare name.
fn is_before_1_13(minecraft: &str) -> bool {
    let mut parts = minecraft.split('.');
    let minor = parts.nth(1).and_then(|minor| minor.parse::<u32>().ok());
    minecraft.starts_with("1.") && minor.is_some_and(|minor| minor < 13)
}

/// The version of resource packs, which has a second part since 65.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Format(u32, u32);

/// What the game's jar says of it.
#[derive(Deserialize)]
struct VersionFile {
    world_version: u32,
    pack_version: PackVersion,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum PackVersion {
    Both(u32),
    Resource {
        resource: u32,
    },
    Split {
        resource_major: u32,
        resource_minor: u32,
    },
    Unknown(serde::de::IgnoredAny),
}

impl PackVersion {
    fn format(&self) -> Option<Format> {
        match *self {
            Self::Both(format) | Self::Resource { resource: format } => Some(Format(format, 0)),
            Self::Split {
                resource_major,
                resource_minor,
            } => Some(Format(resource_major, resource_minor)),
            Self::Unknown(_) => None,
        }
    }
}

impl VersionFile {
    fn of(client_jar: &Path) -> Option<Self> {
        Archive::open(client_jar)
            .and_then(|mut jar| jar.read_json("version.json"))
            .inspect_err(|error| log::debug!("No version in the game's jar: {error:#}"))
            .ok()
    }
}

/// Which versions of the game a resource pack says it is for.
#[derive(Deserialize)]
struct About {
    pack_format: Option<u32>,
    supported_formats: Option<Formats>,
    min_format: Option<Bound>,
    max_format: Option<Bound>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Formats {
    One(u32),
    Between(u32, u32),
    Inclusive {
        min_inclusive: u32,
        max_inclusive: u32,
    },
}

#[derive(Clone, Copy, Deserialize)]
#[serde(untagged)]
enum Bound {
    Major(u32),
    Split(u32, u32),
    OnlyMajor([u32; 1]),
}

impl Bound {
    fn or_minor(self, minor: u32) -> Format {
        match self {
            Self::Major(major) | Self::OnlyMajor([major]) => Format(major, minor),
            Self::Split(major, minor) => Format(major, minor),
        }
    }
}

impl About {
    /// `None` for a pack that doesn't say, which the game doesn't use either.
    fn of(pack: &Path) -> Option<Self> {
        #[derive(Deserialize)]
        struct File {
            pack: About,
        }
        Archive::open(pack)
            .and_then(|mut pack| pack.read_json::<File>("pack.mcmeta"))
            .inspect_err(|error| {
                log::debug!("Can't tell what {} is for: {error:#}", pack.display())
            })
            .ok()
            .map(|file| file.pack)
    }

    /// Goes by the fields that a game of this format knows.
    fn is_for(&self, game: Format) -> bool {
        if game.0 >= 65
            && let (Some(min), Some(max)) = (self.min_format, self.max_format)
        {
            return (min.or_minor(0)..=max.or_minor(u32::MAX)).contains(&game);
        }
        let Some(main) = self.pack_format else {
            return false;
        };
        let supported = match self.supported_formats {
            Some(Formats::One(format)) => format..=format,
            Some(
                Formats::Between(min, max)
                | Formats::Inclusive {
                    min_inclusive: min,
                    max_inclusive: max,
                },
            ) => min..=max,
            None => main..=main,
        };
        // The game goes by the main one alone when the others don't have it.
        if game.0 >= 16 && supported.contains(&main) {
            supported.contains(&game.0)
        } else {
            main == game.0
        }
    }
}

#[cfg(test)]
mod tests;
