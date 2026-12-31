//! Installing a mod, a resource pack or a shader pack from its provider. A
//! whole modpack comes from its list of mods ([`modpack`]) or from a file
//! ([`import`]).

use crate::{
    Result,
    download::{download_file_name, get_file, safe_download_file_name},
    error::ErrorCode,
    events::{HostEvent, ModProgress, ModStage, Progress},
    fs::{Hasher, copy_hashing, write_atomically},
    game_dir::{ContentKind, GameDir},
    models::{InstalledMod, ModLoader, ModSource, ModType, UniversalModFile},
    modpacks::enrich::enrich_installed_mod,
    pack_dir::PackDir,
    ports::{EventSink, SettingsStore},
    providers::{Project, Provider},
    settings::{self, Setting},
    twins::enabled_providers,
};
use std::path::Path;

pub mod import;
pub mod modpack;
mod newest;

use newest::Wanted;

/// A project on the provider that has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectRef {
    pub provider: Provider,
    /// The project's id or, on Modrinth, its slug.
    pub id: String,
}

/// Which of a project's files to install.
#[derive(Debug, Clone, PartialEq)]
pub enum FileChoice {
    /// The newest for this version and, unless it is a resource or shader
    /// pack, this loader.
    Newest {
        minecraft: String,
        loader: ModLoader,
        /// The project's record, when its file may come from the same mod on
        /// the other provider: the one the settings prefer, or else the one
        /// that has a file. `None` takes only the project's own.
        record: Option<Box<Project>>,
    },
    /// The one with this id, which Modrinth calls a version.
    Exact(String),
    /// The one an update check found.
    Resolved(UniversalModFile),
}

/// Where a file goes.
#[derive(Debug, Clone, PartialEq)]
pub enum InstallTarget {
    /// A mod: its jar goes into the pack and its entry into the manifest.
    Pack(PackDir),
    /// A resource or shader pack, copied into each game folder.
    GameDirs {
        kind: ContentKind,
        dirs: Vec<GameDir>,
    },
}

impl InstallTarget {
    /// The modpack whose mods it adds to.
    pub fn modpack(&self) -> Option<&str> {
        match self {
            Self::Pack(pack) => Some(pack.name()),
            Self::GameDirs { .. } => None,
        }
    }
}

/// Downloads one of a project's files, if there is somewhere to put it, and
/// puts it there. It is downloaded once, however many folders it goes to, and
/// [`HostEvent::ModProgress`] tells how far it is, under the id of `project`
/// even if the file comes from the other provider. A file the user asked for
/// counts as usage once it is installed, and an update doesn't.
pub async fn install(
    project: &ProjectRef,
    file: FileChoice,
    target: InstallTarget,
    settings: &impl SettingsStore,
    events: &impl EventSink,
) -> Result<()> {
    log::info!("Installing {project:?} into {target:?}");
    match &target {
        InstallTarget::Pack(pack) => {
            pack.manifest_or_empty()?;
        }
        InstallTarget::GameDirs { dirs, .. } if dirs.is_empty() => {
            return Err(ErrorCode::InvalidRequest.into());
        }
        InstallTarget::GameDirs { .. } => {}
    }

    let is_update = matches!(file, FileChoice::Resolved(_));
    let (ProjectRef { provider, id }, file) = match file {
        FileChoice::Newest {
            minecraft,
            loader,
            record,
        } => {
            let wanted = Wanted {
                minecraft,
                loader,
                mod_type: match target {
                    InstallTarget::Pack(_) => ModType::Mod,
                    InstallTarget::GameDirs { kind, .. } => kind.mod_type(),
                },
            };
            match record {
                Some(record) => {
                    let enabled = enabled_providers(&settings.entries()?);
                    wanted.of_either(project, &record, &enabled).await?
                }
                None => (project.clone(), wanted.of(project).await?),
            }
        }
        FileChoice::Exact(file_id) => {
            let file = project.provider.file(&project.id, &file_id).await?;
            (project.clone(), file)
        }
        FileChoice::Resolved(file) => (project.clone(), file),
    };
    if file.is_barred() {
        return Err(ErrorCode::ThirdPartyDownloadDisabled.into());
    }
    log::info!("Its file is {} of {id} at {provider:?}", file.file_name);
    let source = ModSource::from(provider);
    let file_name = safe_download_file_name(&file.download_url, &source)?;
    let entry = InstalledMod::minimal(id.clone(), source, file.download_url.clone());

    let modpack = target.modpack().map(str::to_string);
    let report = |stage, progress| {
        events.publish(HostEvent::ModProgress(ModProgress {
            mod_id: project.id.clone(),
            modpack: modpack.clone(),
            stage,
            progress,
        }))
    };
    let download = get_file(file, |progress| report(ModStage::Download, progress)).await?;
    report(ModStage::Install, Progress::new(0.5));
    match target {
        InstallTarget::Pack(pack) => {
            let entry = enrich_installed_mod(entry.clone())
                .await
                .unwrap_or_else(|error| {
                    log::warn!("Failed to look up the details of {id}: {error}");
                    entry
                });
            let put = move || put_in_pack(&pack, &download, &file_name, entry);
            tokio::task::spawn_blocking(put).await??;
        }
        InstallTarget::GameDirs { kind, dirs } => {
            let put = move || {
                dirs.iter()
                    .try_for_each(|dir| put_in_game_dir(dir, kind, &download, &file_name))
            };
            tokio::task::spawn_blocking(put).await??;
        }
    }
    report(ModStage::Install, Progress::DONE);

    if !is_update {
        count_installed(settings, &[provider]);
    }
    Ok(())
}

/// Puts a mod's file into a pack instead of the files the mod had there, and
/// records it with the SHA-512 of the bytes written. Another entry that names
/// the same file goes too: its file is gone, and a pack that lists one twice
/// can't be installed.
fn put_in_pack(
    pack: &PackDir,
    file: &Path,
    file_name: &str,
    mut installed: InstalledMod,
) -> Result<()> {
    pack.edit_or_create(|manifest| {
        let target = pack.path().join(file_name);
        installed.sha512 = Some(copy_into_place(file, &target)?);
        // Compare resolved paths: on a case-insensitive filesystem `Sodium.jar`
        // and `sodium.jar` are the jar that was just written.
        let target = std::fs::canonicalize(target)?;
        let is_target = |existing: &InstalledMod| {
            download_file_name(&existing.download_url)
                .and_then(|name| std::fs::canonicalize(pack.path().join(name)).ok())
                .is_some_and(|file| file == target)
        };
        let (replaced, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut manifest.mods)
            .into_iter()
            .partition(|existing| existing.is_same_mod(&installed) || is_target(existing));
        // Old jars go before the manifest is committed: if one is locked (the
        // game is running), its entry survives and a retry still finds the jar.
        for old_name in replaced
            .iter()
            .filter_map(|existing| download_file_name(&existing.download_url))
        {
            if let Ok(old_file) = std::fs::canonicalize(pack.path().join(old_name))
                && old_file != target
                && old_file.is_file()
            {
                std::fs::remove_file(old_file)?;
            }
        }
        manifest.mods = kept;
        manifest.mods.push(installed);
        Ok(())
    })
}

fn put_in_game_dir(dir: &GameDir, kind: ContentKind, file: &Path, file_name: &str) -> Result<()> {
    let folder = dir.content_folder(kind);
    std::fs::create_dir_all(&folder)?;
    copy_into_place(file, &folder.join(file_name))?;
    Ok(())
}

/// Copies `file` over `target` in one step and returns its SHA-512.
fn copy_into_place(file: &Path, target: &Path) -> Result<String> {
    // Writing through a link would replace whatever file it points at.
    if target.is_symlink() {
        return Err(anyhow::Error::from(ErrorCode::FileAccess));
    }
    let mut source_file = std::fs::File::open(file)?;
    let mut sha512 = String::new();
    write_atomically(target, |target| {
        sha512 = copy_hashing::<Hasher>(&mut source_file, target)?.sha512;
        Ok(())
    })?;
    Ok(sha512)
}

/// Adds installed files, named by where each came from, to the usage report.
/// They are installed by now, so a count that fails is only logged.
pub(crate) fn count_installed(settings: &impl SettingsStore, files: &[Provider]) {
    if files.is_empty() {
        return;
    }
    let counted = settings.edit(|values| {
        for provider in files {
            usage_setting(*provider).add(values, 1);
        }
    });
    if let Err(error) = counted {
        log::warn!("Failed to count {} installed file(s): {error}", files.len());
    }
}

/// The setting that counts the files installed from `provider`.
fn usage_setting(provider: Provider) -> &'static Setting<i64> {
    match provider {
        Provider::CurseForge => &settings::CURSEFORGE_USAGE,
        Provider::Modrinth => &settings::MODRINTH_USAGE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        cache::file_hash,
        fs::sha512_hex,
        models::InstalledModpack,
        test_support::{CollectingEvents, MemorySettings, ProviderServer, set_cache_dir},
    };
    use serde_json::{Value, json};
    use std::path::PathBuf;

    #[test]
    fn a_mods_file_goes_into_the_pack_and_its_entry_into_the_manifest() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(dir.path(), "alpha", Vec::new());

        let saved = install_into_alpha(
            dir.path(),
            mod_entry("mod", ModSource::Online, "", "mod.jar"),
        );

        assert_eq!(saved.mods.len(), 1);
        assert_eq!(saved.mods[0].sha512, Some(sha512_hex(b"new bytes")));
        let folder = dir.path().join("modpacks/alpha");
        assert_eq!(
            std::fs::read_to_string(folder.join("mod.jar")).unwrap(),
            "new bytes"
        );
        // The copy goes through a temp file that does not outlive it.
        let mut names: Vec<_> = std::fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["mod.jar", "modConfigV2.json"]);
    }

    #[tokio::test]
    async fn a_mod_installed_into_a_folder_without_a_manifest_gives_it_one() {
        let _guard = set_cache_dir();
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/sodium.jar");
            then.status(200).body("mod bytes");
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("modpacks/bare")).unwrap();

        install(
            &mod_on_modrinth("sodium"),
            FileChoice::Resolved(file_at(server.url("/sodium.jar"), b"mod bytes")),
            InstallTarget::Pack(PackDir::open(dir.path(), "bare").unwrap()),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        assert_eq!(manifest(dir.path(), "bare").mods[0].id, "sodium");
        assert!(dir.path().join("modpacks/bare/sodium.jar").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn a_mods_file_is_never_written_through_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(dir.path(), "alpha", Vec::new());
        let elsewhere = dir.path().join("elsewhere.txt");
        std::fs::write(&elsewhere, "keep").unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.path().join("modpacks/alpha/mod.jar")).unwrap();

        let entry = mod_entry("mod", ModSource::Online, "", "mod.jar");
        assert!(try_install_into_alpha(dir.path(), entry).is_err());

        assert_eq!(std::fs::read_to_string(elsewhere).unwrap(), "keep");
    }

    fn seed_modpack(mc_folder: &Path, name: &str, mods: Vec<InstalledMod>) {
        crate::modpacks::edit::create_modpack(mc_folder, name, "1.20.1", ModLoader::Fabric)
            .unwrap();
        PackDir::open(mc_folder, name)
            .unwrap()
            .edit(|manifest| {
                manifest.mods = mods;
                Ok(())
            })
            .unwrap();
    }

    fn manifest(mc_folder: &Path, modpack: &str) -> InstalledModpack {
        let pack = PackDir::open(mc_folder, modpack).unwrap();
        pack.manifest().unwrap().unwrap()
    }

    fn installed_jar(mc_folder: &Path, modpack: &str, file_name: &str) -> PathBuf {
        let path = crate::models::modpack_path(mc_folder, modpack).join(file_name);
        std::fs::write(&path, "old bytes").unwrap();
        path
    }

    fn mod_entry(id: &str, source: ModSource, slug: &str, file_name: &str) -> InstalledMod {
        InstalledMod {
            slug: slug.to_string(),
            ..InstalledMod::minimal(
                id.to_string(),
                source,
                format!("https://example.invalid/{file_name}"),
            )
        }
    }

    fn try_install_into_alpha(mc_folder: &Path, entry: InstalledMod) -> Result<()> {
        let file = mc_folder.join("download.jar");
        std::fs::write(&file, "new bytes").unwrap();
        let file_name = download_file_name(&entry.download_url).unwrap();
        put_in_pack(
            &PackDir::open(mc_folder, "alpha")?,
            &file,
            &file_name,
            entry,
        )
    }

    fn install_into_alpha(mc_folder: &Path, entry: InstalledMod) -> InstalledModpack {
        try_install_into_alpha(mc_folder, entry).unwrap();
        manifest(mc_folder, "alpha")
    }

    #[test]
    fn a_new_file_of_a_mod_replaces_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry(
                "sodium",
                ModSource::Modrinth,
                "",
                "sodium-old.jar",
            )],
        );
        let old_jar = installed_jar(dir.path(), "alpha", "sodium-old.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry("sodium", ModSource::Modrinth, "", "sodium-new.jar"),
        );

        assert_eq!(updated.mods.len(), 1);
        assert!(!old_jar.exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("modpacks/alpha/sodium-new.jar")).unwrap(),
            "new bytes"
        );
    }

    /// Their slugs tell nothing when one was recorded without its details.
    #[test]
    fn a_file_the_other_provider_put_there_is_listed_once() {
        let dir = tempfile::tempdir().unwrap();
        let old = mod_entry("60089", ModSource::CurseForge, "", "mouse.jar");
        let kept = mod_entry("sodium", ModSource::Modrinth, "sodium", "sodium.jar");
        seed_modpack(dir.path(), "alpha", vec![old, kept]);
        installed_jar(dir.path(), "alpha", "mouse.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry("aC3cM3Vq", ModSource::Modrinth, "mouse-tweaks", "mouse.jar"),
        );

        let ids: Vec<_> = updated.mods.iter().map(|mod_| &mod_.id).collect();
        assert_eq!(ids, ["sodium", "aC3cM3Vq"]);
        assert!(dir.path().join("modpacks/alpha/mouse.jar").is_file());
    }

    #[test]
    fn a_new_file_of_a_mod_can_have_the_name_of_the_old_one() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry("sodium", ModSource::Modrinth, "", "sodium.jar")],
        );
        let jar = installed_jar(dir.path(), "alpha", "sodium.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry("sodium", ModSource::Modrinth, "", "sodium.jar"),
        );

        assert_eq!(updated.mods.len(), 1);
        assert_eq!(std::fs::read_to_string(&jar).unwrap(), "new bytes");
    }

    // On a case-insensitive filesystem both names are one file, and deleting
    // the "old" jar would delete the one just installed.
    #[test]
    fn a_new_file_stays_when_its_name_differs_from_the_old_one_only_by_case() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry(
                "394468",
                ModSource::CurseForge,
                "sodium",
                "Sodium.jar",
            )],
        );
        installed_jar(dir.path(), "alpha", "Sodium.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry("AANobbMI", ModSource::Modrinth, "sodium", "sodium.jar"),
        );

        assert_eq!(updated.mods.len(), 1);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("modpacks/alpha/sodium.jar")).unwrap(),
            "new bytes"
        );
    }

    // A jar the game holds open cannot be deleted on Windows. Its manifest
    // entry must survive so the next install still knows to remove it.
    #[cfg(windows)]
    #[test]
    fn the_entry_of_a_jar_that_could_not_be_deleted_stays() {
        use std::os::windows::fs::OpenOptionsExt;

        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry(
                "394468",
                ModSource::CurseForge,
                "sodium",
                "sodium-curseforge.jar",
            )],
        );
        let locked_jar = installed_jar(dir.path(), "alpha", "sodium-curseforge.jar");
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&locked_jar)
            .unwrap();
        let install = || {
            let entry = mod_entry(
                "AANobbMI",
                ModSource::Modrinth,
                "sodium",
                "sodium-modrinth.jar",
            );
            try_install_into_alpha(dir.path(), entry)
        };

        assert!(install().is_err());
        assert_eq!(manifest(dir.path(), "alpha").mods[0].id, "394468");

        drop(lock);
        install().unwrap();
        assert_eq!(manifest(dir.path(), "alpha").mods.len(), 1);
        assert!(!locked_jar.exists());
    }

    #[test]
    fn a_mod_replaces_the_same_one_from_the_other_provider() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![mod_entry(
                "394468",
                ModSource::CurseForge,
                "Sodium",
                "sodium-curseforge.jar",
            )],
        );
        let old_jar = installed_jar(dir.path(), "alpha", "sodium-curseforge.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry(
                "AANobbMI",
                ModSource::Modrinth,
                "sodium",
                "sodium-modrinth.jar",
            ),
        );

        assert_eq!(updated.mods.len(), 1);
        assert_eq!(updated.mods[0].id, "AANobbMI");
        assert!(!old_jar.exists());
        assert!(
            dir.path()
                .join("modpacks/alpha/sodium-modrinth.jar")
                .is_file()
        );
    }

    #[test]
    fn other_mods_stay_when_one_is_installed() {
        let dir = tempfile::tempdir().unwrap();
        seed_modpack(
            dir.path(),
            "alpha",
            vec![
                mod_entry("360438", ModSource::CurseForge, "lithium", "lithium.jar"),
                mod_entry("238222", ModSource::CurseForge, "", "jei.jar"),
            ],
        );
        let lithium_jar = installed_jar(dir.path(), "alpha", "lithium.jar");
        let jei_jar = installed_jar(dir.path(), "alpha", "jei.jar");

        let updated = install_into_alpha(
            dir.path(),
            mod_entry(
                "AANobbMI",
                ModSource::Modrinth,
                "sodium",
                "sodium-modrinth.jar",
            ),
        );

        assert_eq!(updated.mods.len(), 3);
        assert!(lithium_jar.is_file());
        assert!(jei_jar.is_file());
    }

    fn mod_on_modrinth(id: &str) -> ProjectRef {
        ProjectRef {
            provider: Provider::Modrinth,
            id: id.to_string(),
        }
    }

    fn newest() -> FileChoice {
        FileChoice::Newest {
            minecraft: "1.20.1".to_string(),
            loader: ModLoader::Fabric,
            record: None,
        }
    }

    /// A file of `bytes` at `url`.
    fn file_at(url: String, bytes: &[u8]) -> UniversalModFile {
        UniversalModFile {
            id: None,
            file_name: "file".to_string(),
            download_url: url,
            sha1: file_hash(bytes),
            sha512: None,
            size: bytes.len() as u64,
        }
    }

    /// A modpack to install into.
    fn into_alpha(mc_folder: &Path) -> InstallTarget {
        if !crate::models::modpack_path(mc_folder, "alpha").exists() {
            seed_modpack(mc_folder, "alpha", Vec::new());
        }
        InstallTarget::Pack(PackDir::open(mc_folder, "alpha").unwrap())
    }

    /// A Modrinth version of Sodium whose file is `name`, with these bytes.
    fn sodium_version(server: &httpmock::MockServer, name: &str, bytes: &[u8]) -> Value {
        json!({
            "project_id": "AANobbMI",
            "date_published": "2026-01-01T00:00:00Z",
            "files": [{
                "hashes": { "sha1": file_hash(bytes), "sha512": sha512_hex(bytes) },
                "url": server.url(format!("/{name}")),
                "filename": name,
                "primary": true,
                "size": bytes.len()
            }]
        })
    }

    #[tokio::test]
    async fn a_mod_counts_as_usage_once_it_is_installed() {
        let _guard = set_cache_dir();
        let server = ProviderServer::start().await;
        let version = sodium_version(&server, "sodium.jar", b"mod bytes");
        server.mock(|when, then| {
            when.path("/v2/project/sodium/version");
            then.status(200).json_body(json!([version]));
        });
        let dir = tempfile::tempdir().unwrap();
        let settings = MemorySettings::default();
        let install_file = async |file| {
            let events = CollectingEvents::default();
            let sodium = mod_on_modrinth("sodium");
            install(&sodium, file, into_alpha(dir.path()), &settings, &events).await
        };
        let counted = || settings.get(&crate::settings::MODRINTH_USAGE).unwrap();

        // The download answers 404.
        install_file(newest()).await.unwrap_err();
        assert_eq!(counted(), 0);

        server.mock(|when, then| {
            when.path("/sodium.jar");
            then.status(200).body("mod bytes");
        });
        install_file(newest()).await.unwrap();
        assert_eq!(counted(), 1);
        assert_eq!(settings.writes(), 1);

        let update = file_at(server.url("/sodium.jar"), b"mod bytes");
        install_file(FileChoice::Resolved(update)).await.unwrap();
        assert_eq!(counted(), 1);
    }

    #[tokio::test]
    async fn the_named_version_of_a_modrinth_mod_is_the_one_installed() {
        let _guard = set_cache_dir();
        let server = ProviderServer::start().await;
        let newest = sodium_version(&server, "new.jar", b"new");
        let named = sodium_version(&server, "old.jar", b"old");
        server.mock(|when, then| {
            when.path_matches("/v2/project/(sodium|lithium)/version");
            then.status(200).json_body(json!([newest]));
        });
        server.mock(|when, then| {
            when.path("/v2/version/named");
            then.status(200).json_body(named);
        });
        for (path, body) in [("/new.jar", "new"), ("/old.jar", "old")] {
            server.mock(|when, then| {
                when.path(path);
                then.status(200).body(body);
            });
        }
        for (slug, id) in [("sodium", "AANobbMI"), ("lithium", "gvQqBUqZ")] {
            server.mock(|when, then| {
                when.path(format!("/v2/project/{slug}"));
                then.status(200).json_body(json!({
                    "id": id, "slug": slug, "title": slug, "project_type": "mod"
                }));
            });
        }
        let dir = tempfile::tempdir().unwrap();
        let install_named = async |id: &str| {
            install(
                &mod_on_modrinth(id),
                FileChoice::Exact("named".to_string()),
                into_alpha(dir.path()),
                &MemorySettings::default(),
                &CollectingEvents::default(),
            )
            .await
        };

        install_named("sodium").await.unwrap();
        assert!(dir.path().join("modpacks/alpha/old.jar").is_file());
        assert!(!dir.path().join("modpacks/alpha/new.jar").exists());
        // Not under the slug it was asked for by.
        assert_eq!(manifest(dir.path(), "alpha").mods[0].id, "AANobbMI");

        // The version is Sodium's.
        let error = install_named("lithium").await.unwrap_err();
        assert_eq!(
            crate::error::user_facing(error).to_string(),
            "errorNotFound"
        );
        assert_eq!(manifest(dir.path(), "alpha").mods.len(), 1);
    }

    #[tokio::test]
    async fn an_update_says_how_far_it_is_like_any_install() {
        let _guard = set_cache_dir();
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/sodium.jar");
            then.status(200).body("mod bytes");
        });
        let dir = tempfile::tempdir().unwrap();
        let events = CollectingEvents::default();

        install(
            &mod_on_modrinth("sodium"),
            FileChoice::Resolved(file_at(server.url("/sodium.jar"), b"mod bytes")),
            into_alpha(dir.path()),
            &MemorySettings::default(),
            &events,
        )
        .await
        .unwrap();

        let events = events.all();
        let at = |stage, progress| {
            HostEvent::ModProgress(ModProgress {
                mod_id: "sodium".to_string(),
                modpack: Some("alpha".to_string()),
                stage,
                progress,
            })
        };
        assert_eq!(
            events[events.len() - 3..],
            [
                at(ModStage::Download, Progress::DONE),
                at(ModStage::Install, Progress::new(0.5)),
                at(ModStage::Install, Progress::DONE),
            ]
        );
    }

    #[tokio::test]
    async fn mods_updated_at_once_all_end_up_in_the_pack() {
        let _guard = set_cache_dir();
        let server = ProviderServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let ids: Vec<String> = (0..12).map(|ix| format!("mod-{ix}")).collect();
        let entry = |id: &String| mod_entry(id, ModSource::Modrinth, "", &format!("{id}-old.jar"));
        seed_modpack(dir.path(), "alpha", ids.iter().map(entry).collect());
        for id in &ids {
            installed_jar(dir.path(), "alpha", &format!("{id}-old.jar"));
            server.mock(|when, then| {
                when.path(format!("/{id}-new.jar"));
                then.status(200).body(id);
            });
        }
        let (settings, events) = (MemorySettings::default(), CollectingEvents::default());
        let updates = ids.iter().map(async |id| {
            let file = file_at(server.url(format!("/{id}-new.jar")), id.as_bytes());
            let (project, target) = (mod_on_modrinth(id), into_alpha(dir.path()));
            let file = FileChoice::Resolved(file);
            install(&project, file, target, &settings, &events).await
        });
        for updated in futures::future::join_all(updates).await {
            updated.unwrap();
        }

        let mods = manifest(dir.path(), "alpha").mods;
        assert_eq!(mods.len(), ids.len());
        let folder = dir.path().join("modpacks/alpha");
        for each in mods {
            let name = download_file_name(&each.download_url).unwrap();
            assert_eq!(name, format!("{}-new.jar", each.id));
            assert_eq!(std::fs::read_to_string(folder.join(name)).unwrap(), each.id);
            assert!(!folder.join(format!("{}-old.jar", each.id)).exists());
        }
    }

    #[tokio::test]
    async fn a_pack_is_downloaded_once_for_every_game_folder_it_goes_to() {
        let _guard = set_cache_dir();
        let server = ProviderServer::start().await;
        let download = server.mock(|when, then| {
            when.path("/Faithful.zip");
            then.status(200).body("pack bytes");
        });
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("minecraft"), dir.path().join("other")];

        install(
            &mod_on_modrinth("faithful"),
            FileChoice::Resolved(file_at(server.url("/Faithful.zip"), b"pack bytes")),
            InstallTarget::GameDirs {
                kind: ContentKind::ResourcePack,
                dirs: roots.iter().map(|root| GameDir::minecraft(root)).collect(),
            },
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap();

        download.assert_calls(1);
        for root in roots {
            let pack = std::fs::read(root.join("resourcepacks/Faithful.zip"));
            assert_eq!(pack.unwrap(), b"pack bytes");
        }
    }

    #[tokio::test]
    async fn a_target_nothing_can_go_to_is_refused_before_the_download() {
        let server = ProviderServer::start().await;
        let any = server.mock(|_, then| {
            then.status(200);
        });
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("modpacks/gone");
        std::fs::create_dir_all(&gone).unwrap();
        let without_folder = InstallTarget::Pack(PackDir::open(dir.path(), "gone").unwrap());
        std::fs::remove_dir(gone).unwrap();
        let nowhere = InstallTarget::GameDirs {
            kind: ContentKind::ShaderPack,
            dirs: Vec::new(),
        };
        for (target, expected) in [
            (without_folder, "errorModpackMissing"),
            (nowhere, "errorInvalidRequest"),
        ] {
            let error = install(
                &mod_on_modrinth("sodium"),
                newest(),
                target,
                &MemorySettings::default(),
                &CollectingEvents::default(),
            )
            .await
            .unwrap_err();
            assert_eq!(error.to_string(), expected);
        }
        any.assert_calls(0);
    }

    #[cfg(feature = "curseforge")]
    fn sodium_record() -> Box<Project> {
        let sodium = InstalledMod {
            slug: "sodium".to_string(),
            ..InstalledMod::minimal("AANobbMI".to_string(), ModSource::Modrinth, String::new())
        };
        Box::new(Project::from(&sodium))
    }

    /// Sodium on both providers, with a file at those that `have` one.
    #[cfg(feature = "curseforge")]
    async fn sodium_on(have: &[Provider]) -> ProviderServer {
        let server = ProviderServer::start().await;
        let versions = match have.contains(&Provider::Modrinth) {
            true => json!([sodium_version(&server, "modrinth.jar", b"modrinth")]),
            false => json!([]),
        };
        let url = match have.contains(&Provider::CurseForge) {
            true => json!(server.url("/curseforge.jar")),
            false => Value::Null,
        };
        let answers = [
            ("/v2/project/AANobbMI/version", versions),
            (
                "/v2/project/(sodium|AANobbMI)",
                json!({
                    "id": "AANobbMI", "slug": "sodium", "title": "Sodium", "project_type": "mod"
                }),
            ),
            (
                "/v1/mods/394468/files",
                json!({ "data": [{
                    "id": 1, "modId": 394468, "isAvailable": true,
                    "fileName": "curseforge.jar",
                    "hashes": [{ "value": file_hash(b"curseforge"), "algo": 1 }],
                    "fileDate": "2026-01-01T00:00:00Z", "fileLength": 10, "downloadUrl": url,
                }]}),
            ),
            (
                "/v1/mods/394468",
                json!({ "data": {
                    "id": 394468, "slug": "sodium", "name": "Sodium", "classId": 6
                }}),
            ),
            (
                "/v1/mods/search",
                json!({ "data": [{
                    "id": 394468, "slug": "sodium", "name": "Sodium", "classId": 6
                }]}),
            ),
        ];
        for (path, answer) in answers {
            server.mock(|when, then| {
                when.path_matches(format!("^{path}$"));
                then.status(200).json_body(answer);
            });
        }
        for name in ["modrinth", "curseforge"] {
            server.mock(|when, then| {
                when.path(format!("/{name}.jar"));
                then.status(200).body(name);
            });
        }
        server
    }

    #[cfg(feature = "curseforge")]
    #[tokio::test]
    async fn the_newest_file_comes_from_the_preferred_provider_that_has_one() {
        use Provider::{CurseForge, Modrinth};
        let _guard = set_cache_dir();
        let on = |preferred: &str| json!({ "preferredProvider": preferred });
        let from_modrinth = json!({ "preferredProvider": "curseforge", "curseforge": false });
        for (settings, have, either, expected) in [
            (on("modrinth"), &[CurseForge, Modrinth][..], true, Modrinth),
            (on("curseforge"), &[CurseForge, Modrinth], true, CurseForge),
            // Only one has a file for this version and loader.
            (on("modrinth"), &[CurseForge], true, CurseForge),
            (on("curseforge"), &[Modrinth], true, Modrinth),
            (from_modrinth, &[CurseForge, Modrinth], true, Modrinth),
            // The user picked Modrinth for this install.
            (on("curseforge"), &[CurseForge, Modrinth], false, Modrinth),
        ] {
            let _server = sodium_on(have).await;
            let dir = tempfile::tempdir().unwrap();
            let events = CollectingEvents::default();
            let newest = FileChoice::Newest {
                minecraft: "1.20.1".to_string(),
                loader: ModLoader::Fabric,
                record: either.then(sodium_record),
            };
            let sodium = mod_on_modrinth("AANobbMI");
            let settings = MemorySettings::with(settings);
            let target = into_alpha(dir.path());
            install(&sodium, newest, target, &settings, &events)
                .await
                .unwrap();
            let mods = manifest(dir.path(), "alpha").mods;
            assert_eq!(mods.len(), 1);
            assert_eq!(mods[0].source, expected.into(), "{have:?}");
            assert_eq!(settings.get(usage_setting(expected)).unwrap(), 1);
            for event in events.all() {
                let HostEvent::ModProgress(progress) = event else {
                    continue;
                };
                assert_eq!(progress.mod_id, "AANobbMI", "what the card goes by");
            }
        }
    }

    #[cfg(feature = "curseforge")]
    #[tokio::test]
    async fn a_mod_no_provider_has_a_file_of_is_not_installed() {
        let _server = sodium_on(&[]).await;
        let dir = tempfile::tempdir().unwrap();
        let newest = FileChoice::Newest {
            minecraft: "1.20.1".to_string(),
            loader: ModLoader::Fabric,
            record: Some(sodium_record()),
        };
        let error = install(
            &mod_on_modrinth("AANobbMI"),
            newest,
            into_alpha(dir.path()),
            &MemorySettings::default(),
            &CollectingEvents::default(),
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "noVersion");
    }

    #[tokio::test]
    async fn a_file_is_downloaded_only_from_its_providers_cdn() {
        let dir = tempfile::tempdir().unwrap();
        let attempt = async |provider, url: &str| {
            let events = CollectingEvents::default();
            let error = install(
                &ProjectRef {
                    provider,
                    id: "x".to_string(),
                },
                FileChoice::Resolved(file_at(url.to_string(), b"mod bytes")),
                into_alpha(dir.path()),
                &MemorySettings::default(),
                &events,
            )
            .await
            .unwrap_err();
            assert!(events.all().is_empty(), "{url}");
            error.to_string()
        };
        for (provider, url) in [
            (Provider::Modrinth, "https://evil.example/x.jar"),
            (Provider::Modrinth, "https://edge.forgecdn.net/files/x.jar"),
            (Provider::CurseForge, "https://cdn.modrinth.com/data/x.jar"),
        ] {
            let error = attempt(provider, url).await;
            assert_eq!(error, "errorUnsafeDownload", "{provider:?} {url}");
        }
        // Its author bars other apps from downloading it.
        let barred = attempt(Provider::CurseForge, "").await;
        assert_eq!(barred, "thirdPartyDownloadDisabled");
        assert!(manifest(dir.path(), "alpha").mods.is_empty());
    }
}
