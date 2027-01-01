//! What an export of a game's folder can have, for the user to pick from, whatever
//! the format is.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    path::{Component, Path, PathBuf},
};

use crate::{
    Result,
    fs::{
        folders::is_partial,
        tree::{Item, Links, Tree},
    },
    game_dir::placed,
    models::ContentKind,
    pack_dir::SYNC_INFO,
};

/// Something that an export can go without, in the order it is offered.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ExportPart {
    /// Memory, the window, arguments for Java, the graphics and where the game
    /// goes by itself.
    Settings,
    /// The path of Java, variables and commands: they may only work on this
    /// computer, and people keep secrets in them.
    Commands,
    /// The world in this folder of `saves`.
    World(String),
    Mods,
    /// The server in the manifest of the modpack whose mods these are. It is
    /// offered by who exports the mods, since it is no file.
    ModpackServer,
    Config,
    ResourcePacks,
    ShaderPacks,
    Screenshots,
    /// Zips of worlds, with those in them that the user leaves out.
    WorldBackups,
    /// Minecraft's own options and the list of servers.
    GameOptions,
    /// Anything else at the top of the game's folder, by its name.
    Other(String),
}

impl ExportPart {
    /// What the file or folder at `path` in the game's folder belongs to.
    /// `None` for what never is in an export.
    fn of(path: &Path) -> Option<Self> {
        let mut names = path.components().filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy()),
            _ => None,
        });
        let (top, inner) = (names.next()?, names.next());
        // What is a modpack's here says nothing of another folder.
        let is_only_here = top == placed::FILE;
        if is_about_the_past(Path::new(&*top)) || is_of_a_crash(&top) || is_only_here {
            return None;
        }
        // A world has its own names for things.
        if top != "saves" && has_accounts(path) {
            return None;
        }
        Some(match (&*top, inner) {
            // What only this computer knows of an applied modpack: a link to the
            // user's cloud, rules, notes, what it was before. And what an
            // interrupted write or install left.
            ("mods", Some(name))
                if name == SYNC_INFO || name.starts_with(".quadrant") || is_unfinished(&name) =>
            {
                return None;
            }
            // An applied modpack's are in the game's own folders too.
            ("mods", Some(name)) if ContentKind::ALL.iter().any(|kind| kind.folder() == name) => {
                return None;
            }
            ("resourcepacks" | "shaderpacks", Some(name))
                if is_partial(&name) || is_unfinished(&name) =>
            {
                return None;
            }
            ("mods", _) => Self::Mods,
            ("saves", Some(world)) => Self::World(world.into_owned()),
            ("config" | "defaultconfigs", _) => Self::Config,
            ("resourcepacks", _) => Self::ResourcePacks,
            ("shaderpacks", _) => Self::ShaderPacks,
            ("screenshots", _) => Self::Screenshots,
            ("backups", _) => Self::WorldBackups,
            ("servers.dat", _) => Self::GameOptions,
            (name, _) if name.starts_with("options") && name.ends_with(".txt") => Self::GameOptions,
            (name, _) => Self::Other(name.to_string()),
        })
    }

    /// Whether most people want it in an export. Not what can be private, what
    /// is set aside, and what mods only keep to be faster.
    pub fn is_usual(&self) -> bool {
        match self {
            Self::Commands | Self::ModpackServer | Self::Screenshots | Self::WorldBackups => false,
            Self::Other(name) => {
                // People sign in to servers with commands.
                let is_private = name == "command_history.txt";
                !is_private && !name.starts_with('.') && !name.starts_with("mods-backup-")
            }
            _ => true,
        }
    }
}

/// Whether `path` in a game folder only tells of games that are over, which no
/// copy needs.
pub(crate) fn is_about_the_past(path: &Path) -> bool {
    path == Path::new("logs") || path == Path::new("crash-reports")
}

fn is_unfinished(name: &str) -> bool {
    name.starts_with('.') && name.ends_with(".tmp") || name.starts_with(".quadrant-install-")
}

/// What Java leaves when it crashes has its command line, or all its memory.
/// Both have the token that the player is signed in with.
pub(crate) fn is_of_a_crash(name: &str) -> bool {
    let starts = [
        "hs_err_pid",
        "replay_pid",
        "core.",
        // OpenJ9's.
        "javacore",
        "heapdump.",
        "Snap.",
        "jitdump.",
    ];
    starts.iter().any(|start| name.starts_with(start))
        || name == "core"
        || name.ends_with(".hprof")
        || name.ends_with(".mdmp")
}

/// Whether `path` is where a mod or another launcher keeps who can play, with
/// what it takes to sign in as them. Essential has `microsoft_accounts.json`
/// for example, and account switchers warn in the name.
fn has_accounts(path: &Path) -> bool {
    /// Mods, pictures, scripts and quests can be about accounts of any kind.
    const HARMLESS: [&str; 5] = ["jar", "zip", "png", "js", "snbt"];
    let names = path.components().map(|part| part.as_os_str());
    let mut names = names.map(|name| name.to_string_lossy());
    let top = names.next().unwrap_or_default().to_lowercase();
    if top == "resourcepacks" || top == "shaderpacks" {
        return false;
    }
    // ReAuth's settings have the tokens, and its jar is called the same.
    let is_known = ["reauth", ".reauth", "launcher_msa_credentials"]
        .iter()
        .any(|start| top.starts_with(start));
    let ending = path.extension().unwrap_or_default().to_string_lossy();
    if HARMLESS.contains(&&*ending.to_lowercase()) {
        return false;
    }
    let says_so = |name: &str| {
        name.contains("accounts") || name.contains("do_not_send") || name == "ias.json"
    };
    is_known || says_so(&top) || names.any(|name| says_so(&name.to_lowercase()))
}

/// A part that an instance has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportChoice {
    pub part: ExportPart,
    /// How much its files take before they are compressed.
    pub bytes: u64,
}

/// A file for an export.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct ExportFile {
    /// Its path in the game's folder, with `/` between the names.
    pub name: String,
    /// Where it is, without links.
    pub source: PathBuf,
    pub bytes: u64,
}

/// Finds which parts `game_folder` has files of. `found` hears of each file, and
/// ends it by failing. This can take a while.
pub fn find_parts(
    game_folder: &Path,
    found: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<ExportChoice>> {
    let mut parts = BTreeMap::new();
    // What can't be read doesn't keep the user from exporting the rest.
    walk(game_folder, true, &|_| true, &mut |path, _, bytes| {
        found()?;
        if let Some(part) = ExportPart::of(path) {
            *parts.entry(part).or_default() += bytes;
        }
        Ok(())
    })?;
    let parts = parts.into_iter();
    Ok(parts
        .map(|(part, bytes)| ExportChoice { part, bytes })
        .collect())
}

/// Finds the files of `parts` in `game_folder`, in the order of their names.
/// `found` hears of each, and ends it by failing.
pub fn find_files(
    game_folder: &Path,
    parts: &BTreeSet<ExportPart>,
    found: &mut dyn FnMut() -> Result<()>,
) -> Result<Vec<ExportFile>> {
    let mut files = Vec::new();
    let is_wanted = |part: &ExportPart| parts.contains(part);
    walk(
        game_folder,
        false,
        &is_wanted,
        &mut |path, source, bytes| {
            found()?;
            let names = path.components().map(|part| part.as_os_str());
            let names: Vec<_> = names.map(|name| name.to_string_lossy()).collect();
            files.push(ExportFile {
                name: names.join("/"),
                source: source.to_path_buf(),
                bytes,
            });
            Ok(())
        },
    )?;
    files.sort();
    // Names that aren't Unicode can become the same one.
    let mut taken = HashSet::new();
    for file in &mut files {
        while !taken.insert(file.name.clone()) {
            file.name.push('_');
        }
    }
    Ok(files)
}

/// Hands `each` every file of the parts that are `wanted`: its path in the
/// game's folder, where it is and its size. Links are followed, since nothing
/// they lead to is in the archive, so an applied modpack's mods are among them.
fn walk(
    game_folder: &Path,
    is_lenient: bool,
    wanted: &dyn Fn(&ExportPart) -> bool,
    each: &mut dyn FnMut(&Path, &Path, u64) -> Result<()>,
) -> Result<()> {
    if !game_folder.is_dir() {
        return Ok(());
    }
    let is_wanted = |path: &Path| match ExportPart::of(path) {
        Some(part) => wanted(&part),
        None => {
            log::debug!("{} is never in an export", path.display());
            false
        }
    };
    let tree = Tree {
        root: game_folder,
        // Which worlds are wanted shows only inside.
        skip: &|path| path != Path::new("saves") && !is_wanted(path),
        never: &[],
        links: Links::Same,
        is_lenient,
    };
    tree.walk(&mut |path, source, item| {
        match item {
            Item::Link(_) => return Ok(false),
            Item::File(bytes) => each(path, source, bytes)?,
            Item::Folder => {}
        }
        Ok(true)
    })
}

#[cfg(test)]
mod tests;
