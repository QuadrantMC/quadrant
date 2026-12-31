//! A modpack as one zip archive.

use crate::{
    Result,
    events::{HostEvent, Progress},
    models::modpack_path,
    pack_dir::{SYNC_INFO, validate_modpack_name},
    ports::EventSink,
};
use anyhow::anyhow;
use std::path::Path;
use zip::write::{ExtendedFileOptions, FileOptions};

/// Exports a modpack folder as a Quadrant zip archive at the provided path.
///
/// Progress is emitted through [`HostEvent::ExportProgress`].
pub fn export_modpack_to(
    mc_folder: &Path,
    modpack: &str,
    destination: &Path,
    event_sink: &impl EventSink,
) -> Result<()> {
    validate_modpack_name(modpack)?;
    log::info!(
        "Exporting modpack \"{modpack}\" to {}",
        destination.display()
    );
    let modpack_folder = modpack_path(mc_folder, modpack);
    // Only regular files belong in the archive. Subdirectories (for example a
    // staging folder left by an interrupted install) must not abort the export.
    let mut entries = std::fs::read_dir(&modpack_folder)?
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|entry| is_exported_file(&entry.file_name().to_string_lossy()))
        .collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());

    // Build the archive beside the destination and rename it into place, so a
    // failed export never leaves a truncated zip where the user asked for one.
    let file_name = destination
        .file_name()
        .ok_or_else(|| anyhow!("Invalid export destination"))?
        .to_string_lossy()
        .to_string();
    let partial_destination = destination.with_file_name(format!("{file_name}.part"));
    event_sink.publish(HostEvent::ExportProgress(Progress::START));
    let result = write_export_archive(&entries, &partial_destination, event_sink).and_then(|()| {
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

fn write_export_archive(
    entries: &[std::fs::DirEntry],
    archive_path: &Path,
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
    let total_files = entries.len();

    for (index, file) in entries.iter().enumerate() {
        let file_name = file.file_name().to_string_lossy().to_string();
        let lowercase = file_name.to_ascii_lowercase();
        let options = if lowercase.ends_with(".jar") || lowercase.ends_with(".zip") {
            stored.clone()
        } else {
            compressed.clone()
        };
        zip.start_file(file_name, options)?;
        std::io::copy(&mut std::fs::File::open(file.path())?, &mut zip)?;
        // 1.0 is sent once, after the archive is finished and in place.
        event_sink.publish(HostEvent::ExportProgress(Progress::of(
            index as u64 + 1,
            total_files as u64 + 1,
        )));
    }

    zip.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::ModLoader,
        modpacks::edit::create_modpack,
        test_support::{CollectingEvents, setup_mc_folder},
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
        export_modpack_to(&mc_folder, "alpha", &destination, &events).unwrap();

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
                &CollectingEvents::default(),
            )
            .is_err()
        );
        assert!(!missing_parent.exists());
        assert!(!mc_folder.join("missing").exists());
    }
}
