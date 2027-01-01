//! Exports of Quadrant's instances that Prism Launcher imports, as do the
//! launchers with the same format.
//!
//! An export is a zip archive with `instance.cfg` for the settings,
//! `mmc-pack.json` for the game's version and its loader, and the game's folder
//! `.minecraft`. The user picks what goes into it, see [`ExportPart`].

mod settings;

use std::{
    collections::BTreeSet,
    io::{Read as _, Write as _},
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use serde_json::{Value, json};
use zip::{CompressionMethod, write::SimpleFileOptions};

use super::{
    instance::{Instance, Instances, LoaderVersion},
    loaders::{self, PinnedLoader},
    options::InstanceOptions,
    shared::Shared,
};
pub use crate::export_parts::{ExportChoice, ExportPart};
use crate::{
    Result,
    export_parts::{find_files, find_parts},
    fs::write_atomically,
    models::{JavaChoice, PackServer},
    modpacks::export::{is_manifest, without_server},
    pack_dir::{MANIFEST, parse_manifest},
    prism::components::{LoaderIndex, loader_component_uid, new_pack},
};

/// What an export can have.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExportChoices {
    pub parts: Vec<ExportChoice>,
    /// That of [`ExportPart::ModpackServer`].
    pub server: Option<PackServer>,
    /// Which of the instance's settings Prism has no setting for.
    pub loses: Vec<LostSetting>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LostSetting {
    GameArguments,
    /// The version of Java that Quadrant is told to install.
    Java,
}

/// An instance to export.
#[derive(Debug)]
pub struct PrismExport {
    instance: Instance,
    game_folder: PathBuf,
    /// All that it starts with.
    options: InstanceOptions,
}

/// The loader in an export.
#[derive(Debug)]
pub struct ExportLoader {
    pinned: PinnedLoader,
    /// How to install it, where Prism doesn't know.
    patch: Option<Value>,
    is_missing: bool,
}

impl ExportLoader {
    /// One that Prism installs itself. Its server can be behind the loader's
    /// own, and Prism doesn't start the game with a version that isn't there.
    async fn of_prism(mut pinned: PinnedLoader, wanted: &LoaderVersion, minecraft: &str) -> Self {
        let mut is_missing = false;
        match LoaderIndex::fetch(pinned.kind).await {
            Ok(index) if index.has(&pinned.version) => {}
            Ok(index) => {
                let recommended = *wanted == LoaderVersion::Recommended;
                let is_exact = matches!(wanted, LoaderVersion::Exact { .. });
                match index.newest(minecraft, recommended) {
                    Ok(version) if !is_exact => pinned.version = version,
                    _ => is_missing = true,
                }
            }
            Err(error) => log::warn!("Prism's versions of the loader are unknown: {error:#}"),
        }
        Self {
            pinned,
            patch: None,
            is_missing,
        }
    }

    /// The loader's name and version if Prism can't download that version now.
    pub fn missing(&self) -> Option<String> {
        let PinnedLoader { kind, version } = &self.pinned;
        self.is_missing.then(|| format!("{kind} {version}"))
    }
}

/// Prism takes the others that are made like Fabric for one.
const FABRIC: &str = "net.fabricmc.fabric-loader";

impl PrismExport {
    /// The instance `id`, which follows `defaults` where it has no options of
    /// its own.
    pub fn new(instances: &Instances, id: &str, defaults: &InstanceOptions) -> Result<Self> {
        let instance = instances.get(id)?;
        Ok(Self {
            options: instance.options.clone().or(defaults),
            game_folder: instances.game_dir(id)?.root().to_path_buf(),
            instance,
        })
    }

    pub fn instance(&self) -> &Instance {
        &self.instance
    }

    /// Finds what there is to export. `found` hears of each file, and ends it by
    /// failing. This can take a while.
    pub fn choices(&self, found: &mut dyn FnMut() -> Result<()>) -> Result<ExportChoices> {
        let options = &self.options;
        let own = [
            (ExportPart::Settings, true),
            (ExportPart::Commands, settings::has_commands(options)),
        ];
        let own = own.into_iter().filter(|(_, has)| *has);
        let own = own.map(|(part, _)| ExportChoice { part, bytes: 0 });
        let has_java = matches!(options.java, Some(JavaChoice::Managed { .. }));
        let loses = [
            (
                LostSetting::GameArguments,
                settings::is_typed(&options.game_args),
            ),
            (LostSetting::Java, has_java),
        ];
        let loses = loses.into_iter().filter(|(_, has)| *has);
        let mut parts: Vec<_> = own.chain(find_parts(&self.game_folder, found)?).collect();
        let server = self.server();
        if server.is_some() {
            let part = ExportPart::ModpackServer;
            let at = parts.partition_point(|choice| choice.part < part);
            parts.insert(at, ExportChoice { part, bytes: 0 });
        }
        Ok(ExportChoices {
            parts,
            server,
            loses: loses.map(|(setting, _)| setting).collect(),
        })
    }

    /// The server of the modpack whose mods the game has.
    fn server(&self) -> Option<PackServer> {
        let manifest = std::fs::read(self.game_folder.join("mods").join(MANIFEST)).ok()?;
        parse_manifest(&manifest, "").ok()?.server
    }

    /// The loader as this computer has it, or as its server says.
    pub async fn loader(&self, shared: &Shared) -> Result<Option<ExportLoader>> {
        let Some(wanted) = &self.instance.loader else {
            return Ok(None);
        };
        let minecraft = &self.instance.minecraft_version;
        let pinned = loaders::pin(shared, minecraft, wanted).await?;
        if loader_component_uid(pinned.kind).is_some() {
            return Ok(Some(
                ExportLoader::of_prism(pinned, &wanted.version, minecraft).await,
            ));
        }
        let file = loaders::version_file(shared, minecraft, &pinned).await?;
        Ok(Some(ExportLoader {
            patch: Some(patch(&pinned, minecraft, &file)),
            pinned,
            is_missing: false,
        }))
    }

    /// Writes the archive to `to`, which has a file only once it is whole.
    /// `written` hears of how many bytes of how many are in it, and gives it up
    /// by failing. This can take a while.
    pub fn write(
        &self,
        parts: &BTreeSet<ExportPart>,
        loader: Option<&ExportLoader>,
        to: &Path,
        written: &mut dyn FnMut(u64, u64) -> Result<()>,
    ) -> Result<()> {
        // Looked for first, so that the archive itself isn't among them.
        let mut files = find_files(&self.game_folder, parts, &mut || written(0, 0))?;
        if let Ok(replaced) = to.canonicalize() {
            files.retain(|file| file.source != replaced);
        }
        let all = files.iter().map(|file| file.bytes).sum();
        let with_server = parts.contains(&ExportPart::ModpackServer);

        let uid = loader.map(|loader| {
            let uid = loader_component_uid(loader.pinned.kind).unwrap_or(FABRIC);
            (uid, &*loader.pinned.version)
        });
        let pack = new_pack(&self.instance.minecraft_version, uid);
        // Prism looks for this file to know what it has, and takes the first
        // one it finds.
        let mut texts = vec![
            ("instance.cfg".to_string(), self.config(parts)),
            ("mmc-pack.json".to_string(), format!("{pack:#}")),
        ];
        if let Some(patch) = loader.and_then(|loader| loader.patch.as_ref()) {
            texts.push((format!("patches/{FABRIC}.json"), format!("{patch:#}")));
        }

        let mut failed = None;
        let result = write_atomically(to, |file| {
            let mut fill = || -> Result<()> {
                let mut archive = zip::ZipWriter::new(std::io::BufWriter::new(&mut *file));
                for (name, text) in &texts {
                    archive.start_file(&name[..], options(name))?;
                    archive.write_all(text.as_bytes())?;
                }
                let (mut done, mut buffer) = (0, vec![0; 1 << 20]);
                for file in &files {
                    let name = format!(".minecraft/{}", file.name);
                    // A modpack can be changed meanwhile, or a file unreadable.
                    let about = || file.source.display().to_string();
                    let in_mods = file.name.strip_prefix("mods/");
                    if !with_server && in_mods.is_some_and(is_manifest) {
                        let text = std::fs::read_to_string(&file.source).with_context(about)?;
                        if let Some(text) = without_server(&text) {
                            archive.start_file(&name[..], options(&name))?;
                            archive.write_all(text.as_bytes())?;
                        }
                        done += file.bytes;
                        written(done.min(all), all)?;
                        continue;
                    }
                    archive.start_file(&name[..], options(&name))?;
                    let mut source = std::fs::File::open(&file.source).with_context(about)?;
                    loop {
                        let read = source.read(&mut buffer).with_context(about)?;
                        if read == 0 {
                            break;
                        }
                        archive.write_all(&buffer[..read])?;
                        done += read as u64;
                        // A file can have grown meanwhile.
                        written(done.min(all), all)?;
                    }
                }
                archive.finish()?.flush()?;
                Ok(())
            };
            fill().map_err(|error| {
                failed = Some(error);
                std::io::Error::other("the archive wasn't finished")
            })
        });
        match failed {
            Some(error) => Err(error),
            None => Ok(result?),
        }
    }

    fn config(&self, parts: &BTreeSet<ExportPart>) -> String {
        settings::config(&self.instance.name, &self.options, parts)
    }
}

fn options(name: &str) -> SimpleFileOptions {
    /// To compress these again takes long and saves nothing.
    const COMPRESSED: [&str; 12] = [
        "jar", "zip", "png", "jpg", "ogg", "mp3", "mca", "mcc", "gz", "7z", "rar", "webp",
    ];
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    let is_compressed = ending.is_some_and(|ending| {
        let mut all = COMPRESSED.iter();
        all.any(|one| one.eq_ignore_ascii_case(ending))
    });
    SimpleFileOptions::default()
        .compression_method(match is_compressed {
            true => CompressionMethod::Stored,
            false => CompressionMethod::Deflated,
        })
        .large_file(true)
        .unix_permissions(0o644)
}

/// Tells Prism how to install a loader that it doesn't know, from the version
/// `file` that its server has for other launchers.
fn patch(loader: &PinnedLoader, minecraft: &str, file: &Value) -> Value {
    let mut patch = json!({
        "formatVersion": 1,
        "uid": FABRIC,
        "name": loader.kind.to_string(),
        "version": loader.version,
        "type": "release",
        "requires": [{"uid": "net.minecraft", "equals": minecraft}],
        "mainClass": file["mainClass"],
        "libraries": file["libraries"],
        // Prism starts the oldest versions in a window of its own without it,
        // and so without the loader.
        "+traits": ["noapplet"],
        // Minecraft's own part only allows the Java of its time, and these
        // loaders run with newer ones.
        "compatibleJavaMajors": [8, 17, 21, 25],
    });
    let own = file["arguments"]["jvm"].as_array().into_iter().flatten();
    let own = own.filter_map(Value::as_str);
    // Prism has the class path and the natives itself.
    let own: Vec<_> = own
        .filter(|argument| !argument.contains("${") && *argument != "-cp")
        .collect();
    if !own.is_empty() {
        patch["+jvmArgs"] = json!(own);
    }
    let arguments = file["minecraftArguments"].as_str().map(str::to_string);
    let arguments = arguments.or_else(|| {
        let plain = file["arguments"]["game"].as_array()?.iter();
        let plain: Vec<_> = plain.filter_map(Value::as_str).collect();
        (!plain.is_empty()).then(|| plain.join(" "))
    });
    if let Some(arguments) = arguments {
        patch["minecraftArguments"] = json!(arguments);
    }
    patch
}

#[cfg(test)]
mod tests;
