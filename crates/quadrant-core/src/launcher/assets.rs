//! The game's sounds, languages and other assets. They are kept once by their
//! hash, and versions before 1.7.3 also want them under their real names.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use super::{
    files::{self, Check, Expected, FileJob, OnTransfer},
    paths,
    shared::Shared,
    version::AssetIndexFile,
};
use crate::Result;

#[derive(Debug, Clone, Deserialize)]
struct Index {
    objects: HashMap<String, Object>,
    /// The assets of 1.6 to 1.7.2, which reads them from a folder.
    #[serde(default, rename = "virtual")]
    is_virtual: bool,
    /// Older versions read them from `resources` in the game's folder.
    #[serde(default)]
    map_to_resources: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct Object {
    hash: String,
    size: u64,
}

/// The assets of an installed version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Assets {
    /// `${assets_root}`.
    pub root: PathBuf,
    /// `${assets_index_name}`.
    pub index: String,
    pub(super) layout: Layout,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Layout {
    Objects,
    Virtual(PathBuf),
    Resources,
}

impl Assets {
    /// `${game_assets}` for a game that runs in `game_folder`.
    pub fn game_assets(&self, game_folder: &Path) -> PathBuf {
        match &self.layout {
            Layout::Objects => self.root.clone(),
            Layout::Virtual(folder) => folder.clone(),
            Layout::Resources => game_folder.join("resources"),
        }
    }

    /// Puts the assets into `game_folder` for a version that looks for them
    /// there. Call it before every start.
    pub async fn place(&self, game_folder: &Path) -> Result<()> {
        if self.layout != Layout::Resources {
            return Ok(());
        }
        let index = files::read_json(&index_path(&self.root, &self.index)?)?;
        copy_named(index, &self.root, game_folder.join("resources")).await
    }
}

fn index_path(root: &Path, id: &str) -> Result<PathBuf> {
    let file = format!("{}.json", paths::file_name(id)?);
    Ok(root.join("indexes").join(file))
}

fn object_path(root: &Path, hash: &str) -> PathBuf {
    root.join("objects").join(&hash[..2]).join(hash)
}

/// Gets every asset of `index`.
pub async fn install(
    shared: &Shared,
    index: &AssetIndexFile,
    check: Check,
    report: OnTransfer<'_>,
) -> Result<Assets> {
    let root = shared.assets();
    let path = index_path(&root, &index.id)?;
    let mut list = index.file.job(path.clone())?;
    // A later version of the game can bring another list of the same name.
    list.size = None;
    files::fetch_all(vec![list], check, &|_| {}).await?;
    let listed: Index = files::read_json(&path)?;

    let mut jobs = Vec::with_capacity(listed.objects.len());
    for object in listed.objects.values() {
        let expected = Expected::sha1(&object.hash)?;
        let Expected::Sha1(hash) = &expected else {
            continue;
        };
        jobs.push(FileJob {
            url: Some(format!("{}/{}/{hash}", shared.sources.assets, &hash[..2])),
            path: object_path(&root, hash),
            size: Some(object.size),
            expected,
            executable: false,
        });
    }
    files::fetch_all(jobs, check, report).await?;

    let layout = if listed.map_to_resources {
        Layout::Resources
    } else if listed.is_virtual {
        let folder = root.join("virtual").join(&index.id);
        copy_named(listed, &root, folder.clone()).await?;
        Layout::Virtual(folder)
    } else {
        Layout::Objects
    };
    Ok(Assets {
        root,
        index: index.id.clone(),
        layout,
    })
}

/// Copies the assets of `index` to their real names in `folder`, except for
/// those that are there. Copies, because a game may write to them.
async fn copy_named(index: Index, root: &Path, folder: PathBuf) -> Result<()> {
    let root = root.to_path_buf();
    tokio::task::spawn_blocking(move || {
        for (name, object) in &index.objects {
            Expected::sha1(&object.hash)?;
            let to = folder.join(paths::relative(name)?);
            let there = to
                .metadata()
                .is_ok_and(|metadata| metadata.len() == object.size);
            if there {
                continue;
            }
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let from = object_path(&root, &object.hash.to_ascii_lowercase());
            let partial = crate::download::PartialDownload(files::partial_path(&to));
            std::fs::copy(from, &partial.0)?;
            std::fs::rename(&partial.0, &to)?;
        }
        Ok(())
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::{files::Download, sources::Sources};
    use httpmock::prelude::*;
    use serde_json::{Value, json};
    use sha1::{Digest as _, Sha1};
    use tempfile::{TempDir, tempdir};

    struct Assembled {
        _server: MockServer,
        dir: TempDir,
        assets: Result<Assets>,
    }

    async fn assemble(flags: Value, name: &str) -> Assembled {
        let sha1 = |bytes: &[u8]| hex::encode(Sha1::digest(bytes));
        let hash = sha1(b"sound");
        let mut index = json!({"objects": {name: {"hash": hash, "size": 5}}});
        let flags = flags.as_object().unwrap().clone();
        index.as_object_mut().unwrap().extend(flags);
        let index = index.to_string();
        let server = MockServer::start();
        server.mock(|when, then| {
            when.path(format!("/assets/{}/{hash}", &hash[..2]));
            then.status(200).body("sound");
        });
        let file = AssetIndexFile {
            id: "legacy".to_string(),
            file: Download {
                sha1: sha1(index.as_bytes()),
                size: Some(index.len() as u64),
                url: server.url("/index.json"),
            },
        };
        server.mock(|when, then| {
            when.path("/index.json");
            then.status(200).body(index);
        });
        let dir = tempdir().unwrap();
        let shared = Shared::with_sources(dir.path(), Sources::at(&server.base_url()));
        let assets = install(&shared, &file, Check::Quick, &|_| {}).await;
        Assembled {
            _server: server,
            dir,
            assets,
        }
    }

    #[tokio::test]
    async fn each_age_of_the_game_finds_its_assets() {
        const NAME: &str = "sounds/step/grass1.ogg";
        for (flags, there) in [
            (json!({}), None),
            (
                json!({"virtual": true}),
                Some("launcher/assets/virtual/legacy"),
            ),
            (json!({"map_to_resources": true}), Some("game/resources")),
        ] {
            let assembled = assemble(flags.clone(), NAME).await;
            let assets = assembled.assets.unwrap();
            let game = assembled.dir.path().join("game");
            assets.place(&game).await.unwrap();
            match there {
                Some(folder) => {
                    let folder = assembled.dir.path().join(folder);
                    assert_eq!(assets.game_assets(&game), folder);
                    assert_eq!(std::fs::read(folder.join(NAME)).unwrap(), b"sound");
                }
                None => assert_eq!(assets.game_assets(&game), assets.root),
            }
            assert_eq!(game.exists(), flags.get("map_to_resources").is_some());
        }
    }

    #[tokio::test]
    async fn an_assets_name_can_not_lead_out_of_the_folder() {
        let assembled = assemble(json!({"virtual": true}), "../../../evil").await;
        assert!(assembled.assets.is_err());
        assert!(!assembled.dir.path().join("evil").exists());
    }
}
