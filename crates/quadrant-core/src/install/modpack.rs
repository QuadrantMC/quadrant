//! Installing a whole modpack: its files are downloaded beside it and put in
//! place together, so one that fails leaves the pack that was there.

use crate::{
    Result,
    download::{fetch, safe_download_file_name},
    error::{ErrorCode, is_not_found},
    events::{HostEvent, Progress},
    fs::hash_file,
    install::count_installed,
    models::{CloudLink, FileInPack, InstalledMod, InstalledModpack, ModSource, SyncInfo},
    modpacks::enrich::enrich_unnamed_mods,
    on_off::entry_file,
    pack_dir::{
        MISSING_FILES, PackDir, history::Reason, validate_modpack_name, validate_new_modpack_name,
    },
    ports::{EventSink, SettingsStore},
    providers::Provider,
    twins::enabled_providers,
};
use anyhow::Context as _;
use chrono::Utc;
use futures::StreamExt;
use std::path::{Path, PathBuf};

mod folders;
mod import;
mod same_file;
mod unfinished;

pub use import::{ImportedPack, PackImport, fetch_pack, free_pack_name, import_modpack};
pub use unfinished::delete_unfinished_modpacks;

use folders::{FileSwap, NewPackFolder, StagingDir, move_files_in};
use same_file::{files_of, keep_one_per_file};

/// What installing a pack replaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replaced {
    Nothing,
    /// The local copy of the same cloud pack.
    OwnCopy,
    /// The local copy of the same cloud pack with changes that were never
    /// synced.
    ChangedCopy,
    /// A pack that has nothing to do with the one being installed.
    AnotherPack,
}

/// What installing a pack as `name` replaces. `cloud_id` is the cloud pack it
/// comes from, if it comes from one. The folder decides, so names match in
/// whatever case the file system matches them.
///
/// Ask before an install, which replaces a pack that has nothing to do with
/// the new one just the same.
pub fn replaced_by_install(
    mc_folder: &Path,
    name: &str,
    cloud_id: Option<&str>,
) -> Result<Replaced> {
    validate_modpack_name(name)?;
    let pack = PackDir::at(mc_folder, name);
    if !pack.path().exists() {
        return Ok(Replaced::Nothing);
    }
    let Some(cloud_id) = cloud_id else {
        return Ok(Replaced::AnotherPack);
    };
    Ok(if !is_copy_of(&pack, cloud_id) {
        Replaced::AnotherPack
    } else if pack.changed_since_sync()? {
        Replaced::ChangedCopy
    } else {
        Replaced::OwnCopy
    })
}

fn is_copy_of(pack: &PackDir, cloud_id: &str) -> bool {
    let synced = pack.sync_info().filter(|info| info.last_synced != 0);
    // Old versions didn't record which cloud pack one was synced with.
    synced.is_some_and(|info| info.modpack_id.is_none_or(|linked| linked == cloud_id))
}

/// [`validate_new_modpack_name`] unless a pack folder has exactly this name,
/// so packs named before the portable rule can still be updated. Only an exact
/// entry counts: Windows resolves `Survival.` to `Survival`, which must still be
/// refused.
fn validate_install_modpack_name(mc_folder: &Path, name: &str) -> Result<()> {
    validate_modpack_name(name)?;
    if PackDir::is_listed(mc_folder, name)? {
        Ok(())
    } else {
        validate_new_modpack_name(name)
    }
}

/// What became of a pack installed from its cloud copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloudInstall {
    /// It was changed here, and nobody asked for the update.
    HeldBack,
    /// It is what the cloud copy is.
    Same,
    /// The cloud copy lists a file twice, and the pack here only once. A push
    /// mends the cloud copy too.
    Mended,
}

/// Downloads the files declared by a modpack manifest into its local folder.
/// A mod it lists from both providers under one file name is installed from the
/// one the settings prefer.
///
/// Whatever pack had the name is replaced, so its Quadrant Sync link goes too:
/// the next sync would push the new contents over the cloud copy of the old
/// pack. What was turned off or decided about its mods goes with it, except
/// when the new contents come from its own cloud copy. A failed install leaves
/// an existing pack and its link alone, and removes the folder it made for a
/// new one.
///
/// Progress is emitted through [`HostEvent::ModpackDownloadProgress`].
pub async fn install_modpack(
    mc_folder: &Path,
    mod_config: InstalledModpack,
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
) -> Result<()> {
    let installed = install(mc_folder, mod_config, None, settings, event_sink);
    installed.await.map(drop)
}

/// [`install_modpack`] for a pack from Quadrant Sync, linked to its cloud copy
/// in the same change.
///
/// Fails with [`ErrorCode::CloudLinkNotSaved`] when the pack was installed but
/// the link couldn't be written. The pack is an ordinary local one then.
pub async fn install_synced_modpack(
    mc_folder: &Path,
    mod_config: InstalledModpack,
    link: &CloudLink,
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
) -> Result<CloudInstall> {
    let source = Some(CloudSource { link, asked: true });
    install(mc_folder, mod_config, source, settings, event_sink).await
}

/// [`install_synced_modpack`] for a pack nobody asked to update. One changed
/// here since it was last synced stays as it is, also when the change is made
/// during the download.
pub async fn update_synced_modpack(
    mc_folder: &Path,
    mod_config: InstalledModpack,
    link: &CloudLink,
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
) -> Result<CloudInstall> {
    let pack = PackDir::open(mc_folder, &mod_config.name)?;
    if has_unsynced_changes(&pack, &mod_config)? {
        return Ok(CloudInstall::HeldBack);
    }
    let source = Some(CloudSource { link, asked: false });
    install(mc_folder, mod_config, source, settings, event_sink).await
}

/// Whether `pack` has changes that weren't synced and `incoming` lacks.
fn has_unsynced_changes(pack: &PackDir, incoming: &InstalledModpack) -> Result<bool> {
    Ok(pack.changed_since_sync()? && pack.contents()? != incoming.contents())
}

/// The cloud pack an install takes its files from.
#[derive(Clone, Copy)]
struct CloudSource<'a> {
    link: &'a CloudLink,
    /// Whether the user asked for it, and so for what it replaces.
    asked: bool,
}

async fn install(
    mc_folder: &Path,
    mod_config: InstalledModpack,
    source: Option<CloudSource<'_>>,
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
) -> Result<CloudInstall> {
    let mut announced = AnnouncedInstall {
        modpack: mod_config.name.clone(),
        event_sink,
        finished: false,
    };
    let installed = install_files(mc_folder, mod_config, source, settings, event_sink).await?;
    announced.finished = installed != CloudInstall::HeldBack;
    Ok(installed)
}

/// Says that no more progress comes of an install that doesn't finish, also
/// when its future is dropped: signing out ends an automatic update that way.
pub(super) struct AnnouncedInstall<'a, E: EventSink> {
    pub modpack: String,
    pub event_sink: &'a E,
    pub finished: bool,
}

impl<E: EventSink> Drop for AnnouncedInstall<'_, E> {
    fn drop(&mut self) {
        if !self.finished {
            let modpack = std::mem::take(&mut self.modpack);
            self.event_sink
                .publish(HostEvent::ModpackDownloadFailed { modpack });
        }
    }
}

async fn install_files(
    mc_folder: &Path,
    mut mod_config: InstalledModpack,
    source: Option<CloudSource<'_>>,
    settings: &impl SettingsStore,
    event_sink: &impl EventSink,
) -> Result<CloudInstall> {
    validate_install_modpack_name(mc_folder, &mod_config.name)?;
    log::info!(
        "Installing modpack \"{}\" ({} mod(s))",
        mod_config.name,
        mod_config.mods.len()
    );

    let listed = mod_config.mods.len();
    let preferred = enabled_providers(&settings.entries()?).first().copied();
    keep_one_per_file(&mut mod_config.mods, preferred)?;
    let installed = if mod_config.mods.len() < listed {
        CloudInstall::Mended
    } else {
        CloudInstall::Same
    };

    let pack = PackDir::at(mc_folder, &mod_config.name);
    let modpack_folder = pack.path();
    let mut new_folder = {
        let _lock = pack.lock()?;
        let new_folder = NewPackFolder::create(&modpack_folder)?;
        if new_folder.is_some() && pack.is_importing()? {
            return Err(ErrorCode::ModpackExists.into());
        }
        new_folder
    };
    let old_mod_config = pack.manifest()?;

    enrich_unnamed_mods(&mut mod_config).await;
    // Only now every entry says what it is.
    let expected_files = files_of(&mod_config.mods)?;

    let staging = modpack_folder.join(format!(
        ".quadrant-install-{}",
        Utc::now().timestamp_nanos_opt().unwrap_or_default()
    ));
    std::fs::create_dir(&staging)?;
    let staging = StagingDir(staging);
    let downloaded = download_missing_files(
        &mut mod_config,
        &expected_files,
        &modpack_folder,
        &staging.0,
        old_mod_config.as_ref(),
        event_sink,
    )
    .await?;

    let lock = pack.lock()?;
    let current_mod_config = pack.manifest()?;
    if source.is_some_and(|source| !source.asked) {
        let contents =
            |manifest: &Option<InstalledModpack>| manifest.as_ref().map(InstalledModpack::contents);
        let changed_meanwhile = contents(&current_mod_config) != contents(&old_mod_config);
        if changed_meanwhile || has_unsynced_changes(&pack, &mod_config)? {
            return Ok(CloudInstall::HeldBack);
        }
    }
    let is_own_copy = source.is_some_and(|source| is_copy_of(&pack, &source.link.modpack_id));
    let (old_mods, old_server) =
        current_mod_config.map_or_else(Default::default, |old| (old.mods, old.server));
    if is_own_copy {
        // The cloud copy can't say which server the pack is for.
        mod_config.server = old_server;
    }
    let changing = pack.change(
        &lock,
        if is_own_copy {
            Reason::Synced
        } else {
            Reason::Replaced
        },
    );
    let mut files = FileSwap::new(&modpack_folder, &staging)?;
    move_files_in(
        &mut files,
        &staging.0,
        &modpack_folder,
        &old_mods,
        &mod_config.mods,
        &expected_files,
        is_own_copy,
    )?;
    // Only the notes stay with another pack, as nobody can write them again.
    pack.carry_rules(&lock, &old_mods, &mod_config.mods)?;
    if source.is_none() {
        // What another pack misses.
        files.remove(MISSING_FILES.as_ref())?;
    }

    // The link goes just before the manifest it belongs to, and stays with one
    // that can't be replaced.
    let old_link = pack.sync_info();
    pack.forget_sync_info(&lock)?;
    let contents = mod_config.contents();
    if let Err(error) = pack.write_manifest(&changing, mod_config) {
        if let Some(old_link) = old_link {
            let _ = pack.set_sync_info(&lock, &old_link);
        }
        return Err(error);
    }
    files.finished = true;
    if !is_own_copy && let Err(error) = pack.forget_rules(&lock) {
        log::warn!("Couldn't forget what was decided about the old mods: {error}");
    }
    if let Some(folder) = &mut new_folder {
        folder.installed = true;
    }
    drop(files);
    drop(staging);

    event_sink.publish(HostEvent::ModpackDownloadProgress {
        modpack: pack.name().to_string(),
        progress: Progress::DONE,
    });
    count_installed(settings, &downloaded);
    log::info!("Modpack installation complete");
    if let Some(CloudSource { link, .. }) = source {
        let info = SyncInfo {
            last_synced: link.synced_at.timestamp(),
            modpack_id: Some(link.modpack_id.clone()),
            contents: Some(contents),
        };
        pack.set_sync_info(&lock, &info)
            .context(ErrorCode::CloudLinkNotSaved)?;
    }
    Ok(installed)
}

/// How many files a pack install downloads at once. More only gets Quadrant
/// rate limited or reset by the CDNs.
pub(super) const DOWNLOAD_CONCURRENCY: usize = 6;

/// Fills `staging` with every entry's file that the pack folder does not
/// already hold, and records each entry's `sha512` in `mod_config`. An entry
/// that carries one must match it, or nothing is installed. Returns where each
/// file it downloaded from a provider came from.
async fn download_missing_files(
    mod_config: &mut InstalledModpack,
    files: &[FileInPack],
    modpack_folder: &Path,
    staging: &Path,
    old_mod_config: Option<&InstalledModpack>,
    event_sink: &impl EventSink,
) -> Result<Vec<Provider>> {
    let mods = &mut mod_config.mods;
    let total_mods = mods.len() as u64;
    let mut downloads = Vec::new();
    for (index, (mod_, file)) in mods.iter_mut().zip(files).enumerate() {
        // A version may keep its filename while changing its download URL.
        // Reuse only a file recorded as the same download in the old manifest.
        let same_download = old_mod_config.is_some_and(|old| {
            old.mods.iter().any(|old_mod| {
                old_mod.id == mod_.id
                    && old_mod.source == mod_.source
                    && old_mod.download_url == mod_.download_url
            })
        });
        if same_download
            && let Some(there) = entry_file(modpack_folder, mod_)
            && there.path.is_file()
        {
            let local_hash = tokio::task::spawn_blocking(move || hash_file(&there.path))
                .await??
                .sha512;
            match &mod_.sha512 {
                Some(expected) if !expected.eq_ignore_ascii_case(&local_hash) => {}
                _ => {
                    mod_.sha512 = Some(local_hash);
                    continue;
                }
            }
        }

        std::fs::create_dir_all(file.folder_in(staging))?;
        let download = download_mod(mod_.clone(), file.path_in(staging));
        downloads.push(async move { download.await.map(|hash| (index, hash)) });
    }

    // Dropping the stream on the first error cancels the downloads in flight.
    let mut downloads = futures::stream::iter(downloads).buffer_unordered(DOWNLOAD_CONCURRENCY);
    let mut downloaded = 0;
    let mut providers = Vec::new();
    while let Some(result) = downloads.next().await {
        let (index, hash) = result?;
        providers.extend(mods[index].source.site());
        mods[index].sha512 = Some(hash);
        downloaded += 1;
        // install_modpack sends 1.0 once the files are moved into the pack.
        event_sink.publish(HostEvent::ModpackDownloadProgress {
            modpack: mod_config.name.clone(),
            progress: Progress::of(downloaded, total_mods + 1),
        });
    }

    Ok(providers)
}

/// Streams one entry's file to `file` and returns its SHA-512, failing with
/// [`ErrorCode::Checksum`] when the entry records a different one.
async fn download_mod(mod_: InstalledMod, file: PathBuf) -> Result<String> {
    safe_download_file_name(&mod_.download_url, &mod_.source)?;
    let sha512 = match fetch(&mod_.download_url, &file, |_| {}).await {
        Err(error) if mod_.source == ModSource::Quadrant && is_not_found(&error) => {
            return Err(error.context(ErrorCode::UploadDeleted));
        }
        fetched => fetched?.sha512,
    };
    if mod_
        .sha512
        .as_ref()
        .is_some_and(|expected| !expected.eq_ignore_ascii_case(&sha512))
    {
        return Err(anyhow::Error::from(ErrorCode::Checksum));
    }
    Ok(sha512)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        fs::sha512_hex,
        models::{LocalModpack, ModLoader, ModType, Note, PackServer, modpack_path},
        modpacks::{
            edit::{create_modpack, set_modpack_sync_date},
            get_modpack, get_modpacks,
            items::{PackItem, RulesChange, set_rules},
            notes::change_note,
            set_server,
        },
        pack_dir::SYNC_INFO,
        settings,
        test_support::{
            ApiBase, CollectingEvents, MemorySettings, hashed, incoming, online_mod, read_manifest,
            seed_pack, setup_mc_folder,
        },
    };
    use httpmock::{Method::GET, MockServer};
    use tempfile::tempdir;

    #[tokio::test]
    async fn install_modpack_downloads_files_and_updates_usage() {
        let server = MockServer::start();
        let mod_jar = server.mock(|when, then| {
            when.method(GET).path("/mod.jar");
            then.status(200).body("mod-bytes");
        });

        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();
        let events = CollectingEvents::default();

        install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: String::new(),
                quadrant_version: String::new(),
                name: "alpha".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: vec![InstalledMod {
                    id: "mod-1".to_string(),
                    source: ModSource::Modrinth,
                    download_url: format!("{}/mod.jar", server.base_url()),
                    name: "Test Mod".to_string(),
                    download_count: 0,
                    version: String::new(),
                    mod_type: ModType::Unknown.into(),
                    slug: String::new(),
                    thumbnail_urls: Vec::new(),
                    description: String::new(),
                    license: String::new(),
                    mod_icon_url: String::new(),
                    sha512: None,
                }],
                server: None,
            },
            &store,
            &events,
        )
        .await
        .unwrap();

        mod_jar.assert();
        assert!(modpack_path(&mc_folder, "alpha").join("mod.jar").exists());
        let installed: InstalledModpack = serde_json::from_slice(
            &std::fs::read(modpack_path(&mc_folder, "alpha").join("modConfigV2.json")).unwrap(),
        )
        .unwrap();
        // An entry shared without a hash gets the one of the bytes written.
        assert_eq!(installed.mods[0].sha512, Some(sha512_hex(b"mod-bytes")));
        assert_eq!(store.get(&settings::MODRINTH_USAGE).unwrap(), 1);
        assert!(events.all().contains(&HostEvent::ModpackDownloadProgress {
            modpack: "alpha".to_string(),
            progress: Progress::DONE,
        }));
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn an_uploaded_file_served_gzipped_installs_as_the_original_jar() {
        use std::io::Write;
        let jar = b"PK\x03\x04uploaded jar bytes".to_vec();
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&jar).unwrap();
        let gzipped = encoder.finish().unwrap();
        let server = MockServer::start();
        let _base = ApiBase::set(&server.base_url());
        let redirect = server.mock(|when, then| {
            when.method(GET).path("/quadrant/uploads/files/abc/up.jar");
            then.status(302)
                .header("location", server.url("/bucket/abc"))
                .header("cache-control", "no-store");
        });
        let bucket = server.mock(|when, then| {
            when.method(GET).path("/bucket/abc");
            then.status(200)
                .header("content-encoding", "gzip")
                .header("content-type", "application/java-archive")
                .body(gzipped);
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();

        install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: String::new(),
                quadrant_version: String::new(),
                name: "alpha".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: vec![InstalledMod {
                    sha512: Some(sha512_hex(&jar)),
                    ..InstalledMod::minimal(
                        "abc".to_string(),
                        ModSource::Quadrant,
                        server.url("/quadrant/uploads/files/abc/up.jar"),
                    )
                }],
                server: None,
            },
            &store,
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        redirect.assert();
        bucket.assert();
        assert_eq!(
            std::fs::read(modpack_path(&mc_folder, "alpha").join("up.jar")).unwrap(),
            jar
        );
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn a_deleted_upload_is_reported_as_deleted() {
        let server = MockServer::start();
        let _base = ApiBase::set(&server.base_url());
        server.mock(|when, then| {
            when.method(GET)
                .path("/quadrant/uploads/files/abc/gone.jar");
            then.status(404).body("File not found");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();

        let error = install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: String::new(),
                quadrant_version: String::new(),
                name: "alpha".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: vec![InstalledMod {
                    sha512: Some("abc".to_string()),
                    ..InstalledMod::minimal(
                        "abc".to_string(),
                        ModSource::Quadrant,
                        server.url("/quadrant/uploads/files/abc/gone.jar"),
                    )
                }],
                server: None,
            },
            &store,
            &CollectingEvents::default(),
        )
        .await
        .unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorUploadDeleted"
        );
    }

    #[tokio::test]
    async fn a_refused_pack_download_does_not_ask_to_sign_in() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/refused.jar");
            then.status(403);
        });
        let (_dir, mc_folder) = setup_mc_folder();

        let error = install_modpack(
            &mc_folder,
            incoming(vec![online_mod("refused", server.url("/refused.jar"))]),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap_err();

        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorDownloadRefused"
        );
    }

    #[tokio::test]
    async fn install_modpack_replaces_changed_download_with_same_file_name() {
        let server = MockServer::start();
        let download = server.mock(|when, then| {
            when.method(GET).path("/v2/mod.jar");
            then.status(200).body("new version");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "alpha", "1.20.1", ModLoader::Fabric).unwrap();
        let folder = modpack_path(&mc_folder, "alpha");
        let mut pack: InstalledModpack =
            serde_json::from_slice(&std::fs::read(folder.join("modConfigV2.json")).unwrap())
                .unwrap();
        pack.mods = vec![online_mod(
            "mod",
            format!("{}/v1/mod.jar", server.base_url()),
        )];
        std::fs::write(
            folder.join("modConfigV2.json"),
            serde_json::to_vec(&pack).unwrap(),
        )
        .unwrap();
        std::fs::write(folder.join("mod.jar"), "old version").unwrap();
        pack.mods[0].download_url = format!("{}/v2/mod.jar", server.base_url());

        install_modpack(
            &mc_folder,
            pack.clone(),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        download.assert();
        assert_eq!(
            std::fs::read_to_string(folder.join("mod.jar")).unwrap(),
            "new version"
        );
        let installed: InstalledModpack =
            serde_json::from_slice(&std::fs::read(folder.join("modConfigV2.json")).unwrap())
                .unwrap();
        assert_eq!(installed.mods[0].download_url, pack.mods[0].download_url);
    }

    #[tokio::test]
    async fn install_modpack_rejects_duplicate_file_names_before_writing() {
        let (_dir, mc_folder) = setup_mc_folder();
        let result = install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: "2".to_string(),
                quadrant_version: String::new(),
                name: "alpha".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods: vec![
                    online_mod("one", "https://example.invalid/one/mod.jar".to_string()),
                    online_mod("two", "https://example.invalid/two/mod.jar".to_string()),
                ],
                server: None,
            },
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("Duplicate download file name")
        );
        assert!(!modpack_path(&mc_folder, "alpha").exists());
    }

    #[tokio::test]
    async fn install_modpack_rejects_names_that_alias_another_pack_or_file() {
        let (_dir, mc_folder) = setup_mc_folder();
        create_modpack(&mc_folder, "Survival", "1.20.1", ModLoader::Fabric).unwrap();
        let manifest = modpack_path(&mc_folder, "Survival").join("modConfigV2.json");
        let original = std::fs::read(&manifest).unwrap();
        let pack = |name: &str, mods: Vec<InstalledMod>| InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: name.to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods,
            server: None,
        };
        let install = |pack: InstalledModpack| {
            let mc_folder = mc_folder.clone();
            async move {
                install_modpack(
                    &mc_folder,
                    pack,
                    &MemorySettings::default(),
                    &CollectingEvents::default(),
                )
                .await
            }
        };

        for name in ["Survival.", "Survival ", "NUL"] {
            assert!(install(pack(name, Vec::new())).await.is_err(), "{name:?}");
        }
        for url in [
            "https://example.invalid/NUL.jar",
            "https://example.invalid/x.jar:s",
        ] {
            let mods = vec![online_mod("one", url.to_string())];
            assert!(install(pack("Survival", mods)).await.is_err(), "{url}");
        }
        let mods = vec![
            online_mod("one", "https://example.invalid/one/Sodium.jar".to_string()),
            online_mod("two", "https://example.invalid/two/sodium.jar".to_string()),
        ];
        let error = install(pack("Survival", mods)).await.unwrap_err();
        assert!(error.to_string().contains("Duplicate download file name"));
        assert_eq!(std::fs::read(&manifest).unwrap(), original);
    }

    #[tokio::test]
    async fn a_file_that_fails_its_hash_leaves_the_existing_pack_untouched() {
        let server = MockServer::start();
        let tampered = server.mock(|when, then| {
            when.method(GET).path("/new.jar");
            then.status(200).body("tampered bytes");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let old = online_mod("old", "https://example.invalid/old.jar".to_string());
        let manifest = seed_pack(&mc_folder, vec![old.clone()], &[("old.jar", "old")]);
        let new = online_mod("new", format!("{}/new.jar", server.base_url()));

        let error = install_modpack(
            &mc_folder,
            incoming(vec![hashed(new, b"expected bytes")]),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap_err();

        tampered.assert();
        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorChecksum"
        );
        let folder = modpack_path(&mc_folder, "alpha");
        assert_eq!(
            std::fs::read_to_string(folder.join("modConfigV2.json")).unwrap(),
            manifest
        );
        assert!(folder.join("old.jar").exists());
        assert!(!folder.join("new.jar").exists());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn install_modpack_verifies_hashes_and_records_reused_files() {
        let server = MockServer::start();
        let fresh = server.mock(|when, then| {
            when.method(GET).path("/fresh.jar");
            then.status(200).body("fresh bytes");
        });
        let replaced = server.mock(|when, then| {
            when.method(GET).path("/kept.jar");
            then.status(200).body("kept bytes");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let reused = online_mod("reused", format!("{}/reused.jar", server.base_url()));
        let kept = online_mod("kept", format!("{}/kept.jar", server.base_url()));
        seed_pack(
            &mc_folder,
            vec![reused.clone(), kept.clone()],
            &[
                ("reused.jar", "reused bytes"),
                ("kept.jar", "locally changed"),
            ],
        );
        let fresh_mod = online_mod("fresh", format!("{}/fresh.jar", server.base_url()));

        install_modpack(
            &mc_folder,
            incoming(vec![
                reused,
                hashed(kept, b"kept bytes"),
                hashed(fresh_mod, b"fresh bytes"),
            ]),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        fresh.assert();
        // The file on disk no longer matches the hash the pack names.
        replaced.assert();
        let installed = read_manifest(&mc_folder, "alpha");
        let hashes: Vec<_> = installed
            .mods
            .iter()
            .map(|mod_| mod_.sha512.clone().unwrap())
            .collect();
        assert_eq!(
            hashes,
            [b"reused bytes".as_slice(), b"kept bytes", b"fresh bytes"].map(sha512_hex)
        );
        assert_eq!(
            std::fs::read(modpack_path(&mc_folder, "alpha").join("kept.jar")).unwrap(),
            b"kept bytes"
        );
    }

    #[tokio::test]
    async fn install_modpack_removes_obsolete_files_named_under_an_older_url_policy() {
        let (_dir, mc_folder) = setup_mc_folder();
        let legacy = online_mod("legacy", "http://example.invalid/legacy.jar".to_string());
        seed_pack(&mc_folder, vec![legacy], &[("legacy.jar", "legacy")]);

        install_modpack(
            &mc_folder,
            incoming(Vec::new()),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        assert!(
            !modpack_path(&mc_folder, "alpha")
                .join("legacy.jar")
                .exists()
        );
        assert!(read_manifest(&mc_folder, "alpha").mods.is_empty());
    }

    #[tokio::test]
    async fn install_modpack_rejects_traversal_names_and_file_names() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();
        let events = CollectingEvents::default();

        let unsafe_pack = InstalledModpack {
            mod_config_version: String::new(),
            quadrant_version: String::new(),
            name: "../escape".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
            server: None,
        };
        assert!(
            install_modpack(&mc_folder, unsafe_pack, &store, &events)
                .await
                .is_err()
        );
        assert!(!mc_folder.join("escape").exists());

        let unsafe_file = InstalledModpack {
            mod_config_version: String::new(),
            quadrant_version: String::new(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: vec![online_mod(
                "unsafe",
                format!("{}/..%2Fescape.jar", server.base_url()),
            )],
            server: None,
        };
        assert!(
            install_modpack(&mc_folder, unsafe_file, &store, &events)
                .await
                .is_err()
        );
        assert!(!mc_folder.join("escape.jar").exists());
    }

    #[tokio::test]
    async fn failed_install_preserves_existing_pack_and_metadata() {
        let server = MockServer::start();
        let failed_download = server.mock(|when, then| {
            when.method(GET).path("/new.jar");
            then.status(500).body("failed");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let pack_folder = modpack_path(&mc_folder, "alpha");
        std::fs::create_dir_all(&pack_folder).unwrap();
        let old_pack = InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: "old".to_string(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: vec![online_mod(
                "old",
                "https://example.invalid/old.jar".to_string(),
            )],
            server: None,
        };
        let old_manifest = serde_json::to_string_pretty(&old_pack).unwrap();
        std::fs::write(pack_folder.join("modConfigV2.json"), &old_manifest).unwrap();
        std::fs::write(pack_folder.join("old.jar"), "old").unwrap();
        std::fs::write(pack_folder.join("quadrantSync.json"), "sync").unwrap();
        std::fs::write(pack_folder.join("notes.txt"), "user file").unwrap();

        let new_pack = InstalledModpack {
            mods: vec![online_mod("new", format!("{}/new.jar", server.base_url()))],
            quadrant_version: String::new(),
            ..old_pack
        };
        assert!(
            install_modpack(
                &mc_folder,
                new_pack,
                &MemorySettings::default(),
                &CollectingEvents::default(),
            )
            .await
            .is_err()
        );

        failed_download.assert_calls(3);
        assert_eq!(
            std::fs::read_to_string(pack_folder.join("modConfigV2.json")).unwrap(),
            old_manifest
        );
        assert!(pack_folder.join("old.jar").exists());
        assert!(pack_folder.join("quadrantSync.json").exists());
        assert!(pack_folder.join("notes.txt").exists());
        assert!(!pack_folder.join("new.jar").exists());
        assert!(!has_staging_folder(&pack_folder));
    }

    fn has_staging_folder(pack_folder: &Path) -> bool {
        std::fs::read_dir(pack_folder).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with(".quadrant-install-")
        })
    }

    #[test]
    fn a_staging_folder_goes_once_a_cancelled_download_lets_go_of_its_file() {
        let dir = tempdir().unwrap();
        let staging = dir.path().join(".quadrant-install-1");
        std::fs::create_dir(&staging).unwrap();
        // Opened without sharing deletion, which std's own files allow.
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true);
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
        let file = options.open(staging.join("partial.jar")).unwrap();
        let writer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(50));
            drop(file);
        });

        drop(StagingDir(staging.clone()));

        assert!(!staging.exists());
        writer.join().unwrap();
    }

    #[tokio::test]
    async fn a_failed_first_install_leaves_only_files_it_did_not_bring() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/good.jar");
            then.status(200).body("good");
        });
        let mut missing = server.mock(|when, then| {
            when.method(GET).path("/missing.jar");
            then.status(404);
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let pack_folder = modpack_path(&mc_folder, "alpha");
        let pack = incoming(
            ["good", "missing"]
                .map(|id| online_mod(id, server.url(format!("/{id}.jar"))))
                .to_vec(),
        );
        let store = MemorySettings::default();
        let events = CollectingEvents::default();

        assert!(
            install_modpack(&mc_folder, pack.clone(), &store, &events)
                .await
                .is_err()
        );
        assert!(!pack_folder.exists());
        assert!(get_modpacks(&mc_folder, false).await.unwrap().is_empty());

        // The folder was there before this attempt, even with no manifest.
        std::fs::create_dir(&pack_folder).unwrap();
        assert!(
            install_modpack(&mc_folder, pack.clone(), &store, &events)
                .await
                .is_err()
        );
        assert!(pack_folder.exists());
        std::fs::remove_dir(&pack_folder).unwrap();

        missing.delete();
        server.mock(|when, then| {
            when.method(GET).path("/missing.jar");
            then.status(200).body("found");
        });
        install_modpack(&mc_folder, pack, &store, &events)
            .await
            .unwrap();
        assert!(pack_folder.join("good.jar").exists());
        assert!(pack_folder.join("missing.jar").exists());
    }

    #[tokio::test]
    async fn replacing_a_synced_pack_drops_its_cloud_link() {
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, Vec::new(), &[]);
        set_modpack_sync_date(&mc_folder, 42, "alpha", Some("cloud-1")).unwrap();
        let linked_to = async || {
            let pack = get_modpack(&mc_folder, "alpha").await.unwrap().unwrap();
            (pack.modpack_id, pack.last_synced)
        };
        assert_eq!(linked_to().await, (Some("cloud-1".to_string()), 42_000));

        install_modpack(
            &mc_folder,
            incoming(Vec::new()),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();
        assert_eq!(linked_to().await, (None, 0));

        // What every install of a cloud pack does next.
        set_modpack_sync_date(&mc_folder, 43, "alpha", Some("cloud-1")).unwrap();
        assert_eq!(linked_to().await, (Some("cloud-1".to_string()), 43_000));
    }

    #[tokio::test]
    async fn an_install_that_cant_place_its_files_leaves_the_pack_as_it_was() {
        let server = MockServer::start();
        for path in ["/a.jar", "/new.jar", "/z.jar"] {
            server.mock(|when, then| {
                when.method(GET).path(path);
                then.status(200).body("new");
            });
        }
        let (_dir, mc_folder) = setup_mc_folder();
        let old = ["a", "old", "z"].map(|id| {
            let url = format!("https://example.invalid/{id}.jar");
            online_mod(id, url)
        });
        let old_files = ["a.jar", "old.jar", "z.jar"].map(|name| (name, "old"));
        seed_pack(&mc_folder, old.to_vec(), &old_files);
        set_modpack_sync_date(&mc_folder, 42, "alpha", Some("cloud-1")).unwrap();
        // Like a jar the game holds open, a folder can't be replaced.
        let in_the_way = modpack_path(&mc_folder, "alpha").join("new.jar");
        std::fs::create_dir(in_the_way).unwrap();

        let new = ["a", "new", "z"].map(|id| online_mod(id, server.url(format!("/{id}.jar"))));
        install_modpack(
            &mc_folder,
            incoming(new.to_vec()),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap_err();

        let pack = get_modpack(&mc_folder, "alpha").await.unwrap().unwrap();
        assert_eq!(pack.modpack_id.as_deref(), Some("cloud-1"));
        assert_eq!(pack.mods.len(), 3);
        let folder = modpack_path(&mc_folder, "alpha");
        for (name, contents) in old_files {
            let kept = std::fs::read_to_string(folder.join(name)).unwrap();
            assert_eq!(kept, contents, "{name}");
        }
        assert!(!has_staging_folder(&folder));
    }

    #[tokio::test]
    async fn dropped_install_removes_its_staging_folder() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/slow.jar");
            then.status(200)
                .delay(std::time::Duration::from_secs(10))
                .body("slow");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: vec![online_mod(
                "slow",
                format!("{}/slow.jar", server.base_url()),
            )],
            server: None,
        };
        let store = MemorySettings::default();
        let events = CollectingEvents::default();
        let install = install_modpack(&mc_folder, pack, &store, &events);
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(300), install)
                .await
                .is_err()
        );

        assert!(!modpack_path(&mc_folder, "alpha").exists());
    }

    #[tokio::test]
    async fn files_that_never_reach_the_modpack_do_not_count_as_usage() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/mod.jar");
            then.status(200).body("jar");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        seed_pack(&mc_folder, Vec::new(), &[]);
        // Nothing can be moved over a folder that isn't empty.
        let in_the_way = modpack_path(&mc_folder, "alpha").join("mod.jar/kept");
        std::fs::create_dir_all(in_the_way).unwrap();
        let mod_ = InstalledMod {
            name: "Mod".to_string(),
            source: ModSource::Modrinth,
            ..online_mod("mod", server.url("/mod.jar"))
        };
        let store = MemorySettings::default();

        let installed = install_modpack(
            &mc_folder,
            incoming(vec![mod_]),
            &store,
            &CollectingEvents::default(),
        )
        .await;

        installed.unwrap_err();
        assert_eq!(store.get(&settings::MODRINTH_USAGE).unwrap(), 0);
    }

    #[tokio::test]
    async fn install_modpack_counts_provider_usage_once_per_install() {
        let server = MockServer::start();
        let jars = server.mock(|when, then| {
            when.method(GET).path_includes("/many-");
            then.status(200).body("jar");
        });
        let (_dir, mc_folder) = setup_mc_folder();
        let store = MemorySettings::default();
        store.set(&settings::MODRINTH_USAGE, 5).unwrap();
        let events = CollectingEvents::default();
        let mods = (0..(DOWNLOAD_CONCURRENCY * 2 + 1))
            .map(|index| {
                InstalledMod::minimal(
                    format!("mod-{index}"),
                    ModSource::Modrinth,
                    format!("{}/many-{index}.jar", server.base_url()),
                )
            })
            .map(|mod_| InstalledMod {
                name: mod_.id.clone(),
                ..mod_
            })
            .collect::<Vec<_>>();
        let total = mods.len();
        install_modpack(
            &mc_folder,
            InstalledModpack {
                mod_config_version: "2".to_string(),
                quadrant_version: String::new(),
                name: "many".to_string(),
                version: "1.20.1".to_string(),
                mod_loader: ModLoader::Fabric,
                mods,
                server: None,
            },
            &store,
            &events,
        )
        .await
        .unwrap();

        jars.assert_calls(total);
        assert_eq!(
            store.get(&settings::MODRINTH_USAGE).unwrap(),
            5 + total as i64
        );
        let progress: Vec<Progress> = events
            .all()
            .into_iter()
            .filter_map(|event| match event {
                HostEvent::ModpackDownloadProgress { modpack, progress } => {
                    assert_eq!(modpack, "many");
                    Some(progress)
                }
                _ => None,
            })
            .collect();
        assert_eq!(progress.len(), total + 1);
        assert!(progress.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(progress.iter().filter(|value| value.is_done()).count(), 1);
        assert!(!has_staging_folder(&modpack_path(&mc_folder, "many")));
    }

    /// A pack of two files, the second of which turns out to be gone after
    /// `delay`.
    fn half_served_pack(server: &MockServer, delay: std::time::Duration) -> InstalledModpack {
        server.mock(|when, then| {
            when.method(GET).path("/here.jar");
            then.status(200).body("jar");
        });
        server.mock(|when, then| {
            when.method(GET).path("/gone.jar");
            then.status(404).delay(delay);
        });
        InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: "alpha".to_string(),
            version: "1.20.1".to_string(),
            mod_loader: ModLoader::Fabric,
            mods: ["here", "gone"]
                .map(|id| online_mod(id, server.url(format!("/{id}.jar"))))
                .to_vec(),
            server: None,
        }
    }

    fn one_file_and_no_more() -> [HostEvent; 2] {
        let modpack = || "alpha".to_string();
        [
            HostEvent::ModpackDownloadProgress {
                modpack: modpack(),
                progress: Progress::of(1, 3),
            },
            HostEvent::ModpackDownloadFailed { modpack: modpack() },
        ]
    }

    #[tokio::test]
    async fn an_install_that_fails_halfway_says_that_no_more_progress_comes() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = half_served_pack(&server, std::time::Duration::from_millis(300));
        let events = CollectingEvents::default();

        install_modpack(&mc_folder, pack, &MemorySettings::default(), &events)
            .await
            .unwrap_err();

        assert_eq!(events.all(), one_file_and_no_more());
    }

    #[tokio::test]
    async fn an_install_given_up_halfway_says_that_no_more_progress_comes() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = half_served_pack(&server, std::time::Duration::from_secs(60));
        let events = CollectingEvents::default();
        let settings = MemorySettings::default();
        let first_progress = async {
            while events.all().is_empty() {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };

        tokio::select! {
            installed = install_modpack(&mc_folder, pack, &settings, &events) => {
                panic!("nothing gave it up: {installed:?}")
            }
            () = first_progress => {}
        }

        assert_eq!(events.all(), one_file_and_no_more());
    }

    async fn install_cloud_copy(
        mc_folder: &Path,
        version: &str,
        events: &impl EventSink,
    ) -> Result<LocalModpack> {
        let pack = InstalledModpack {
            mod_config_version: "2".to_string(),
            quadrant_version: String::new(),
            name: "pack".to_string(),
            version: version.to_string(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
            server: None,
        };
        let link = CloudLink {
            modpack_id: "cloud".to_string(),
            synced_at: chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap(),
        };
        install_synced_modpack(mc_folder, pack, &link, &MemorySettings::default(), events).await?;
        Ok(get_modpack(mc_folder, "pack").await?.unwrap())
    }

    #[tokio::test]
    async fn a_cloud_pack_is_linked_as_it_is_installed() {
        let (_dir, mc_folder) = setup_mc_folder();
        let installed = install_cloud_copy(&mc_folder, "1.21.1", &CollectingEvents::default())
            .await
            .unwrap();
        assert_eq!(installed.modpack_id.as_deref(), Some("cloud"));
        assert_eq!(installed.last_synced, 1_700_000_000_000);
    }

    /// Puts a folder where the link goes once the pack's files are in place.
    struct BlocksTheLink(PathBuf);

    impl EventSink for BlocksTheLink {
        fn publish(&self, event: HostEvent) {
            if let HostEvent::ModpackDownloadProgress { progress, .. } = event
                && progress.is_done()
            {
                std::fs::create_dir(self.0.join(SYNC_INFO)).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn a_cloud_pack_that_cant_be_linked_is_an_unsynced_one() {
        let (_dir, mc_folder) = setup_mc_folder();
        install_cloud_copy(&mc_folder, "1.20.1", &CollectingEvents::default())
            .await
            .unwrap();

        let blocked = BlocksTheLink(modpack_path(&mc_folder, "pack"));
        let error = install_cloud_copy(&mc_folder, "1.21.1", &blocked)
            .await
            .unwrap_err();
        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorCloudLinkNotSaved"
        );
        let installed = get_modpack(&mc_folder, "pack").await.unwrap().unwrap();
        assert_eq!(installed.version, "1.21.1");
        assert_eq!((installed.modpack_id, installed.last_synced), (None, 0));
    }

    #[test]
    fn an_install_says_whose_pack_it_replaces() {
        let (_dir, mc_folder) = setup_mc_folder();
        let replaced = |cloud_id| replaced_by_install(&mc_folder, "pack", cloud_id).unwrap();
        assert_eq!(replaced(None), Replaced::Nothing);

        create_modpack(&mc_folder, "pack", "1.21.1", ModLoader::Fabric).unwrap();
        assert_eq!(replaced(None), Replaced::AnotherPack);
        assert_eq!(replaced(Some("one")), Replaced::AnotherPack);

        // Synced by a version that didn't record with which cloud pack.
        set_modpack_sync_date(&mc_folder, 1, "pack", None).unwrap();
        assert_eq!(replaced(Some("one")), Replaced::OwnCopy);

        set_modpack_sync_date(&mc_folder, 1, "pack", Some("one")).unwrap();
        assert_eq!(replaced(Some("one")), Replaced::OwnCopy);
        assert_eq!(replaced(Some("two")), Replaced::AnotherPack);
        assert_eq!(replaced(None), Replaced::AnotherPack);
        assert!(replaced_by_install(&mc_folder, "../pack", None).is_err());

        change(&mc_folder, "mine").unwrap();
        assert_eq!(replaced(Some("one")), Replaced::ChangedCopy);
        assert_eq!(replaced(Some("two")), Replaced::AnotherPack);
    }

    /// Adds a mod to the pack, as an install into it does.
    fn change(mc_folder: &Path, id: &str) -> Result<()> {
        PackDir::open(mc_folder, "pack")?.edit(|manifest| {
            let entry = online_mod(id, format!("https://example.invalid/{id}.jar"));
            manifest.mods.push(entry);
            Ok(())
        })
    }

    /// Installs a mod into the pack while an update of it downloads.
    struct ChangesThePack(PathBuf);

    impl EventSink for ChangesThePack {
        fn publish(&self, event: HostEvent) {
            if let HostEvent::ModpackDownloadProgress { progress, .. } = event {
                assert!(!progress.is_done(), "the update was installed");
                change(&self.0, "mine").unwrap();
                std::fs::write(modpack_path(&self.0, "pack").join("mine.jar"), "mine").unwrap();
            }
        }
    }

    #[tokio::test]
    async fn an_unasked_update_leaves_a_pack_changed_while_it_downloads() {
        let server = MockServer::start();
        server.mock(|when, then| {
            when.method(GET).path("/new.jar");
            then.status(200).body("new");
        });
        let link = CloudLink {
            modpack_id: "cloud".to_string(),
            synced_at: chrono::DateTime::from_timestamp(1_700_000_100, 0).unwrap(),
        };
        // An older version's link doesn't say what was synced.
        for old_link in [false, true] {
            let (_dir, mc_folder) = setup_mc_folder();
            install_cloud_copy(&mc_folder, "1.21.1", &CollectingEvents::default())
                .await
                .unwrap();
            if old_link {
                let pack = PackDir::open(&mc_folder, "pack").unwrap();
                let info = SyncInfo {
                    contents: None,
                    ..pack.sync_info().unwrap()
                };
                pack.set_sync_info(&pack.lock().unwrap(), &info).unwrap();
            }
            let update = InstalledModpack {
                name: "pack".to_string(),
                ..incoming(vec![online_mod("new", server.url("/new.jar"))])
            };
            let events = ChangesThePack(mc_folder.clone());
            let settings = MemorySettings::default();

            let updated =
                update_synced_modpack(&mc_folder, update, &link, &settings, &events).await;

            assert_eq!(updated.unwrap(), CloudInstall::HeldBack);
            let pack = get_modpack(&mc_folder, "pack").await.unwrap().unwrap();
            assert_eq!(pack.mods[0].id, "mine");
            assert_eq!(pack.last_synced, 1_700_000_000_000);
            let folder = modpack_path(&mc_folder, "pack");
            assert!(folder.join("mine.jar").exists());
            assert!(!folder.join("new.jar").exists());
        }
    }

    #[tokio::test]
    async fn an_unasked_update_to_what_the_pack_already_is_goes_through() {
        let (_dir, mc_folder) = setup_mc_folder();
        install_cloud_copy(&mc_folder, "1.21.1", &CollectingEvents::default())
            .await
            .unwrap();
        let pack = PackDir::open(&mc_folder, "pack").unwrap();
        let link = CloudLink {
            modpack_id: "cloud".to_string(),
            synced_at: chrono::DateTime::from_timestamp(1_700_000_100, 0).unwrap(),
        };
        pack.edit(|manifest| {
            manifest.version = "1.21.2".to_string();
            Ok(())
        })
        .unwrap();
        let update = async |version: &str| {
            let mut update = pack.manifest().unwrap().unwrap();
            update.version = version.to_string();
            let (settings, events) = (MemorySettings::default(), CollectingEvents::default());
            let updated = update_synced_modpack(&mc_folder, update, &link, &settings, &events);
            updated.await.unwrap()
        };
        assert_eq!(update("1.21.3").await, CloudInstall::HeldBack);
        assert_eq!(update("1.21.2").await, CloudInstall::Same);
        assert_eq!(
            update("1.21.3").await,
            CloudInstall::Same,
            "nothing here is unsynced by now"
        );
    }

    fn jars_of(mc_folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = std::fs::read_dir(modpack_path(mc_folder, "pack"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".jar"))
            .collect();
        names.sort();
        names
    }

    /// A pack called "pack" with a mod that is off, one that will get another
    /// file while it is off, and one that is on. The first is locked.
    async fn pack_with_mods_off(mc_folder: &Path, server: &MockServer) -> PackDir {
        for name in ["kept", "old", "new", "on"] {
            server.mock(|when, then| {
                when.method(GET).path(format!("/{name}.jar"));
                then.status(200).body(name);
            });
        }
        install_cloud_copy(mc_folder, "1.21.1", &CollectingEvents::default())
            .await
            .unwrap();
        let pack = PackDir::open(mc_folder, "pack").unwrap();
        let at = |id: &str, file: &str| online_mod(id, server.url(format!("/{file}.jar")));
        let mods = vec![at("kept", "kept"), at("changed", "old"), at("on", "on")];
        pack.edit(|manifest| {
            manifest.mods = mods.clone();
            Ok(())
        })
        .unwrap();
        for (name, contents) in [
            ("kept.jar.disabled", "kept"),
            ("old.jar.disabled", "old"),
            ("on.jar", "on"),
            ("mine.jar.disabled", "mine"),
        ] {
            std::fs::write(pack.path().join(name), contents).unwrap();
        }
        let lock = RulesChange {
            locked: Some(true),
            ..RulesChange::default()
        };
        set_rules(&pack, &[PackItem::of(&mods[0])], lock).unwrap();
        pack
    }

    fn with_the_new_file(server: &MockServer) -> InstalledModpack {
        let at = |id: &str, file: &str| online_mod(id, server.url(format!("/{file}.jar")));
        InstalledModpack {
            name: "pack".to_string(),
            ..incoming(vec![
                at("kept", "kept"),
                at("changed", "new"),
                at("on", "on"),
            ])
        }
    }

    #[tokio::test]
    async fn the_packs_own_cloud_copy_leaves_off_what_is_off_and_keeps_the_server() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = pack_with_mods_off(&mc_folder, &server).await;
        let ours = PackServer::new("Ours", "play.example.net").unwrap();
        let was_changed = pack.changed_since_sync().unwrap();
        set_server(&mc_folder, "pack", Some(ours.clone())).unwrap();
        assert_eq!(pack.changed_since_sync().unwrap(), was_changed);
        let link = CloudLink {
            modpack_id: "cloud".to_string(),
            synced_at: chrono::DateTime::from_timestamp(1_700_000_100, 0).unwrap(),
        };

        install_synced_modpack(
            &mc_folder,
            with_the_new_file(&server),
            &link,
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        assert_eq!(
            jars_of(&mc_folder),
            [
                "kept.jar.disabled",
                "mine.jar.disabled",
                "new.jar.disabled",
                "on.jar"
            ]
        );
        assert_eq!(pack.rules().ids().count(), 1);
        assert_eq!(pack.manifest().unwrap().unwrap().server, Some(ours));
    }

    #[tokio::test]
    async fn another_pack_in_its_place_is_all_on_and_has_its_own_server() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = pack_with_mods_off(&mc_folder, &server).await;
        let ours = PackServer::new("Ours", "play.example.net").unwrap();
        set_server(&mc_folder, "pack", Some(ours)).unwrap();
        let note = |note: &mut Note| note.text = "Ours".into();
        change_note(&pack, None, note).unwrap();

        install_modpack(
            &mc_folder,
            with_the_new_file(&server),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        // The file nobody listed isn't the old pack's to take along.
        assert_eq!(
            jars_of(&mc_folder),
            ["kept.jar", "mine.jar.disabled", "new.jar", "on.jar"]
        );
        assert_eq!(pack.manifest().unwrap().unwrap().server, None);
        assert_eq!(pack.rules().ids().count(), 0);
        assert_eq!(pack.notes().pack.text, "Ours");
    }

    #[tokio::test]
    async fn an_install_that_fails_at_the_end_turns_nothing_on() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = pack_with_mods_off(&mc_folder, &server).await;
        let before = jars_of(&mc_folder);
        // The new file has a folder in its place that can't be moved away.
        std::fs::create_dir(pack.path().join("new.jar")).unwrap();

        let (settings, events) = (MemorySettings::default(), CollectingEvents::default());
        let installed = install_modpack(&mc_folder, with_the_new_file(&server), &settings, &events);
        assert!(installed.await.is_err());

        std::fs::remove_dir(pack.path().join("new.jar")).unwrap();
        assert_eq!(jars_of(&mc_folder), before);
        assert_eq!(pack.rules().ids().count(), 1);
    }

    /// Every file of the pack "alpha" but the manifest, with what is in it.
    fn files_with_contents(folder: &Path) -> Vec<(String, String)> {
        let mut found = Vec::new();
        for place in ["", "resourcepacks", "shaderpacks"] {
            let Ok(entries) = std::fs::read_dir(folder.join(place)) else {
                continue;
            };
            for path in entries.map(|entry| entry.unwrap().path()) {
                if path.is_file() && !path.ends_with(crate::pack_dir::MANIFEST) {
                    let name = path.strip_prefix(folder).unwrap().to_string_lossy();
                    let name = name.replace('\\', "/");
                    found.push((name, std::fs::read_to_string(&path).unwrap()));
                }
            }
        }
        found.sort();
        found
    }

    /// The pack "alpha" as an older version left it, and what replaces it: a
    /// resource pack that stays, one with a new version and a new shader.
    fn pack_with_content(mc_folder: &Path, server: &MockServer) -> InstalledModpack {
        for name in ["Look.zip", "New.zip", "Glow.zip", "a.jar"] {
            server.mock(|when, then| {
                when.method(GET).path(format!("/{name}"));
                then.status(200).body(format!("new {name}"));
            });
        }
        let at = |mod_type: ModType, id: &str, file: &str| InstalledMod {
            mod_type: mod_type.into(),
            ..online_mod(id, server.url(format!("/{file}")))
        };
        let look = at(ModType::ResourcePack, "look", "Look.zip");
        seed_pack(
            mc_folder,
            vec![
                look.clone(),
                at(ModType::ResourcePack, "changes", "Old.zip"),
                at(ModType::ShaderPack, "goes", "Goes.zip"),
            ],
            &[
                ("Look.zip", "look"),
                ("Old.zip", "old"),
                ("shaderpacks/Goes.zip", "goes"),
                ("shaderpacks/Mine.zip", "mine"),
                ("resourcepacks/Mine.zip", "mine"),
            ],
        );
        incoming(vec![
            at(ModType::Mod, "a", "a.jar"),
            look,
            at(ModType::ResourcePack, "changes", "New.zip"),
            at(ModType::ShaderPack, "glow", "Glow.zip"),
        ])
    }

    fn owned(files: &[(&str, &str)]) -> Vec<(String, String)> {
        let owned = |(name, text): &(&str, &str)| (name.to_string(), text.to_string());
        files.iter().map(owned).collect()
    }

    #[tokio::test]
    async fn resource_packs_and_shaders_are_installed_into_their_folders() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let new = pack_with_content(&mc_folder, &server);
        for _ in 0..2 {
            let settings = MemorySettings::default();
            install_modpack(
                &mc_folder,
                new.clone(),
                &settings,
                &CollectingEvents::default(),
            )
            .await
            .unwrap();
            assert_eq!(
                files_with_contents(&modpack_path(&mc_folder, "alpha")),
                owned(&[
                    ("a.jar", "new a.jar"),
                    ("resourcepacks/Look.zip", "look"),
                    ("resourcepacks/Mine.zip", "mine"),
                    ("resourcepacks/New.zip", "new New.zip"),
                    ("shaderpacks/Glow.zip", "new Glow.zip"),
                    ("shaderpacks/Mine.zip", "mine"),
                ])
            );
        }
    }

    #[tokio::test]
    async fn an_install_that_cant_place_a_shader_puts_everything_back() {
        let server = MockServer::start();
        let (_dir, mc_folder) = setup_mc_folder();
        let new = pack_with_content(&mc_folder, &server);
        let folder = modpack_path(&mc_folder, "alpha");
        let before = files_with_contents(&folder);
        std::fs::create_dir(folder.join("shaderpacks/Glow.zip")).unwrap();
        let settings = MemorySettings::default();
        install_modpack(&mc_folder, new, &settings, &CollectingEvents::default())
            .await
            .unwrap_err();
        assert_eq!(files_with_contents(&folder), before);
        assert_eq!(read_manifest(&mc_folder, "alpha").mods.len(), 3);
        assert!(!has_staging_folder(&folder));
    }
}
