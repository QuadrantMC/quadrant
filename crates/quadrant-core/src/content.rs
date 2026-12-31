//! The resource packs and shader packs installed in a game directory: listing
//! them, copying them into another game directory, and deleting them.
//!
//! A [`GameDir`] is the Minecraft folder, a Prism Launcher instance's or that of
//! one of Quadrant's own instances, so a location is identified by a string a host can hand back
//! later ([`parse_location_id`]) instead of by a filesystem path.

mod game_settings;
pub(crate) mod switch;
pub(crate) mod updates;

pub use switch::switch_content_files;
pub use updates::{check_content_updates, set_content_rules, update_content_file};

use crate::{
    Result,
    error::ErrorCode,
    fs::{
        folders::{partial_beside, remove_abandoned, remove_any},
        is_single_path_component, write_atomically,
    },
    game_dir::{ContentKind, GameDir},
    models::{ModLoader, ModType},
    on_off::{DiskFile, find_file, read_name, switch_file},
    recently_deleted::{DeletedFiles, DeletedFrom, DeletedKind},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::Metadata,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};
use switch::is_folder_on;

/// Identifier of the Minecraft folder as a content location.
pub const MINECRAFT_LOCATION_ID: &str = "minecraft";

const PRISM_LOCATION_PREFIX: &str = "prism:";
#[cfg(feature = "launcher")]
const INSTANCE_LOCATION_PREFIX: &str = "instance:";

/// One installed resource pack or shader pack, as it sits on disk.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContentFile {
    pub file_name: String,
    /// Size in bytes, `0` for a directory.
    pub size: u64,
    /// Modification time in milliseconds since the epoch, `0` when unknown.
    pub modified: i64,
    pub is_directory: bool,
    /// Whether the game loads it if it is chosen there.
    pub is_on: bool,
}

/// Which launcher owns a content location.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum ContentLocationKind {
    Minecraft,
    Prism,
    /// Quadrant itself, for its own instances.
    #[cfg(feature = "launcher")]
    Instance,
}

/// What one content type holds in a game directory.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContentSection {
    pub mod_type: ModType,
    pub files: Vec<ContentFile>,
}

/// A game directory and everything installed in it, one section per
/// [`ContentKind`] and always in the order of [`ContentKind::ALL`].
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ContentLocation {
    /// [`MINECRAFT_LOCATION_ID`], or the id of an instance that
    /// [`prism_location_id`] or `instance_location_id` made.
    pub id: String,
    pub kind: ContentLocationKind,
    /// Display name, empty for the Minecraft folder so a frontend localizes it.
    pub name: String,
    pub path: String,
    /// What the game there is, where that is known. [`content_location`] leaves
    /// both to whoever knows it.
    pub minecraft_version: Option<String>,
    pub mod_loader: Option<ModLoader>,
    pub sections: Vec<ContentSection>,
}

/// What a [`ContentLocation::id`] points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationRef<'a> {
    Minecraft,
    Prism(&'a str),
    #[cfg(feature = "launcher")]
    Instance(&'a str),
}

/// The location id of a Prism instance.
pub fn prism_location_id(instance_id: &str) -> String {
    format!("{PRISM_LOCATION_PREFIX}{instance_id}")
}

/// The location id of one of Quadrant's own instances.
#[cfg(feature = "launcher")]
pub fn instance_location_id(instance_id: &str) -> String {
    format!("{INSTANCE_LOCATION_PREFIX}{instance_id}")
}

/// Reads a location id, or `None` when it names neither the Minecraft folder
/// nor an instance.
pub fn parse_location_id(id: &str) -> Option<LocationRef<'_>> {
    if id == MINECRAFT_LOCATION_ID {
        return Some(LocationRef::Minecraft);
    }
    #[cfg(feature = "launcher")]
    if let Some(instance_id) = id.strip_prefix(INSTANCE_LOCATION_PREFIX) {
        return (!instance_id.is_empty()).then_some(LocationRef::Instance(instance_id));
    }
    id.strip_prefix(PRISM_LOCATION_PREFIX)
        .filter(|instance_id| !instance_id.is_empty())
        .map(LocationRef::Prism)
}

/// Lists what is installed in one folder, sorted case-insensitively by name. A
/// pack that is off has the name it has while it is on, unless another one with
/// that name is there.
///
/// A folder that is missing or cannot be read is an empty list rather than an
/// error, because a game directory only grows these folders once something is
/// installed into it. Only directories and `.zip` files are kept, which drops
/// the sidecar files a shader loader writes next to a pack.
pub fn list_content_files(dir: &Path, kind: ContentKind) -> Vec<ContentFile> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut files: Vec<ContentFile> = entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            // Through the path, not the entry, so a symlinked pack is measured
            // by what it points at.
            let metadata = entry.path().metadata().ok()?;
            if !is_listed_pack(&file_name, &metadata) {
                return None;
            }
            let is_directory = metadata.is_dir();
            let (name, is_on) = if is_directory {
                (&file_name[..], is_folder_on(&entry.path(), kind))
            } else {
                read_name(&file_name)
            };
            let has_namesake = !is_on && !is_directory && dir.join(name).symlink_metadata().is_ok();
            Some(ContentFile {
                file_name: if has_namesake {
                    file_name
                } else {
                    name.to_string()
                },
                size: if is_directory { 0 } else { metadata.len() },
                modified: modified_millis(&metadata),
                is_directory,
                is_on,
            })
        })
        .collect();

    files.sort_by_key(|file| file.file_name.to_lowercase());
    files
}

/// Whether an entry is a pack at all: a directory or a `.zip`, on or off, never
/// one of the sidecar or dotfiles that sit beside the packs. The single rule behind both
/// what [`list_content_files`] shows and what [`copy_content_files`] accepts.
fn is_listed_pack(file_name: &str, metadata: &Metadata) -> bool {
    let (name, _) = read_name(file_name);
    !name.starts_with('.') && (metadata.is_dir() || name.to_lowercase().ends_with(".zip"))
}

fn modified_millis(metadata: &Metadata) -> i64 {
    metadata
        .modified()
        .ok()
        .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
        .and_then(|since_epoch| i64::try_from(since_epoch.as_millis()).ok())
        .unwrap_or(0)
}

/// Describes a game directory as a content location, with what is installed in
/// it.
pub fn content_location(
    id: &str,
    kind: ContentLocationKind,
    name: &str,
    game_dir: &GameDir,
) -> ContentLocation {
    location(id, kind, name, game_dir, list_content_files)
}

/// The same location without reading the pack folders at all: every section is
/// there with an empty file list, which is what a caller that only needs the
/// location's id, name and path pays for.
pub fn content_location_header(
    id: &str,
    kind: ContentLocationKind,
    name: &str,
    game_dir: &GameDir,
) -> ContentLocation {
    location(id, kind, name, game_dir, |_, _| Vec::new())
}

fn location(
    id: &str,
    kind: ContentLocationKind,
    name: &str,
    game_dir: &GameDir,
    list: impl Fn(&Path, ContentKind) -> Vec<ContentFile>,
) -> ContentLocation {
    ContentLocation {
        id: id.to_string(),
        kind,
        name: name.to_string(),
        path: game_dir.root().to_string_lossy().into_owned(),
        minecraft_version: None,
        mod_loader: None,
        sections: ContentKind::ALL
            .into_iter()
            .map(|kind| ContentSection {
                mod_type: kind.mod_type(),
                files: list(&game_dir.content_folder(kind), kind),
            })
            .collect(),
    }
}

/// Copies the named packs from one folder to another, returning how many were
/// copied.
///
/// Every name is resolved before anything is written, so a bad name anywhere in
/// the batch leaves the destination untouched. Copying is idempotent: an entry
/// that already exists in `to_dir` is replaced rather than refused, and stays on
/// or off there. A new one is what it was. A folder that is replaced can have
/// files of the user's own, so it goes to what was recently deleted from `to`.
pub fn copy_content_files(
    from_dir: &Path,
    to_dir: &Path,
    kind: ContentKind,
    file_names: &[String],
    to: &DeletedFrom,
) -> Result<usize> {
    if is_same_dir(from_dir, to_dir) {
        return Err(anyhow::Error::from(ErrorCode::InvalidRequest));
    }
    let packs = file_names
        .iter()
        .map(|file_name| resolve_pack(from_dir, file_name))
        .collect::<Result<Vec<_>>>()?;

    std::fs::create_dir_all(to_dir)?;
    remove_abandoned(to_dir);
    for (file_name, (source, is_directory)) in file_names.iter().zip(&packs) {
        let there = find_file(to_dir, read_name(file_name).0);
        let new = || to_dir.join(source.file_name().unwrap_or_default());
        let target = there.map_or_else(new, |there| there.path);
        if *is_directory {
            copy_folder_over(source, &target, kind, to)?;
        } else {
            copy_file_atomically(source, &target)?;
        }
    }
    Ok(packs.len())
}

/// Locates one pack to copy, refusing a name that is not a single path
/// component or does not name something [`list_content_files`] would list.
fn resolve_pack(from_dir: &Path, file_name: &str) -> Result<(PathBuf, bool)> {
    if !is_single_path_component(file_name) {
        return Err(anyhow::Error::from(ErrorCode::InvalidRequest));
    }
    let source = find_file(from_dir, file_name)
        .ok_or(ErrorCode::ContentMissing)?
        .path;
    let metadata = source.metadata().map_err(|_| ErrorCode::ContentMissing)?;
    if !is_listed_pack(file_name, &metadata) {
        return Err(anyhow::Error::from(ErrorCode::ContentMissing));
    }
    Ok((source, metadata.is_dir()))
}

/// Moves the named packs of a folder to what was recently deleted.
///
/// Every name is resolved before anything is removed, so a bad name anywhere in
/// the batch leaves the folder untouched. A name that is already gone is
/// skipped rather than refused, so retrying after a partial failure converges
/// on the same folder instead of erroring on what the first run removed.
pub fn delete_content_files(
    from: &DeletedFrom,
    kind: ContentKind,
    dir: &Path,
    file_names: &[String],
) -> Result<DeletedFiles> {
    let packs = file_names
        .iter()
        .filter_map(|file_name| resolve_pack_to_delete(dir, file_name).transpose())
        .collect::<Result<Vec<_>>>()?;

    // A pack linked in from elsewhere is only unlinked: the link moves, and
    // never what it points at.
    Ok(from.put_files(deleted_kind(kind), &packs))
}

fn deleted_kind(kind: ContentKind) -> DeletedKind {
    match kind {
        ContentKind::ResourcePack => DeletedKind::ResourcePack,
        ContentKind::ShaderPack => DeletedKind::ShaderPack,
    }
}

/// Locates one pack to delete, or `None` when nothing by that name is there.
///
/// Kept apart from [`resolve_pack`] because the two disagree on purpose about a
/// name that is missing: copying it is a request that cannot be served, while
/// deleting it is already done.
fn resolve_pack_to_delete(dir: &Path, file_name: &str) -> Result<Option<PathBuf>> {
    if !is_single_path_component(file_name) {
        return Err(anyhow::Error::from(ErrorCode::InvalidRequest));
    }
    let Some(DiskFile { path, .. }) = find_file(dir, file_name) else {
        return Ok(None);
    };
    let link_metadata = path.symlink_metadata()?;
    // Classified by what a link points at, the way the listing shows it, even
    // though it is the link itself that gets removed. A broken link has only
    // its own metadata to go on, which leaves the `.zip` suffix deciding.
    let metadata = path.metadata().unwrap_or(link_metadata);
    if !is_listed_pack(file_name, &metadata) {
        return Err(anyhow::Error::from(ErrorCode::ContentMissing));
    }
    Ok(Some(path))
}

/// Whether both paths name the same folder, so that copying a pack onto itself
/// is caught however each side spells the path.
fn is_same_dir(from_dir: &Path, to_dir: &Path) -> bool {
    match (from_dir.canonicalize(), to_dir.canonicalize()) {
        (Ok(from_dir), Ok(to_dir)) => from_dir == to_dir,
        _ => from_dir == to_dir,
    }
}

fn copy_file_atomically(source: &Path, target: &Path) -> Result<()> {
    let mut reader = std::fs::File::open(source)?;
    write_atomically(target, |file| std::io::copy(&mut reader, file).map(|_| ()))?;
    Ok(())
}

/// Puts a copy of an unzipped pack at `target`. One that is there is deleted from
/// `to` once the copy is whole, and says whether the copy is on, which a folder
/// does by the name of what makes it a pack.
fn copy_folder_over(
    source: &Path,
    target: &Path,
    kind: ContentKind,
    to: &DeletedFrom,
) -> Result<()> {
    let copy = partial_beside(target)?;
    let copied = copy_dir_into(source, &copy).and_then(|()| {
        for marker in ContentKind::ALL.map(switch::marker) {
            let states = switch::folder_state(target, marker);
            if let Some((is_on, _)) = states.zip(switch::folder_state(&copy, marker)) {
                switch_file(&copy, marker, is_on)?;
            }
        }
        let old = match target.symlink_metadata() {
            Ok(_) => Some(to.put_file(deleted_kind(kind), target)?),
            Err(_) => None,
        };
        let placed = std::fs::rename(&copy, target);
        if let (Err(_), Some(old)) = (&placed, old) {
            to.put_back(&old)?;
        }
        Ok(placed?)
    });
    if copied.is_err() {
        let _ = remove_any(&copy);
    }
    copied
}

/// Copies what is in the folder `source` into `target`, over what is there.
pub(crate) fn copy_dir_into(source: &Path, target: &Path) -> Result<()> {
    std::fs::create_dir_all(target)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        // A link inside a pack can point anywhere on disk, and following it
        // would copy whatever it reaches into the other game directory.
        if file_type.is_symlink() {
            log::warn!(
                "Skipping symlinked entry \"{}\" while copying a pack",
                entry.path().display()
            );
            continue;
        }
        let entry_target = target.join(entry.file_name());
        if file_type.is_dir() {
            copy_dir_into(&entry.path(), &entry_target)?;
        } else {
            std::fs::copy(entry.path(), &entry_target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recently_deleted::RecentlyDeleted;

    fn list(dir: &Path) -> Vec<ContentFile> {
        list_content_files(dir, ContentKind::ResourcePack)
    }

    /// Copies resource packs into the folder of packs of the game around it.
    fn copy(from_dir: &Path, to_dir: &Path, file_names: &[String]) -> Result<usize> {
        let to = DeletedFrom::minecraft(to_dir.parent().unwrap());
        copy_content_files(from_dir, to_dir, ContentKind::ResourcePack, file_names, &to)
    }

    /// How many went.
    fn delete(dir: &Path, file_names: &[String]) -> Result<usize> {
        let from = DeletedFrom::minecraft(dir.parent().unwrap());
        let done = delete_content_files(&from, ContentKind::ResourcePack, dir, file_names)?;
        assert!(done.failed.is_empty());
        let mut kinds = done.deleted.iter().map(|item| item.kind);
        assert!(kinds.all(|kind| kind == DeletedKind::ResourcePack));
        Ok(done.deleted.len())
    }

    use tempfile::{TempDir, tempdir};

    fn names(files: &[ContentFile]) -> Vec<&str> {
        files.iter().map(|file| file.file_name.as_str()).collect()
    }

    fn names_of(dir: &Path) -> Vec<String> {
        list(dir).into_iter().map(|file| file.file_name).collect()
    }

    fn pack_folders() -> (TempDir, PathBuf, PathBuf) {
        let dir = tempdir().unwrap();
        let from_dir = dir.path().join("minecraft").join("resourcepacks");
        let to_dir = dir.path().join("instance").join("resourcepacks");
        std::fs::create_dir_all(&from_dir).unwrap();
        (dir, from_dir, to_dir)
    }

    #[test]
    fn list_content_files_keeps_packs_and_drops_everything_else() {
        let dir = tempdir().unwrap();
        let packs = dir.path().join("resourcepacks");
        std::fs::create_dir_all(packs.join("Unzipped Pack")).unwrap();
        std::fs::create_dir_all(packs.join(".cache")).unwrap();
        std::fs::write(packs.join("zebra.zip"), "1234").unwrap();
        std::fs::write(packs.join("Alpha.ZIP"), "12").unwrap();
        std::fs::write(packs.join("Foo.zip.txt"), "options").unwrap();
        std::fs::write(packs.join(".hidden.zip"), "hidden").unwrap();
        std::fs::write(packs.join("readme.md"), "notes").unwrap();

        let files = list(&packs);

        assert_eq!(names(&files), ["Alpha.ZIP", "Unzipped Pack", "zebra.zip"]);
        assert_eq!(files[0].size, 2);
        assert!(!files[0].is_directory);
        assert!(files[0].modified > 0);
        assert_eq!(files[1].size, 0);
        assert!(files[1].is_directory);
    }

    #[test]
    fn list_content_files_treats_a_missing_folder_as_empty() {
        let dir = tempdir().unwrap();
        assert!(list(&dir.path().join("shaderpacks")).is_empty());
        // A file where the folder should be is unreadable as a directory.
        let file = dir.path().join("resourcepacks");
        std::fs::write(&file, "not a folder").unwrap();
        assert!(list(&file).is_empty());
    }

    #[test]
    fn content_location_reads_one_section_per_pack_type() {
        let dir = tempdir().unwrap();
        let game_dir = dir.path().join("minecraft");
        std::fs::create_dir_all(game_dir.join("resourcepacks")).unwrap();
        std::fs::create_dir_all(game_dir.join("shaderpacks")).unwrap();
        std::fs::write(game_dir.join("resourcepacks").join("pack.zip"), "pack").unwrap();
        std::fs::write(game_dir.join("shaderpacks").join("shader.zip"), "shader").unwrap();

        let location = content_location(
            MINECRAFT_LOCATION_ID,
            ContentLocationKind::Minecraft,
            "",
            &GameDir::minecraft(&game_dir),
        );

        assert_eq!(location.id, MINECRAFT_LOCATION_ID);
        assert_eq!(location.kind, ContentLocationKind::Minecraft);
        assert_eq!(location.name, "");
        assert_eq!(location.path, game_dir.to_string_lossy());
        assert_eq!(
            location
                .sections
                .iter()
                .map(|section| section.mod_type)
                .collect::<Vec<_>>(),
            [ModType::ResourcePack, ModType::ShaderPack]
        );
        assert_eq!(names(&location.sections[0].files), ["pack.zip"]);
        assert_eq!(names(&location.sections[1].files), ["shader.zip"]);

        let header = content_location_header(
            MINECRAFT_LOCATION_ID,
            ContentLocationKind::Minecraft,
            "",
            &GameDir::minecraft(&game_dir),
        );

        assert_eq!(header.path, location.path);
        assert!(
            header
                .sections
                .iter()
                .all(|section| section.files.is_empty())
        );
        assert_eq!(header.sections.len(), 2);
    }

    #[test]
    fn a_section_serializes_its_type_the_way_the_frontend_reads_it() {
        let section = ContentSection {
            mod_type: ModType::ShaderPack,
            files: Vec::new(),
        };
        assert_eq!(
            serde_json::to_value(&section).unwrap(),
            serde_json::json!({ "modType": "ShaderPack", "files": [] })
        );
    }

    #[test]
    fn location_ids_round_trip() {
        assert_eq!(
            parse_location_id(MINECRAFT_LOCATION_ID),
            Some(LocationRef::Minecraft)
        );
        for instance_id in ["alpha", "1.21.1: Fabric", "../escape"] {
            assert_eq!(
                parse_location_id(&prism_location_id(instance_id)),
                Some(LocationRef::Prism(instance_id))
            );
        }
        #[cfg(feature = "launcher")]
        assert_eq!(
            parse_location_id(&instance_location_id("alpha")),
            Some(LocationRef::Instance("alpha"))
        );
        #[cfg(not(feature = "launcher"))]
        assert_eq!(parse_location_id("instance:alpha"), None);
        for id in [
            "",
            "instance:",
            "prism",
            "prism:",
            "Minecraft",
            "minecraft:alpha",
        ] {
            assert_eq!(parse_location_id(id), None, "{id:?}");
        }
    }

    #[test]
    fn copy_content_files_copies_zips_and_folders_into_a_new_folder() {
        let (_dir, from_dir, to_dir) = pack_folders();
        let zip: Vec<u8> = (0..=255u8).cycle().take(5000).collect();
        std::fs::write(from_dir.join("Faithful.zip"), &zip).unwrap();
        let assets = from_dir.join("Unzipped").join("assets").join("minecraft");
        std::fs::create_dir_all(&assets).unwrap();
        std::fs::write(from_dir.join("Unzipped").join("pack.mcmeta"), "meta").unwrap();
        std::fs::write(assets.join("grass.png"), "png").unwrap();

        let copied = copy(
            &from_dir,
            &to_dir,
            &["Faithful.zip".to_string(), "Unzipped".to_string()],
        )
        .unwrap();

        assert_eq!(copied, 2);
        assert_eq!(std::fs::read(to_dir.join("Faithful.zip")).unwrap(), zip);
        assert_eq!(
            std::fs::read_to_string(to_dir.join("Unzipped").join("pack.mcmeta")).unwrap(),
            "meta"
        );
        assert_eq!(
            std::fs::read_to_string(
                to_dir
                    .join("Unzipped")
                    .join("assets")
                    .join("minecraft")
                    .join("grass.png")
            )
            .unwrap(),
            "png"
        );
        // The temp file the zip was streamed through is gone.
        assert_eq!(names(&list(&to_dir)), ["Faithful.zip", "Unzipped"]);
        assert_eq!(std::fs::read_dir(&to_dir).unwrap().count(), 2);
    }

    #[test]
    fn copying_the_same_packs_again_overwrites_the_destination() {
        let (_dir, from_dir, to_dir) = pack_folders();
        std::fs::write(from_dir.join("pack.zip"), "new").unwrap();
        std::fs::create_dir_all(from_dir.join("folder")).unwrap();
        std::fs::write(from_dir.join("folder").join("pack.mcmeta"), "new").unwrap();
        std::fs::create_dir_all(to_dir.join("folder")).unwrap();
        std::fs::write(to_dir.join("pack.zip"), "stale and much longer").unwrap();
        std::fs::write(to_dir.join("folder").join("pack.mcmeta"), "stale").unwrap();
        std::fs::write(to_dir.join("folder").join("extra.png"), "stale").unwrap();

        let file_names = ["pack.zip".to_string(), "folder".to_string()];
        assert_eq!(copy(&from_dir, &to_dir, &file_names).unwrap(), 2);
        assert_eq!(copy(&from_dir, &to_dir, &file_names).unwrap(), 2);

        assert_eq!(
            std::fs::read_to_string(to_dir.join("pack.zip")).unwrap(),
            "new"
        );
        assert_eq!(
            std::fs::read_to_string(to_dir.join("folder").join("pack.mcmeta")).unwrap(),
            "new"
        );
        // Nor is anything left of the old one, in there or beside it.
        assert!(!to_dir.join("folder").join("extra.png").exists());
        assert_eq!(std::fs::read_dir(&to_dir).unwrap().count(), 2);

        // What the user had changed in it can be put back.
        let deleted = RecentlyDeleted::of(to_dir.parent().unwrap());
        let first = deleted.list().pop().unwrap();
        assert_eq!(first.kind, DeletedKind::ResourcePack);
        let back = deleted.restore(&first.id).unwrap().path;
        assert_eq!(back, to_dir.join("folder (2)"));
        assert!(back.join("extra.png").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn what_a_crash_has_left_of_a_copy_goes_with_a_later_one() {
        use std::time::{Duration, SystemTime};

        let (_dir, from_dir, to_dir) = pack_folders();
        std::fs::write(from_dir.join("pack.zip"), "new").unwrap();
        let [old, new] = ["old", "new"].map(|name| to_dir.join(format!(".quadrant-{name}.part")));
        for folder in [&old, &new] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let days_ago = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
        let zip = to_dir.join(".pack.zip.12.0.tmp");
        let own = to_dir.join(".mine.tmp");
        for file in [&zip, &own] {
            std::fs::write(file, "half").unwrap();
        }
        for path in [&old, &zip, &own] {
            let file = std::fs::File::open(path).unwrap();
            file.set_modified(days_ago).unwrap();
        }

        copy(&from_dir, &to_dir, &["pack.zip".to_string()]).unwrap();

        assert!(!old.exists() && !zip.exists());
        // Another Quadrant may be at the new one, and one isn't Quadrant's.
        assert!(new.exists() && own.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_folder_gives_way_to_a_copy_and_keeps_its_own_files() {
        let (dir, from_dir, to_dir) = pack_folders();
        let mine = dir.path().join("mine");
        for (folder, text) in [(from_dir.join("Pack"), "new"), (mine.clone(), "mine")] {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("pack.mcmeta"), text).unwrap();
        }
        std::fs::create_dir_all(&to_dir).unwrap();
        std::os::unix::fs::symlink(&mine, to_dir.join("Pack")).unwrap();

        copy(&from_dir, &to_dir, &["Pack".to_string()]).unwrap();

        let read = |folder: PathBuf| std::fs::read_to_string(folder.join("pack.mcmeta")).unwrap();
        assert_eq!(read(to_dir.join("Pack")), "new");
        assert_eq!(read(mine), "mine");
    }

    #[test]
    fn a_folder_that_is_there_stays_on_or_off() {
        for (from, to) in [("", ".disabled"), (".disabled", "")] {
            let (_dir, from_dir, to_dir) = pack_folders();
            let marker = |state| format!("Unzipped/pack.mcmeta{state}");
            for (dir, state, text) in [(&from_dir, from, "new"), (&to_dir, to, "old")] {
                std::fs::create_dir_all(dir.join("Unzipped")).unwrap();
                std::fs::write(dir.join(marker(state)), text).unwrap();
            }

            copy(&from_dir, &to_dir, &["Unzipped".to_string()]).unwrap();

            assert_eq!(list(&to_dir)[0].is_on, to.is_empty());
            assert_eq!(
                std::fs::read_to_string(to_dir.join(marker(to))).unwrap(),
                "new"
            );
            assert!(!to_dir.join(marker(from)).exists());
        }
    }

    #[test]
    fn copy_content_files_rejects_unsafe_names_before_writing_anything() {
        let (_dir, from_dir, to_dir) = pack_folders();
        std::fs::write(from_dir.join("good.zip"), "pack").unwrap();
        let absolute = if cfg!(windows) {
            "C:\\windows\\system32"
        } else {
            "/etc/passwd"
        };

        for file_name in ["../escape", "a/b", absolute, "", ".", ".."] {
            let file_names = ["good.zip".to_string(), file_name.to_string()];
            assert!(
                copy(&from_dir, &to_dir, &file_names)
                    .unwrap_err()
                    .to_string()
                    .contains("errorInvalidRequest"),
                "{file_name:?}"
            );
            assert!(!to_dir.exists(), "{file_name:?}");
        }
    }

    #[test]
    fn copy_content_files_refuses_names_that_are_not_installed_packs() {
        let (_dir, from_dir, to_dir) = pack_folders();
        std::fs::write(from_dir.join("good.zip"), "pack").unwrap();
        std::fs::write(from_dir.join("Foo.zip.txt"), "options").unwrap();
        std::fs::write(from_dir.join(".hidden.zip"), "hidden").unwrap();

        for file_name in ["ghost.zip", "Foo.zip.txt", ".hidden.zip"] {
            let file_names = ["good.zip".to_string(), file_name.to_string()];
            assert!(
                copy(&from_dir, &to_dir, &file_names)
                    .unwrap_err()
                    .to_string()
                    .contains("errorContentMissing"),
                "{file_name:?}"
            );
            assert!(!to_dir.exists(), "{file_name:?}");
        }
    }

    #[test]
    fn copy_content_files_refuses_a_copy_into_the_source_folder() {
        let (_dir, from_dir, _to_dir) = pack_folders();
        std::fs::write(from_dir.join("pack.zip"), "pack").unwrap();
        let file_names = ["pack.zip".to_string()];

        for to_dir in [from_dir.clone(), from_dir.join("..").join("resourcepacks")] {
            assert!(
                copy(&from_dir, &to_dir, &file_names)
                    .unwrap_err()
                    .to_string()
                    .contains("errorInvalidRequest"),
                "{}",
                to_dir.display()
            );
        }
    }

    #[test]
    fn delete_content_files_removes_packs_and_counts_what_it_removed() {
        let (_dir, dir, _to_dir) = pack_folders();
        std::fs::write(dir.join("Faithful.zip"), "pack").unwrap();
        std::fs::create_dir_all(dir.join("Unzipped").join("assets")).unwrap();
        std::fs::write(dir.join("Unzipped").join("pack.mcmeta"), "meta").unwrap();
        std::fs::write(dir.join("keep.zip"), "kept").unwrap();

        let file_names = ["Faithful.zip".to_string(), "Unzipped".to_string()];
        assert_eq!(delete(&dir, &file_names).unwrap(), 2);
        assert_eq!(names(&list(&dir)), ["keep.zip"]);

        // A second run has nothing left to remove and says so.
        assert_eq!(delete(&dir, &file_names).unwrap(), 0);
        assert_eq!(names(&list(&dir)), ["keep.zip"]);
    }

    /// A folder that may not be changed can't be moved out of where it is.
    #[cfg(unix)]
    #[test]
    fn a_pack_that_cant_go_keeps_none_of_the_others() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempdir().unwrap();
        let packs = dir.path().join("resourcepacks");
        std::fs::create_dir_all(packs.join("Kept")).unwrap();
        for name in ["A.zip", "B.zip"] {
            std::fs::write(packs.join(name), name).unwrap();
        }
        let allow = |mode| {
            let mode = std::fs::Permissions::from_mode(mode);
            std::fs::set_permissions(packs.join("Kept"), mode).unwrap();
        };
        allow(0o555);
        let from = DeletedFrom::minecraft(dir.path());
        let names = ["A.zip", "Kept", "B.zip"].map(str::to_string);
        let done = delete_content_files(&from, ContentKind::ResourcePack, &packs, &names).unwrap();
        allow(0o755);

        let gone: Vec<_> = done.deleted.iter().map(|item| &item.name[..]).collect();
        assert_eq!(gone, ["A.zip", "B.zip"]);
        let failed: Vec<_> = done.failed.iter().map(|(name, _)| &name[..]).collect();
        assert_eq!(failed, ["Kept"]);
        assert_eq!(names_of(&packs), ["Kept"]);
    }

    #[test]
    fn delete_content_files_skips_names_that_are_already_gone() {
        let (_dir, dir, _to_dir) = pack_folders();
        std::fs::write(dir.join("keep.zip"), "kept").unwrap();

        assert_eq!(delete(&dir, &["ghost.zip".to_string()]).unwrap(), 0);
        assert_eq!(names(&list(&dir)), ["keep.zip"]);
    }

    #[test]
    fn delete_content_files_refuses_anything_that_is_not_an_installed_pack() {
        let (_dir, dir, _to_dir) = pack_folders();
        std::fs::write(dir.join("good.zip"), "pack").unwrap();
        std::fs::write(dir.join("Foo.zip.txt"), "options").unwrap();
        std::fs::write(dir.join("options.txt"), "settings").unwrap();
        std::fs::write(dir.join(".hidden.zip"), "hidden").unwrap();

        for file_name in ["Foo.zip.txt", "options.txt", ".hidden.zip"] {
            let file_names = ["good.zip".to_string(), file_name.to_string()];
            assert!(
                delete(&dir, &file_names)
                    .unwrap_err()
                    .to_string()
                    .contains("errorContentMissing"),
                "{file_name:?}"
            );
            assert!(dir.join(file_name).exists(), "{file_name:?}");
            assert!(dir.join("good.zip").exists(), "{file_name:?}");
        }
    }

    #[test]
    fn delete_content_files_rejects_unsafe_names_before_removing_anything() {
        let (_dir, dir, _to_dir) = pack_folders();
        std::fs::write(dir.join("good.zip"), "pack").unwrap();
        let outside = dir.join("..").join("secrets.zip");
        std::fs::write(&outside, "secrets").unwrap();
        let absolute = if cfg!(windows) {
            "C:\\windows\\system32"
        } else {
            "/etc/passwd"
        };

        for file_name in ["../secrets.zip", "a/b", absolute, "", ".", ".."] {
            let file_names = ["good.zip".to_string(), file_name.to_string()];
            assert!(
                delete(&dir, &file_names)
                    .unwrap_err()
                    .to_string()
                    .contains("errorInvalidRequest"),
                "{file_name:?}"
            );
            assert!(dir.join("good.zip").exists(), "{file_name:?}");
            assert!(outside.exists(), "{file_name:?}");
        }
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn delete_content_files_unlinks_a_linked_pack_without_touching_its_target() {
        let (temp_dir, dir, _to_dir) = pack_folders();
        let elsewhere = temp_dir.path().join("elsewhere");
        std::fs::create_dir_all(elsewhere.join("assets")).unwrap();
        std::fs::write(elsewhere.join("pack.mcmeta"), "meta").unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join("Linked")).unwrap();

        assert_eq!(delete(&dir, &["Linked".to_string()]).unwrap(), 1);
        assert!(list(&dir).is_empty());
        assert!(elsewhere.join("pack.mcmeta").exists());
    }
}
