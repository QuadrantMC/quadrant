//! The programs an installer of Forge or NeoForge runs to make the patched
//! game out of Mojang's.
//!
//! They work in a folder of their own that looks like the shared one, and what
//! they made goes to the libraries once all of them are done. So a cancelled
//! install leaves nothing there.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context as _, anyhow};
use serde::Deserialize;
use sha1::Sha1;

use super::{archive, record::Record};
use crate::{
    Result,
    error::ErrorCode,
    launcher::{
        files::{self, Check, OnTransfer},
        java::{self, Java},
        library::{Library, MavenName},
        natives::PartialFolder,
        paths::{self, untrusted},
        platform::{Os, Platform},
        shared::Shared,
        version::JavaRequirement,
    },
    models::{JavaChoice, JavaVendor, Transfer},
};

/// `install_profile.json` since Minecraft 1.12.2.
#[derive(Deserialize)]
pub(super) struct Profile {
    pub spec: u32,
    pub minecraft: String,
    /// Where in the installer the version file is.
    pub json: String,
    /// What the names in `{}` mean.
    #[serde(default)]
    data: BTreeMap<String, Sided>,
    #[serde(default)]
    processors: Vec<Processor>,
    /// Of the processors, and what the game looks for by itself.
    #[serde(default)]
    pub libraries: Vec<Library>,
    /// Where the installer of a server looks for Minecraft's. Older ones have it
    /// at the top of the folder.
    #[serde(rename = "serverJarPath")]
    pub server_jar: Option<String>,
}

#[derive(Deserialize)]
struct Sided {
    client: String,
}

#[derive(Deserialize)]
struct Processor {
    jar: MavenName,
    #[serde(default)]
    classpath: Vec<MavenName>,
    #[serde(default)]
    args: Vec<String>,
    /// Files, and the SHA-1 each has to have.
    #[serde(default)]
    outputs: BTreeMap<String, String>,
    sides: Option<Vec<String>>,
}

impl Processor {
    fn is_for_client(&self) -> bool {
        self.sides
            .as_ref()
            .is_none_or(|sides| sides.iter().any(|side| side == "client"))
    }
}

pub(super) struct Work<'a> {
    pub shared: &'a Shared,
    pub profile: &'a Profile,
    pub installer: &'a Path,
    /// Mojang's jar.
    pub game: &'a Path,
    pub java: (&'a JavaRequirement, &'a Platform),
    /// Whose Java runs the processors where they have one.
    pub vendor: Option<JavaVendor>,
    /// The libraries of the profile, which are there already.
    pub listed: &'a HashSet<String>,
    pub report: OnTransfer<'a>,
}

/// Longer than any of them takes on a slow computer.
const PATIENCE: Duration = Duration::from_secs(30 * 60);

/// Runs a program of an installer. `failed` makes the error from what it did
/// wrong.
pub(super) async fn run_to_end(
    mut command: tokio::process::Command,
    failed: impl Fn(String) -> anyhow::Error,
) -> Result<()> {
    command.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let output = tokio::time::timeout(PATIENCE, command.output())
        .await
        .map_err(|_| failed("takes too long".to_string()))??;
    if output.status.success() {
        return Ok(());
    }
    let printed = [output.stdout, output.stderr].concat();
    let printed = String::from_utf8_lossy(&printed);
    let lines: Vec<_> = printed.lines().collect();
    let last = lines[lines.len().saturating_sub(30)..].join("\n");
    Err(failed(format!("ended with {}:\n{last}", output.status)))
}

/// Runs the processors for a client, and returns the files in the libraries
/// that come from them.
pub(super) async fn run(work: &Work<'_>) -> Result<Vec<String>> {
    let processors: Vec<_> = work
        .profile
        .processors
        .iter()
        .filter(|processor| processor.is_for_client())
        .collect();
    if processors.is_empty() {
        return Ok(Vec::new());
    }
    let (required, platform) = work.java;
    let automatic = JavaChoice::Automatic {
        vendor: work.vendor,
    };
    let shared = work.shared;
    let java = java::install(
        shared,
        &automatic,
        required,
        platform,
        Check::Quick,
        work.report,
    )
    .await?;
    match process(work, &processors, &java).await? {
        Processed::Right(made) => return Ok(made),
        Processed::Wrong(what) => log::warn!("{what}"),
    }
    // Made by the system's zlib-ng, most likely.
    let temurin = match platform.os {
        Os::Linux => java::install_temurin(shared, java.major, platform, work.report).await?,
        _ => None,
    };
    if let Some(java) = temurin
        && let Processed::Right(made) = process(work, &processors, &java).await?
    {
        return Ok(made);
    }
    Err(ErrorCode::LoaderInstallFailed.into())
}

enum Processed {
    /// The files in the libraries that came out.
    Right(Vec<String>),
    /// Something came out with another hash than the profile has for it.
    Wrong(String),
}

async fn process(work: &Work<'_>, processors: &[&Processor], java: &Java) -> Result<Processed> {
    let mut bench = Bench::new(work)?;
    let tell = |done: usize| {
        (work.report)(Transfer {
            files_done: done as u64,
            files: processors.len() as u64,
            ..Transfer::default()
        });
    };
    for (index, processor) in processors.iter().enumerate() {
        tell(index);
        let outputs = bench.outputs(processor)?;
        if !outputs.is_empty() && outputs.iter().all(|output| output.is_in(work.shared)) {
            bench
                .reused
                .extend(outputs.into_iter().map(|output| output.path));
            continue;
        }
        bench.run(processor, java).await?;
        for output in outputs {
            let found = crate::fs::hash::<Sha1>(&bench.libraries().join(&output.path));
            if found.ok().as_deref() != Some(&output.sha1) {
                let what = format!("{} made a wrong {}", processor.jar, output.path);
                return Ok(Processed::Wrong(what));
            }
            bench.checked.insert(output.path);
        }
    }
    tell(processors.len());
    Ok(Processed::Right(bench.finish()?))
}

/// A file that a processor makes.
struct Output {
    path: String,
    sha1: String,
}

impl Output {
    fn is_in(&self, shared: &Shared) -> bool {
        files::has_hash::<Sha1>(&shared.libraries().join(&self.path), &self.sha1)
    }
}

enum Meaning {
    Library(MavenName),
    Text(String),
}

/// Where the processors work.
struct Bench<'a> {
    work: &'a Work<'a>,
    folder: PartialFolder,
    names: HashMap<&'a str, Meaning>,
    /// What an earlier install made that is right for this one.
    reused: HashSet<String>,
    /// What was made and has the hash that the profile has for it.
    checked: HashSet<String>,
}

impl<'a> Bench<'a> {
    fn new(work: &'a Work<'a>) -> Result<Self> {
        let folder = PartialFolder::beside(&work.shared.loaders().join("processors"))?;
        std::fs::create_dir(folder.0.join("libraries"))?;
        let mut names = HashMap::new();
        let mut archive = archive::open(work.installer)?;
        for (name, sided) in &work.profile.data {
            let value = sided.client.as_str();
            let meaning = if let Some(library) = bracketed(value, '[', ']') {
                Meaning::Library(library.parse()?)
            } else if let Some(text) = bracketed(value, '\'', '\'') {
                Meaning::Text(text.to_string())
            } else {
                // A file in the installer.
                let entry = value.trim_start_matches('/');
                let file = folder.0.join("data").join(paths::relative(entry)?);
                archive::extract(&mut archive, entry, &file)?;
                Meaning::Text(text_of(&file)?)
            };
            names.insert(name.as_str(), meaning);
        }
        let libraries = folder.0.join("libraries");
        for (name, value) in [
            ("SIDE", "client".to_string()),
            ("MINECRAFT_JAR", text_of(work.game)?),
            ("MINECRAFT_VERSION", work.profile.minecraft.clone()),
            ("INSTALLER", text_of(work.installer)?),
            ("ROOT", text_of(&folder.0)?),
            ("LIBRARY_DIR", text_of(&libraries)?),
        ] {
            names.insert(name, Meaning::Text(value));
        }
        Ok(Self {
            work,
            folder,
            names,
            reused: HashSet::new(),
            checked: HashSet::new(),
        })
    }

    fn libraries(&self) -> PathBuf {
        self.folder.0.join("libraries")
    }

    /// Where a library is that is there, or where one that is made goes.
    fn library(&self, name: &MavenName) -> Result<PathBuf> {
        let path = name.path();
        if self.work.listed.contains(&path) || self.reused.contains(&path) {
            return Ok(self.work.shared.libraries().join(paths::relative(&path)?));
        }
        let file = self.libraries().join(paths::relative(&path)?);
        std::fs::create_dir_all(file.parent().context("a library has a folder")?)?;
        Ok(file)
    }

    /// What `argument` means: `[library]`, or text with names in `{}` and
    /// quotes in it.
    fn read(&self, argument: &str) -> Result<String> {
        if let Some(library) = bracketed(argument, '[', ']') {
            return text_of(&self.library(&library.parse()?)?);
        }
        let mut read = String::new();
        let mut characters = argument.chars();
        while let Some(character) = characters.next() {
            let end = match character {
                '\\' => {
                    read.extend(characters.next());
                    continue;
                }
                '{' => '}',
                '\'' => '\'',
                _ => {
                    read.push(character);
                    continue;
                }
            };
            let rest = characters.as_str();
            let (inner, after) = rest
                .split_once(end)
                .ok_or_else(|| untrusted(format!("the argument {argument:?} has no end")))?;
            characters = after.chars();
            if end == '\'' {
                read.push_str(inner);
                continue;
            }
            match self.names.get(inner) {
                Some(Meaning::Text(text)) => read.push_str(text),
                Some(Meaning::Library(name)) => read.push_str(&text_of(&self.library(name)?)?),
                None => return Err(untrusted(format!("nobody knows what {inner:?} is"))),
            }
        }
        Ok(read)
    }

    /// The files of `processor` with a known hash.
    fn outputs(&self, processor: &Processor) -> Result<Vec<Output>> {
        let outputs = processor.outputs.iter().map(|(file, sha1)| {
            let library = match bracketed(file, '{', '}').and_then(|name| self.names.get(name)) {
                Some(Meaning::Library(name)) => Some(name.clone()),
                _ => bracketed(file, '[', ']').map(str::parse).transpose()?,
            };
            let library: MavenName =
                library.ok_or_else(|| untrusted(format!("{file:?} is no library to make")))?;
            Ok(Output {
                path: library.path(),
                sha1: self.read(sha1)?.to_ascii_lowercase(),
            })
        });
        outputs.collect()
    }

    async fn run(&self, processor: &Processor, java: &Java) -> Result<()> {
        let failed = |what: String| {
            anyhow!("{} {what}", processor.jar).context(ErrorCode::LoaderInstallFailed)
        };
        let jars = std::iter::once(&processor.jar).chain(&processor.classpath);
        let jars: Vec<_> = jars.map(|name| self.library(name)).collect::<Result<_>>()?;
        let main_class = main_class(&jars[0])?;
        let arguments = processor.args.iter().map(|argument| self.read(argument));
        let arguments: Vec<_> = arguments.collect::<Result<_>>()?;
        log::info!("Running {} {arguments:?}", processor.jar);
        let mut command = tokio::process::Command::new(&java.program);
        java::forget_leftovers(command.as_std_mut());
        command
            .arg("-cp")
            .arg(std::env::join_paths(&jars)?)
            .arg(main_class)
            .args(arguments)
            .current_dir(&self.folder.0);
        run_to_end(command, failed).await
    }

    /// Moves what was made into the libraries. Versions of loaders for the same
    /// Minecraft version share some of these files. Where nobody says what one
    /// has to be, each comes out a little different and does for all of them,
    /// so the one that is there stays: games may have it open.
    fn finish(self) -> Result<Vec<String>> {
        let mut made = Vec::new();
        files_in(&self.libraries(), "", &mut made)?;
        let others = Record::all(self.work.shared);
        let is_shared = |path: &String| {
            let files = others.iter().flat_map(|other| &other.files);
            let mut same = files.filter(|file| file.path == *path);
            same.any(|file| file.is_intact(self.work.shared))
        };
        for path in &made {
            if !self.checked.contains(path) && is_shared(path) {
                continue;
            }
            let from = self.libraries().join(path);
            let to = self.work.shared.libraries().join(paths::relative(path)?);
            std::fs::create_dir_all(to.parent().context("a library has a folder")?)?;
            files::move_into_place(&from, &to)?;
        }
        made.extend(self.reused.iter().cloned());
        Ok(made)
    }
}

fn files_in(folder: &Path, path: &str, found: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = if path.is_empty() {
            name
        } else {
            format!("{path}/{name}")
        };
        if entry.file_type()?.is_dir() {
            files_in(&entry.path(), &path, found)?;
        } else {
            found.push(path);
        }
    }
    Ok(())
}

fn bracketed(text: &str, start: char, end: char) -> Option<&str> {
    text.strip_prefix(start)?.strip_suffix(end)
}

fn text_of(path: &Path) -> Result<String> {
    let text = path.to_str();
    Ok(text
        .with_context(|| format!("{} isn't Unicode", path.display()))?
        .to_string())
}

/// What `java -jar` would start.
fn main_class(jar: &Path) -> Result<String> {
    let mut archive = archive::open(jar)?;
    let entry = archive.by_name("META-INF/MANIFEST.MF");
    let manifest = std::io::read_to_string(entry.context(ErrorCode::BadResponse)?)?;
    // A long line goes on in the next one after a space.
    let manifest = manifest.replace("\r\n", "\n").replace("\n ", "");
    manifest
        .lines()
        .find_map(|line| line.strip_prefix("Main-Class:"))
        .map(|class| class.trim().to_string())
        .ok_or_else(|| untrusted(format!("{} is no program", jar.display())))
}
