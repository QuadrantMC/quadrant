//! A modpack as one zip archive.

use crate::{
    Result,
    events::{HostEvent, Progress},
    give_up::GiveUp,
    models::FileInPack,
    on_off::{entry_file, file_of, read_name},
    pack_dir::{
        LEGACY_MANIFEST, MANIFEST, PackDir, SYNC_INFO, files::pack_files, validate_modpack_name,
    },
    ports::EventSink,
};
use anyhow::anyhow;
use std::{
    collections::HashMap,
    io::Write as _,
    path::{Path, PathBuf},
};
use zip::write::{ExtendedFileOptions, FileOptions};

/// Exports a modpack folder as a Quadrant zip archive at the provided path.
/// `with_off` keeps the files that are turned off, still off. Without it the
/// archive doesn't have them, and its manifest doesn't list them.
///
/// Progress is emitted through [`HostEvent::ExportProgress`]. Given up, it
/// leaves nothing, and an archive that was there stays.
pub fn export_modpack_to(
    mc_folder: &Path,
    modpack: &str,
    destination: &Path,
    with_off: bool,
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
    let manifest = if with_off {
        None
    } else {
        manifest_of_what_is_on(&pack)?
    };
    // Only regular files belong in the archive. Subdirectories (for example a
    // staging folder left by an interrupted install) must not abort the export.
    let places = places_of_old_content(&pack);
    let mut files = std::fs::read_dir(&modpack_folder)?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| {
            let path = entry.path();
            let name = places
                .get(&path)
                .cloned()
                .unwrap_or_else(|| entry.file_name().to_string_lossy().to_string());
            (name, Contents::File(path))
        })
        .chain(content_files(&modpack_folder)?)
        .filter(|(name, _)| is_exported_file(name) && (with_off || read_name(name).1))
        .collect::<Vec<_>>();
    if let Some(manifest) = manifest {
        files.retain(|(name, _)| name != MANIFEST && name != LEGACY_MANIFEST);
        files.push((MANIFEST.to_string(), Contents::Text(manifest)));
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

/// The resource packs and shaders in their folders of the pack's.
fn content_files(folder: &Path) -> Result<impl Iterator<Item = (String, Contents)>> {
    let content = pack_files(folder)?.into_iter();
    Ok(content
        .filter(|there| there.file.kind.is_some())
        .map(|there| {
            (
                name_of(&there.file, &there.path),
                Contents::File(there.path),
            )
        }))
}

/// Where the archive has the resource packs and shaders that are still at the
/// top of the pack's folder.
fn places_of_old_content(pack: &PackDir) -> HashMap<PathBuf, String> {
    let folder = pack.path();
    let manifest = pack.manifest().ok().flatten();
    let entries = manifest.into_iter().flat_map(|manifest| manifest.mods);
    entries
        .filter_map(|entry| {
            let file = file_of(&entry).filter(|file| file.kind.is_some())?;
            let path = entry_file(&folder, &entry)?.path;
            Some((path.clone(), name_of(&file, &path)))
        })
        .collect()
}

/// What the archive calls `file`, which is at `path`, on or off.
fn name_of(file: &FileInPack, path: &Path) -> String {
    let on_disk = path.file_name().unwrap_or_default().to_string_lossy();
    file.renamed(on_disk.into_owned()).to_string()
}

/// The pack's manifest without the mods that are off, if it lists any. One
/// that can't be read goes into the archive as it is.
fn manifest_of_what_is_on(pack: &PackDir) -> Result<Option<String>> {
    let Ok(Some(mut manifest)) = pack.manifest() else {
        return Ok(None);
    };
    let (folder, listed) = (pack.path(), manifest.mods.len());
    manifest
        .mods
        .retain(|entry| entry_file(&folder, entry).is_none_or(|file| file.is_on));
    (manifest.mods.len() < listed)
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
        models::{InstalledModpack, ModLoader, ModType, modpack_path},
        modpacks::edit::create_modpack,
        test_support::{CollectingEvents, content, online_mod, seed_pack, setup_mc_folder},
    };
    use std::io::Read as _;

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
            false,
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
            true,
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
                false,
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
        export_modpack_to(&mc_folder, "alpha", &destination, true, &give_up, &events).unwrap_err();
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
        let exported = |with_off| {
            let events = CollectingEvents::default();
            export_modpack_to(
                &mc_folder,
                "alpha",
                &destination,
                with_off,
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

        let (names, listed) = exported(false);
        assert_eq!(names, [MANIFEST, "on.jar", "resourcepacks/Look.zip"]);
        assert_eq!(listed, ["on", "Look.zip"]);
        let (names, listed) = exported(true);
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
}
