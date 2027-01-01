//! A modpack as one zip archive.

use crate::{
    Result,
    events::{HostEvent, Progress},
    give_up::GiveUp,
    models::FileInPack,
    on_off::{entry_file, read_name},
    pack_dir::{
        LEGACY_MANIFEST, MANIFEST, PackDir, SYNC_INFO, files::content_files, validate_modpack_name,
    },
    ports::EventSink,
};
use anyhow::anyhow;
use std::{
    io::Write as _,
    path::{Path, PathBuf},
};
use zip::write::{ExtendedFileOptions, FileOptions};

/// What goes along with a modpack that is given to others, beside its mods that
/// are on.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Extras {
    /// The mods that are off. An archive has them still off. Without this it
    /// doesn't have them, and its manifest doesn't list them.
    pub off: bool,
    /// The name and address of its server, if it has one.
    pub server: bool,
}

/// Exports a modpack folder as a Quadrant zip archive at the provided path.
///
/// Progress is emitted through [`HostEvent::ExportProgress`]. Given up, it
/// leaves nothing, and an archive that was there stays.
pub fn export_modpack_to(
    mc_folder: &Path,
    modpack: &str,
    destination: &Path,
    extras: Extras,
    give_up: &GiveUp,
    event_sink: &impl EventSink,
) -> Result<()> {
    validate_modpack_name(modpack)?;
    log::info!(
        "Exporting modpack \"{modpack}\" to {}",
        destination.display()
    );
    let pack = PackDir::at(mc_folder, modpack);
    let modpack_folder = pack.path();
    let manifest = manifest_with(&pack, extras)?;
    // Only regular files belong in the archive. Subdirectories (for example a
    // staging folder left by an interrupted install) must not abort the export.
    let listed = pack.manifest().ok().flatten();
    let listed = listed.map_or_else(Vec::new, |manifest| manifest.mods);
    let content = content_files(&modpack_folder, &listed)?;
    let mut files = std::fs::read_dir(&modpack_folder)?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| content.iter().all(|there| there.path != entry.path()))
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().to_string();
            (name, Contents::File(entry.path()))
        })
        .chain(content.iter().map(|there| {
            let name = name_of(&there.file, &there.path);
            (name, Contents::File(there.path.clone()))
        }))
        .filter(|(name, _)| is_exported_file(name) && (extras.off || read_name(name).1))
        .collect::<Vec<_>>();
    if let Some(manifest) = manifest {
        files.retain(|(name, _)| !is_manifest(name));
        files.push((MANIFEST.to_string(), Contents::Text(manifest)));
    } else if !extras.server
        && let Some(at) = files.iter().position(|(name, _)| is_manifest(name))
        && let Contents::File(path) = &files[at].1
    {
        match without_server(&std::fs::read_to_string(path)?) {
            Some(manifest) => files[at].1 = Contents::Text(manifest),
            None => drop(files.remove(at)),
        }
    }
    files.sort_by(|(a, _), (b, _)| a.cmp(b));

    // Build the archive beside the destination and rename it into place, so a
    // failed export never leaves a truncated zip where the user asked for one.
    let file_name = destination
        .file_name()
        .ok_or_else(|| anyhow!("Invalid export destination"))?
        .to_string_lossy()
        .to_string();
    let partial_destination = destination.with_file_name(format!("{file_name}.part"));
    event_sink.publish(HostEvent::ExportProgress(Progress::START));
    let result =
        write_export_archive(&files, &partial_destination, give_up, event_sink).and_then(|()| {
            std::fs::rename(&partial_destination, destination).map_err(anyhow::Error::from)
        });
    if result.is_err() {
        let _ = std::fs::remove_file(&partial_destination);
        return result;
    }

    event_sink.publish(HostEvent::ExportProgress(Progress::DONE));
    log::info!("Modpack export complete");
    Ok(())
}

/// What an archive meant for other people leaves out: the sync link to this
/// user's cloud pack, and hidden files, which are the leftovers of an
/// interrupted atomic write (`.modConfigV2.json.<pid>.<n>.tmp`) or of the OS.
pub(crate) fn is_exported_file(name: &str) -> bool {
    !name.eq_ignore_ascii_case(SYNC_INFO) && !name.starts_with('.')
}

/// What the archive calls `file`, which is at `path`, on or off.
fn name_of(file: &FileInPack, path: &Path) -> String {
    let on_disk = path.file_name().unwrap_or_default().to_string_lossy();
    file.renamed(on_disk.into_owned()).to_string()
}

pub(crate) fn is_manifest(name: &str) -> bool {
    name == MANIFEST || name == LEGACY_MANIFEST
}

/// The `manifest` of a modpack without the modpack's server. `None` for one that
/// can't be read, since nobody can tell whether it has an address in it.
pub(crate) fn without_server(manifest: &str) -> Option<String> {
    let mut read: serde_json::Value = serde_json::from_str(manifest).ok()?;
    let had_one = read.as_object_mut()?.remove("server").is_some();
    Some(if had_one {
        format!("{read:#}")
    } else {
        manifest.to_string()
    })
}

/// The pack's manifest without what `extras` leaves out, if it has any of that
/// and can be read.
fn manifest_with(pack: &PackDir, extras: Extras) -> Result<Option<String>> {
    let Ok(Some(mut manifest)) = pack.manifest() else {
        return Ok(None);
    };
    let (folder, listed) = (pack.path(), manifest.mods.len());
    if !extras.off {
        manifest
            .mods
            .retain(|entry| entry_file(&folder, entry).is_none_or(|file| file.is_on));
    }
    let hides_server = !extras.server && manifest.server.take().is_some();
    (hides_server || manifest.mods.len() < listed)
        .then(|| pack.manifest_text(manifest))
        .transpose()
}

enum Contents {
    File(PathBuf),
    Text(String),
}

fn write_export_archive(
    files: &[(String, Contents)],
    archive_path: &Path,
    give_up: &GiveUp,
    event_sink: &impl EventSink,
) -> Result<()> {
    let mut zip = zip::ZipWriter::new(std::fs::File::create(archive_path)?);
    let compressed: FileOptions<ExtendedFileOptions> = FileOptions::default()
        .compression_method(zip::CompressionMethod::Bzip2)
        .unix_permissions(0o755)
        .compression_level(Some(9))
        .large_file(true);
    // Jars and zips are compressed already; recompressing them costs minutes
    // on a large pack and saves nothing.
    let stored = compressed
        .clone()
        .compression_method(zip::CompressionMethod::Stored)
        .compression_level(None);
    let total_files = files.len();

    for (index, (name, contents)) in files.iter().enumerate() {
        let lowercase = read_name(name).0.to_ascii_lowercase();
        let options = if lowercase.ends_with(".jar") || lowercase.ends_with(".zip") {
            stored.clone()
        } else {
            compressed.clone()
        };
        give_up.check()?;
        zip.start_file(name.as_str(), options)?;
        match contents {
            Contents::File(path) => {
                std::io::copy(&mut std::fs::File::open(path)?, &mut zip)?;
            }
            Contents::Text(text) => zip.write_all(text.as_bytes())?,
        }
        // 1.0 is sent once, after the archive is finished and in place.
        event_sink.publish(HostEvent::ExportProgress(Progress::of(
            index as u64 + 1,
            total_files as u64 + 1,
        )));
    }

    give_up.check()?;
    zip.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::{InstalledModpack, ModLoader, ModType, PackServer, modpack_path},
        modpacks::{edit::create_modpack, set_server},
        pack_file::PackFile,
        test_support::{CollectingEvents, content, online_mod, seed_pack, setup_mc_folder},
    };
    use std::io::Read as _;

    const OFF_TOO: Extras = Extras {
        off: true,
        server: false,
    };

    #[test]
    fn export_modpack_to_zip() {
        let (_dir, mc_folder) = setup_mc_folder();
        std::fs::create_dir_all(modpack_path(&mc_folder, "alpha")).unwrap();
        std::fs::write(
            modpack_path(&mc_folder, "alpha").join("modConfigV2.json"),
            "{}",
        )
        .unwrap();
        std::fs::write(modpack_path(&mc_folder, "alpha").join("sample.jar"), "jar").unwrap();

        let destination = mc_folder.join("alpha.quadrantExport.zip");
        let events = CollectingEvents::default();
        export_modpack_to(
            &mc_folder,
            "alpha",
            &destination,
            Extras::default(),
            &GiveUp::default(),
            &events,
        )
        .unwrap();

        let file = std::fs::File::open(destination).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        assert_eq!(
            archive.by_name("modConfigV2.json").unwrap().compression(),
            zip::CompressionMethod::Bzip2
        );
        let mut file = archive.by_name("sample.jar").unwrap();
        assert_eq!(file.compression(), zip::CompressionMethod::Stored);
        let mut contents = String::new();
        file.read_to_string(&mut contents).unwrap();
        assert_eq!(contents, "jar");

        let progress: Vec<Progress> = events
            .all()
            .into_iter()
            .filter_map(|event| match event {
                HostEvent::ExportProgress(value) => Some(value),
                _ => None,
            })
            .collect();
        assert_eq!(progress.iter().filter(|value| value.is_done()).count(), 1);
        assert_eq!(progress.last(), Some(&Progress::DONE));
    }

    #[test]
    fn export_modpack_skips_directories_and_leaves_no_partial_archive_on_failure() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let folder = modpack_path(&mc_folder, "alpha");
        std::fs::write(folder.join("sample.jar"), "jar").unwrap();
        std::fs::create_dir(folder.join(".quadrant-install-1")).unwrap();
        std::fs::write(folder.join(".quadrant-install-1").join("partial.jar"), "x").unwrap();
        std::fs::write(folder.join("quadrantSync.json"), "{}").unwrap();
        std::fs::write(folder.join(".modConfigV2.json.1.0.tmp"), "{").unwrap();

        let destination = mc_folder.join("alpha.quadrantExport.zip");
        export_modpack_to(
            &mc_folder,
            "alpha",
            &destination,
            OFF_TOO,
            &GiveUp::default(),
            &CollectingEvents::default(),
        )
        .unwrap();
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&destination).unwrap()).unwrap();
        let mut names = Vec::new();
        for index in 0..archive.len() {
            names.push(
                archive
                    .by_index(index)
                    .unwrap()
                    .name()
                    .unwrap()
                    .into_owned(),
            );
        }
        assert_eq!(names, ["modConfigV2.json", "sample.jar"]);
        assert!(!mc_folder.join("alpha.quadrantExport.zip.part").exists());

        let missing_parent = mc_folder.join("missing").join("alpha.quadrantExport.zip");
        assert!(
            export_modpack_to(
                &mc_folder,
                "alpha",
                &missing_parent,
                Extras::default(),
                &GiveUp::default(),
                &CollectingEvents::default(),
            )
            .is_err()
        );
        assert!(!missing_parent.exists());
        assert!(!mc_folder.join("missing").exists());
    }

    #[test]
    fn an_export_that_is_given_up_keeps_the_archive_from_before() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let destination = mc_folder.join("alpha.zip");
        std::fs::write(&destination, "before").unwrap();
        let give_up = GiveUp::default();
        give_up.now();
        let events = CollectingEvents::default();
        export_modpack_to(
            &mc_folder,
            "alpha",
            &destination,
            OFF_TOO,
            &give_up,
            &events,
        )
        .unwrap_err();
        assert_eq!(std::fs::read(&destination).unwrap(), b"before");
        assert!(!mc_folder.join("alpha.zip.part").exists());
    }

    #[test]
    fn what_is_off_is_left_out_unless_it_is_wanted() {
        let (_dir, mc_folder) = setup_mc_folder();
        let entry = |id: &str| online_mod(id, format!("https://example.invalid/{id}.jar"));
        seed_pack(
            &mc_folder,
            vec![
                entry("on"),
                entry("off"),
                content(ModType::ResourcePack, "Look.zip"),
                content(ModType::ShaderPack, "Glow.zip"),
            ],
            &[
                // As an older version left it.
                ("Look.zip", "look"),
                ("shaderpacks/Glow.zip.disabled", "glow"),
                ("shaderpacks/notes.txt", "mine"),
                ("on.jar", "on"),
                ("off.jar.disabled", "off"),
                ("mine.jar.disabled", "mine"),
            ],
        );
        let destination = mc_folder.join("alpha.zip");
        let exported = |extras| {
            let events = CollectingEvents::default();
            export_modpack_to(
                &mc_folder,
                "alpha",
                &destination,
                extras,
                &GiveUp::default(),
                &events,
            )
            .unwrap();
            let mut archive =
                zip::ZipArchive::new(std::fs::File::open(&destination).unwrap()).unwrap();
            let names: Vec<_> = (0..archive.len())
                .map(|index| {
                    let file = archive.by_index(index).unwrap();
                    file.name().unwrap().into_owned()
                })
                .collect();
            let manifest: InstalledModpack =
                serde_json::from_reader(archive.by_name(MANIFEST).unwrap()).unwrap();
            let listed: Vec<_> = manifest.mods.into_iter().map(|entry| entry.id).collect();
            (names, listed)
        };

        let (names, listed) = exported(Extras::default());
        assert_eq!(names, [MANIFEST, "on.jar", "resourcepacks/Look.zip"]);
        assert_eq!(listed, ["on", "Look.zip"]);
        let (names, listed) = exported(OFF_TOO);
        assert_eq!(
            names,
            [
                "mine.jar.disabled",
                MANIFEST,
                "off.jar.disabled",
                "on.jar",
                "resourcepacks/Look.zip",
                "shaderpacks/Glow.zip.disabled"
            ]
        );
        assert_eq!(listed, ["on", "off", "Look.zip", "Glow.zip"]);
    }

    #[test]
    fn the_server_goes_along_only_if_it_is_wanted() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let server = PackServer::new("Ours", "play.example.net").unwrap();
        set_server(&mc_folder, "alpha", Some(server.clone())).unwrap();
        let destination = mc_folder.join("alpha.zip");
        for (server_too, exported) in [(false, None), (true, Some(server))] {
            let extras = Extras {
                off: true,
                server: server_too,
            };
            let (events, give_up) = (CollectingEvents::default(), GiveUp::default());
            export_modpack_to(&mc_folder, "alpha", &destination, extras, &give_up, &events)
                .unwrap();
            assert_eq!(PackFile::read(&destination).unwrap().server, exported);
        }
    }

    #[test]
    fn a_damaged_manifest_gives_no_address_away() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let manifest = modpack_path(&mc_folder, "alpha").join(MANIFEST);
        let destination = mc_folder.join("alpha.zip");
        let wrong_type = r#"{"mods": 1, "server": {"address": "a.example"}}"#;
        let no_server = r#"{"server": {"address": "a b"}}"#;
        for (text, exported) in [
            (wrong_type, Some(r#"{"mods":1}"#)),
            (no_server, Some("{}")),
            (r#"{"server": {"address": "a.example"}"#, None),
        ] {
            std::fs::write(&manifest, text).unwrap();
            let (events, give_up) = (CollectingEvents::default(), GiveUp::default());
            let (to, none) = (&destination, Extras::default());
            export_modpack_to(&mc_folder, "alpha", to, none, &give_up, &events).unwrap();
            let file = std::fs::File::open(&destination).unwrap();
            let mut archive = zip::ZipArchive::new(file).unwrap();
            let there = archive.by_name(MANIFEST).ok();
            let there = there.map(|file| std::io::read_to_string(file).unwrap());
            let there = there.map(|text| text.split_whitespace().collect::<String>());
            assert_eq!(there.as_deref(), exported, "{text}");
        }
    }
}
