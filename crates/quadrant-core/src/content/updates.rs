//! Newer files for installed resource packs and shaders.

use std::path::Path;

use crate::{
    Result,
    error::ErrorCode,
    fs::{
        folders::{numbered, remove_any},
        hash_file,
    },
    game_dir::GameDir,
    game_dir::chosen::follow_rename,
    install::copy_into_place,
    loose::{self, LooseFile, LooseFiles, WantedFiles, set_rules},
    models::{ContentKind, ModSource},
    on_off::{find_file, off_name, read_name},
    ports::{EventSink, SettingsStore},
    rules::Rules,
};

/// Finds out which projects the packs belong to and which have a newer file for
/// this Minecraft version, or for any without one. A modpack's is updated with
/// the modpack, so none is offered for it here.
pub async fn check_content_updates(
    game_dir: &GameDir,
    kind: ContentKind,
    file_names: Vec<String>,
    minecraft: Option<&str>,
    settings: &impl SettingsStore,
) -> Result<LooseFiles> {
    let wanted = WantedFiles {
        mod_type: kind.mod_type(),
        minecraft,
    };
    let folder = game_dir.content_folder(kind);
    let mut found = loose::look_up(&folder, file_names, wanted, settings).await?;
    let of_modpack = game_dir.content_of_modpack(kind);
    for file in &mut found.files {
        if of_modpack.contains(&file.file_name) {
            file.update = None;
        }
    }
    Ok(found)
}

/// Puts the update that [`check_content_updates`] found in the place of the
/// pack's file, and returns its name. The pack stays chosen in the game, and one
/// that is off stays off.
pub async fn update_content_file(
    game_dir: &GameDir,
    kind: ContentKind,
    file: &LooseFile,
    settings: &impl SettingsStore,
    events: &impl EventSink,
) -> Result<String> {
    if game_dir.content_of_modpack(kind).contains(&file.file_name) {
        return Err(ErrorCode::ContentOfModpack.into());
    }
    let (new_name, download) = file.download_update(settings, events).await?;
    let folder = game_dir.content_folder(kind);
    let root = game_dir.root().to_path_buf();
    let (old_name, sha512) = (file.file_name.clone(), file.sha512.clone());
    tokio::task::spawn_blocking(move || {
        replace_file(&folder, &old_name, &sha512, &download, &new_name, |new| {
            follow_rename(&root, kind, read_name(&old_name).0, new)
        })
    })
    .await?
}

/// Decides what is offered for the project with this id.
pub fn set_content_rules(
    game_dir: &GameDir,
    kind: ContentKind,
    source: &ModSource,
    id: &str,
    rules: Rules,
) -> Result<()> {
    set_rules(&game_dir.content_folder(kind), source, id, rules)
}

/// Puts the file `download` into `folder` as `new_name` instead of the one called
/// `old_name`, and returns the name it got. `follow` has whatever names the old
/// one name the new one, before the old one goes. Cut short, it can be done
/// again.
pub(crate) fn replace_file(
    folder: &Path,
    old_name: &str,
    old_sha512: &str,
    download: &Path,
    new_name: &str,
    follow: impl FnOnce(&str) -> Result<()>,
) -> Result<String> {
    let old = find_file(folder, old_name).ok_or(ErrorCode::ContentMissing)?;
    // Another one by now, which nobody looked up.
    if !loose::is_file(&old.path, old_sha512) {
        return Err(ErrorCode::ContentMissing.into());
    }
    if new_name == read_name(old_name).0 {
        copy_into_place(download, &old.path)?;
        return Ok(new_name.to_string());
    }
    let new_sha512 = hash_file(download)?.sha512;
    let can_have = |name: &String| match find_file(folder, name) {
        // From an update that was cut short.
        Some(there) => there.is_on == old.is_on && loose::is_file(&there.path, &new_sha512),
        None => true,
    };
    let name = std::iter::once(new_name.to_string())
        .chain((2..).map(|number| numbered(new_name, number)))
        .find(can_have)
        .expect("the numbers don't end");
    let target = if old.is_on {
        name.clone()
    } else {
        off_name(&name)
    };
    copy_into_place(download, &folder.join(target))?;
    follow(&name)?;
    remove_any(&old.path)?;
    Ok(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        loose::tests::{modrinth_with, version},
        pack_dir::PackDir,
        providers::Provider,
        test_support::{
            CollectingEvents, MemorySettings, ProviderServer, seed_pack_named, set_cache_dir,
        },
    };
    use httpmock::Method::GET;
    use serde_json::json;

    #[tokio::test]
    async fn an_updated_pack_stays_chosen_and_as_it_was() {
        let _cache = set_cache_dir();
        let server = ProviderServer::start().await;
        let url = server.url("/data/P/New%20pack.zip");
        let new = version("new", 5, "release", &url, b"new");
        modrinth_with(&server, "P", b"old", json!([new]));
        server.mock(|when, then| {
            when.method(GET).path("/v2/version/new");
            then.status(200).json_body(new.clone());
        });
        server.mock(|when, then| {
            when.method(GET).path("/data/P/New%20pack.zip");
            then.status(200).body("new");
        });
        let settings = MemorySettings::with(json!({ "curseforge": false }));
        let events = CollectingEvents::default();
        for (before, after) in [
            ("Old.zip", "New pack (2).zip"),
            ("Old.zip.disabled", "New pack (2).zip.disabled"),
        ] {
            let game = tempfile::tempdir().unwrap();
            let dir = GameDir::minecraft(game.path());
            let kind = ContentKind::ResourcePack;
            let packs = dir.content_folder(kind);
            std::fs::create_dir_all(&packs).unwrap();
            std::fs::write(packs.join(before), "old").unwrap();
            // Somebody else's file, which only has that name.
            std::fs::write(packs.join("New pack.zip"), "mine").unwrap();
            let options = game.path().join("options.txt");
            std::fs::write(&options, "resourcePacks:[\"file/Old.zip\"]\n").unwrap();

            let names = vec!["Old.zip".to_string()];
            let found = check_content_updates(&dir, kind, names, Some("1.21.1"), &settings);
            let found = &found.await.unwrap().files[0];
            // Whoever picks a file themselves gets it the same way.
            let chosen = Provider::Modrinth.release("P", "new").await.unwrap().listed;
            let not_offered = LooseFile {
                update: None,
                ..found.clone()
            };
            assert_eq!(&not_offered.clone().changed_to(chosen), found);
            let name = update_content_file(&dir, kind, found, &settings, &events);
            assert_eq!(name.await.unwrap(), "New pack (2).zip");
            assert!(!packs.join(before).exists());
            assert_eq!(std::fs::read(packs.join(after)).unwrap(), b"new");
            assert_eq!(std::fs::read(packs.join("New pack.zip")).unwrap(), b"mine");
            assert_eq!(
                std::fs::read_to_string(&options).unwrap(),
                "resourcePacks:[\"file/New pack (2).zip\"]\n"
            );

            // The file it was looked up for is another one by now.
            std::fs::write(packs.join("Old.zip"), "edited").unwrap();
            let again = update_content_file(&dir, kind, found, &settings, &events);
            let error = crate::error::user_facing(again.await.unwrap_err());
            assert_eq!(error.to_string(), "errorContentMissing");
            assert_eq!(std::fs::read(packs.join("Old.zip")).unwrap(), b"edited");

            // A modpack's is updated with the modpack.
            let game = tempfile::tempdir().unwrap();
            let files = [("resourcepacks/Old.zip", "old")];
            seed_pack_named(game.path(), "pack", Vec::new(), &files);
            let dir = GameDir::minecraft(game.path());
            let pack = PackDir::at(game.path(), "pack");
            dir.link(&pack.lock().unwrap(), &pack).unwrap();
            let names = vec!["Old.zip".to_string()];
            let here = check_content_updates(&dir, kind, names, Some("1.21.1"), &settings);
            assert_eq!(here.await.unwrap().files, [not_offered]);
            let refused = update_content_file(&dir, kind, found, &settings, &events).await;
            assert_eq!(refused.unwrap_err().to_string(), "errorContentOfModpack");
        }
    }

    #[test]
    fn an_update_that_was_cut_short_is_finished() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let download = folder.join("download");
        std::fs::write(&download, "new").unwrap();
        std::fs::write(folder.join("Old.zip"), "old").unwrap();
        let sha512 = crate::fs::sha512_hex(b"old");
        let replace = |follow: fn(&str) -> Result<()>| {
            replace_file(folder, "Old.zip", &sha512, &download, "New.zip", follow)
        };
        replace(|_| Err(ErrorCode::FileInUse.into())).unwrap_err();
        assert!(folder.join("Old.zip").exists());
        assert_eq!(replace(|_| Ok(())).unwrap(), "New.zip");
        assert!(!folder.join("Old.zip").exists());
        assert!(!folder.join("New (2).zip").exists());
    }
}
