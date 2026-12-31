//! The files in which a game keeps which resource packs and which shader are
//! chosen. A pack stays chosen when its file gets another name, and the new ones
//! of a modpack are chosen once.

use std::{collections::HashSet, io::ErrorKind, path::Path};

use crate::{Result, fs::write_file_atomically, models::ContentKind};

/// The settings of the two mods that play shaders, which took over one key.
pub(super) const IRIS: &str = "config/iris.properties";
pub(super) const OCULUS: &str = "config/oculus.properties";

/// Has the game in `root` use the pack `new` wherever it used `old`. Both are
/// files among its packs of this kind.
pub(crate) fn follow_rename(root: &Path, kind: ContentKind, old: &str, new: &str) -> Result<()> {
    match kind {
        ContentKind::ResourcePack => edit(&root.join("options.txt"), |line| {
            let (key, packs) = split(line, b':')?;
            [RESOURCE_PACKS, INCOMPATIBLE]
                .contains(&key)
                .then(|| rename_in_list(packs, old, new))?
                .map(|packs| [key, b":", &packs].concat())
        }),
        ContentKind::ShaderPack => {
            // OptiFine has the same key too.
            for file in [IRIS, OCULUS, "optionsshaders.txt"] {
                edit(&root.join(file), |line| {
                    let (key, pack) = split(line, b'=')?;
                    let is_chosen = key.trim_ascii() == b"shaderPack" && unescape(pack) == old;
                    is_chosen.then(|| [key, b"=", escape(new).as_bytes()].concat())
                })?;
            }
            copy_own_settings(root, old, new)
        }
    }
}

/// What the player set in a shader is in a file named after it, for all three.
fn copy_own_settings(root: &Path, old: &str, new: &str) -> Result<()> {
    let folder = root.join("shaderpacks");
    let (old, new) = (format!("{old}.txt"), folder.join(format!("{new}.txt")));
    if new.exists() {
        return Ok(());
    }
    match std::fs::read(folder.join(old)) {
        Ok(settings) => Ok(write_file_atomically(new, settings)?),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Whether the game in `root` plays with the pack `name`.
pub(super) fn is_chosen(root: &Path, kind: ContentKind, name: &str) -> Result<bool> {
    match kind {
        ContentKind::ResourcePack => {
            let options = read(&root.join("options.txt"))?.unwrap_or_default();
            let packs = list(&options, RESOURCE_PACKS).unwrap_or_default();
            Ok(packs.iter().any(|pack| file_name(pack) == name))
        }
        ContentKind::ShaderPack => {
            let chosen = [IRIS, OCULUS]
                .map(|file| Ok(Shaders::read(&root.join(file))?.is_playing(name)))
                .into_iter()
                .collect::<Result<Vec<_>>>()?;
            Ok(chosen.contains(&true))
        }
    }
}

pub(super) const RESOURCE_PACKS: &[u8] = b"resourcePacks";
/// Those of them that are for another version of the game, which it doesn't use
/// without them being here too.
pub(super) const INCOMPATIBLE: &[u8] = b"incompatibleResourcePacks";

/// What the settings of Iris or Oculus say.
pub(super) struct Shaders {
    pub(super) is_on: bool,
    pub(super) chosen: Option<String>,
}

impl Shaders {
    pub(super) fn read(file: &Path) -> Result<Self> {
        let raw = read(file)?.unwrap_or_default();
        let value = |key: &[u8]| {
            let mut lines = raw.split(|byte| *byte == b'\n').rev();
            let value = lines.find_map(|line| {
                let (name, value) = split(line.trim_ascii_end(), b'=')?;
                (name.trim_ascii() == key).then_some(value)
            });
            value.map(unescape)
        };
        Ok(Self {
            // Neither mod waits for the player to turn shaders on.
            is_on: value(b"enableShaders").is_none_or(|value| value != "false"),
            chosen: value(b"shaderPack").filter(|name| !name.is_empty() && name != "(internal)"),
        })
    }

    fn is_playing(&self, name: &str) -> bool {
        self.is_on && self.chosen.as_deref() == Some(name)
    }
}

/// Replaces the lines of a file that `change` gives another for. A file that
/// isn't there says nothing about packs.
fn edit(path: &Path, change: impl Fn(&[u8]) -> Option<Vec<u8>>) -> Result<()> {
    let Some(raw) = read(path)? else {
        return Ok(());
    };
    let mut edited = Vec::with_capacity(raw.len());
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        let text = line.trim_ascii_end();
        match change(text) {
            Some(new) => {
                edited.extend(new);
                edited.extend(&line[text.len()..]);
            }
            None => edited.extend(line),
        }
    }
    if edited != raw {
        write(path, edited)?;
    }
    Ok(())
}

/// Writes a game's settings. A link stays one, since games can share the file it
/// leads to.
pub(super) fn write(path: &Path, settings: Vec<u8>) -> Result<()> {
    let path = match path.is_symlink() {
        true => path.canonicalize()?,
        false => path.to_path_buf(),
    };
    Ok(write_file_atomically(path, settings)?)
}

pub(super) fn read(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(raw) => Ok(Some(raw)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// The packs that a line of `options` lists. `None` without the line, or with
/// one that nobody can read.
fn list(options: &[u8], key: &[u8]) -> Option<Vec<String>> {
    let mut lines = options.split(|byte| *byte == b'\n');
    lines.find_map(|line| {
        let (name, packs) = split(line.trim_ascii_end(), b':')?;
        (name == key).then(|| serde_json::from_slice(packs).ok())?
    })
}

/// Since 1.13 a pack from the folder has `file/` before its name.
fn file_name(pack: &str) -> &str {
    pack.strip_prefix("file/").unwrap_or(pack)
}

pub(super) fn split(line: &[u8], separator: u8) -> Option<(&[u8], &[u8])> {
    let at = line.iter().position(|byte| *byte == separator)?;
    Some((&line[..at], &line[at + 1..]))
}

fn rename_in_list(packs: &[u8], old: &str, new: &str) -> Option<Vec<u8>> {
    let mut packs: Vec<String> = serde_json::from_slice(packs).ok()?;
    let mut has_changed = false;
    for pack in &mut packs {
        let name = file_name(pack);
        if name == old {
            let before = &pack[..pack.len() - name.len()];
            *pack = format!("{before}{new}");
            has_changed = true;
        }
    }
    let mut seen = HashSet::new();
    packs.retain(|pack| !has_changed || seen.insert(pack.clone()));
    has_changed
        .then(|| serde_json::to_vec(&packs).ok())
        .flatten()
}

/// A value as Java's `Properties` writes it.
pub(super) fn escape(value: &str) -> String {
    let mut escaped = String::new();
    for unit in value.encode_utf16() {
        match char::from_u32(unit.into()) {
            Some(' ') if escaped.is_empty() => escaped.push_str("\\ "),
            Some(c @ (':' | '=' | '#' | '!' | '\\')) => escaped.extend(['\\', c]),
            Some(c @ ' '..='~') => escaped.push(c),
            _ => escaped.push_str(&format!("\\u{unit:04X}")),
        }
    }
    escaped
}

/// What Java's `Properties` reads. Iris also writes what isn't ASCII as it is.
fn unescape(raw: &[u8]) -> String {
    let raw = String::from_utf8_lossy(raw);
    let mut units = Vec::new();
    let mut characters = raw.trim_start().chars();
    while let Some(character) = characters.next() {
        let mut push = |c: char| units.extend(c.encode_utf16(&mut [0; 2]).iter());
        if character != '\\' {
            push(character);
            continue;
        }
        match characters.next() {
            Some('u') => {
                let digits: String = characters.by_ref().take(4).collect();
                units.push(u16::from_str_radix(&digits, 16).unwrap_or(0xfffd));
            }
            Some('t') => push('\t'),
            Some(other) => push(other),
            None => {}
        }
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ContentKind::{ResourcePack, ShaderPack};

    fn after(file: &str, kind: ContentKind, before: &str, old: &str, new: &str) -> String {
        let game = tempfile::tempdir().unwrap();
        let path = game.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, before).unwrap();
        follow_rename(game.path(), kind, old, new).unwrap();
        std::fs::read_to_string(&path).unwrap()
    }

    #[test]
    fn a_chosen_resource_pack_stays_chosen() {
        let options = |old: &str| {
            format!(
                "version:4189\r\nresourcePacks:[\"vanilla\",{old},\"file/B.zip\"]\r\nlastServer:A.zip\r\nincompatibleResourcePacks:[{old}]\r\n"
            )
        };
        for (old, new) in [
            (r#""file/A.zip""#, r#""file/A 2.zip""#),
            (r#""A.zip""#, r#""A 2.zip""#),
        ] {
            let changed = after(
                "options.txt",
                ResourcePack,
                &options(old),
                "A.zip",
                "A 2.zip",
            );
            assert_eq!(changed, options(new));
        }
        let own = "resourcePacks: [ \"file/B.zip\" ]\nresourcePacks:broken";
        assert_eq!(
            after("options.txt", ResourcePack, own, "A.zip", "C.zip"),
            own
        );
    }

    #[test]
    fn a_chosen_shader_stays_chosen_with_its_settings() {
        for file in [
            "config/iris.properties",
            "config/oculus.properties",
            "optionsshaders.txt",
        ] {
            let before = "#Thu\nenableShaders=true\nshaderPack=Комп \\u0416\\: 1.zip\nother=1";
            let changed = after(file, ShaderPack, before, "Комп Ж: 1.zip", "Ж #2.zip");
            let expected = "#Thu\nenableShaders=true\nshaderPack=\\u0416 \\#2.zip\nother=1";
            assert_eq!(changed, expected);
        }
        let other = "shaderPack=Other.zip\n";
        assert_eq!(
            after("optionsshaders.txt", ShaderPack, other, "A", "B"),
            other
        );

        let settings = |game: &Path, name: &str| game.join("shaderpacks").join(name);
        let game = tempfile::tempdir().unwrap();
        std::fs::create_dir(game.path().join("shaderpacks")).unwrap();
        std::fs::write(settings(game.path(), "A.zip.txt"), "SHADOWS=2").unwrap();
        for _ in 0..2 {
            follow_rename(game.path(), ShaderPack, "A.zip", "B.zip").unwrap();
            let copied = std::fs::read(settings(game.path(), "B.zip.txt")).unwrap();
            assert_eq!(copied, b"SHADOWS=2");
            std::fs::write(settings(game.path(), "A.zip.txt"), "SHADOWS=1").unwrap();
        }
    }

    #[test]
    fn java_reads_what_is_written() {
        for value in [" a b", "ComplementaryReimagined_r5.zip", "a=b:c\\d", "Ж🌍"] {
            assert_eq!(unescape(escape(value).as_bytes()), value);
        }
        assert_eq!(escape("🌍"), "\\uD83C\\uDF0D");
    }
}
