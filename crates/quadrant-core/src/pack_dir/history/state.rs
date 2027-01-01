//! What a point knows of a modpack: everything it takes to make it that again.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs::Metadata,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};

use super::super::{LEGACY_MANIFEST, MANIFEST, MISSING_FILES, PackDir, parse_manifest};
use crate::{
    Result,
    models::{FileInPack, InstalledModpack, SyncInfo},
    on_off::read_name,
    pack_dir::files::{content_files, pack_files},
    rules,
};

#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub(super) struct State {
    /// As the file had it, like what follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    pub files: Vec<KeptFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<SyncInfo>,
}

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct KeptFile {
    /// In the modpack's folder, as [`FileInPack`] has it as text, with what it
    /// has after its name while it is off.
    pub path: String,
    #[serde(flatten)]
    pub content: Content,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) enum Content {
    Kept(Kept),
    /// The user made it a link, to this.
    Link(String),
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) struct Kept {
    /// The name of the file that has it.
    pub id: String,
    pub size: u64,
    /// When the modpack's file was changed last, in nanoseconds since 1970.
    pub modified: u64,
    /// The same of the file that has it, which can be an older one.
    pub kept_modified: u64,
    /// As the manifest had it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
}

/// What becomes of the tie to the cloud copy.
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub(super) enum Link {
    /// It is the same modpack, and this an edit of it.
    Stays,
    /// It was made another one since, whose cloud copy this must not reach.
    Becomes(Option<SyncInfo>),
}

/// A file in a modpack's folder as it is now.
pub(super) struct There {
    pub path: String,
    pub on_disk: PathBuf,
    pub content: ContentThere,
}

pub(super) enum ContentThere {
    File { size: u64, modified: u64 },
    Link(String),
}

/// What can be told of a modpack at some point without opening its files.
#[derive(Debug)]
pub(crate) struct Seen {
    pub manifest: Option<InstalledModpack>,
    pub files: Vec<SeenFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct SeenFile {
    /// Its path, by the name it has while it is on.
    pub name: String,
    pub is_on: bool,
    /// The same for the same content.
    pub content: String,
}

pub(super) fn modified(about: &Metadata) -> std::io::Result<u64> {
    let since = about.modified()?.duration_since(UNIX_EPOCH);
    Ok(since.map_or(0, |since| since.as_nanos().try_into().unwrap_or(u64::MAX)))
}

/// The text of a file, if it is there.
pub(super) fn text(path: &Path) -> std::io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// What `pack` keeps besides its files.
pub(super) fn texts(pack: &PackDir) -> Result<State> {
    let folder = pack.path();
    let manifest = match text(&folder.join(MANIFEST))? {
        None => text(&folder.join(LEGACY_MANIFEST))?,
        manifest => manifest,
    };
    Ok(State {
        manifest,
        files: Vec::new(),
        rules: text(&folder.join(rules::FILE))?,
        missing: text(&folder.join(MISSING_FILES))?,
        link: pack.sync_info(),
    })
}

impl State {
    pub fn read_manifest(&self) -> Option<InstalledModpack> {
        parse_manifest(self.manifest.as_ref()?.as_bytes(), "").ok()
    }

    /// Where its links lead.
    pub fn links(&self) -> impl Iterator<Item = &str> {
        self.files.iter().filter_map(|file| match &file.content {
            Content::Link(to) => Some(&**to),
            Content::Kept(_) => None,
        })
    }

    pub fn is_empty(&self) -> bool {
        self.manifest.is_none() && self.files.is_empty()
    }

    /// Whether no change lies between the two. What was decided about updates is
    /// none.
    pub fn is_same(&self, other: &Self) -> bool {
        self.seen().is_same(&other.seen())
    }

    pub fn seen(&self) -> Seen {
        let files = self.files.iter().map(|file| {
            let (name, is_on) = read_name(&file.path);
            SeenFile {
                name: name.to_string(),
                is_on,
                content: match &file.content {
                    Content::Kept(kept) => kept.id.clone(),
                    Content::Link(to) => link_content(to),
                },
            }
        });
        Seen {
            manifest: self.read_manifest(),
            files: files.collect(),
        }
    }
}

impl KeptFile {
    /// The name of the file that has its content.
    pub fn into_id(self) -> Option<String> {
        match self.content {
            Content::Kept(kept) => Some(kept.id),
            Content::Link(_) => None,
        }
    }

    /// Where it belongs in `folder`, unless that is nowhere a modpack has files.
    pub fn place_in(&self, folder: &Path) -> Option<PathBuf> {
        Some(FileInPack::read(&self.path)?.path_in(folder))
    }
}

impl Seen {
    pub fn is_same(&self, other: &Self) -> bool {
        let contents = |seen: &Self| seen.manifest.as_ref().map(InstalledModpack::contents);
        let files = |seen: &Self| seen.files.iter().cloned().collect::<BTreeSet<_>>();
        contents(self) == contents(other) && files(self) == files(other)
    }
}

/// What files have in common that are the same one, on or off, unless somebody
/// takes care to hide a change.
type Mark = (String, u64, u64);

fn mark(path: &str, size: u64, modified: u64) -> Mark {
    (read_name(path).0.to_lowercase(), size, modified)
}

/// The contents that are kept of the files of `states`, by what a file that is
/// there shows.
pub(super) struct Known<'a>(HashMap<Mark, &'a Kept>);

impl<'a> Known<'a> {
    pub fn of(states: impl Iterator<Item = &'a State>) -> Self {
        let mut known = HashMap::new();
        for file in states.flat_map(|state| &state.files) {
            if let Content::Kept(kept) = &file.content {
                // A file that was put back has the time of the one that was kept.
                for modified in [kept.modified, kept.kept_modified] {
                    let mark = mark(&file.path, kept.size, modified);
                    known.entry(mark).or_insert(kept);
                }
            }
        }
        Self(known)
    }

    /// The contents of this size that a file of this name had, each once.
    pub fn alike(&self, there: &There) -> impl Iterator<Item = &'a Kept> {
        let name = read_name(&there.path).0.to_lowercase();
        let alike = self.0.iter().filter(|((of, size, _), _)| {
            let is_size =
                matches!(&there.content, ContentThere::File { size: it, .. } if it == size);
            is_size && *of == name
        });
        let alike: BTreeMap<_, _> = alike.map(|(_, kept)| (&*kept.id, *kept)).collect();
        alike.into_values()
    }

    pub fn find(&self, there: &There) -> Option<&'a Kept> {
        match there.content {
            ContentThere::File { size, modified } => {
                self.0.get(&mark(&there.path, size, modified)).copied()
            }
            ContentThere::Link(_) => None,
        }
    }
}

impl There {
    /// What it is, as `kept` if it has that content.
    pub fn seen(&self, kept: Option<&Kept>) -> SeenFile {
        let (name, is_on) = read_name(&self.path);
        let content = match &self.content {
            ContentThere::Link(to) => link_content(to),
            ContentThere::File { size, modified } => {
                kept.map_or_else(|| format!("{size} {modified}"), |kept| kept.id.clone())
            }
        };
        SeenFile {
            name: name.to_string(),
            is_on,
            content,
        }
    }
}

fn link_content(to: &str) -> String {
    format!("-> {to}")
}

/// The files of the modpack in `folder` whose manifest is `manifest`.
pub(super) fn files_there(
    folder: &Path,
    manifest: Option<&InstalledModpack>,
) -> Result<Vec<There>> {
    let mods = manifest.map_or(&[][..], |manifest| &manifest.mods);
    let mut files = pack_files(folder)?;
    for more in content_files(folder, mods)? {
        if files.iter().all(|file| file.path != more.path) {
            files.push(more);
        }
    }
    let mut there = Vec::new();
    for file in files {
        let about = match file.path.symlink_metadata() {
            Ok(about) => about,
            // Gone meanwhile, or its name is no Unicode, which no list shows.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error.into()),
        };
        let parts = file.path.strip_prefix(folder)?.iter();
        let parts: Vec<_> = parts.map(|part| part.to_string_lossy()).collect();
        there.push(There {
            path: parts.join("/"),
            content: if about.is_symlink() {
                ContentThere::Link(file.path.read_link()?.to_string_lossy().into_owned())
            } else {
                ContentThere::File {
                    size: about.len(),
                    modified: modified(&about)?,
                }
            },
            on_disk: file.path,
        });
    }
    there.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(there)
}
