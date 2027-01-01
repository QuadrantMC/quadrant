//! Comparing a modpack with another one, wherever that is: on this computer, in
//! Quadrant Sync, behind a share code or in a file. Nothing of the other one is
//! installed, and what it says of itself is only shown.

use serde::Serialize;

use crate::{
    Result,
    error::{ErrorCode, is_not_found},
    install::{FileChoice, ProjectRef, plan::Wish},
    models::{
        InstalledMod, InstalledModpack, LocalModpack, ModLoader, UnreadableManifest, stated_version,
    },
    modpacks::{
        diff::{PackDiff, Side, diff},
        items::PackItem,
    },
    pack_file::{PackFile, contents::resolve},
    providers::{FileTarget, Provider},
};

/// More than any modpack has. Nobody vouches for a shared one.
const MAX_MODS: usize = 3000;
/// More of a name than anything shows.
const MAX_NAME: usize = 200;

/// One side of a comparison.
#[derive(Debug, Clone)]
pub struct Comparable {
    about: Compared,
    mods: Vec<InstalledMod>,
    /// What is off. `None` where nobody says what is, as in a share.
    off: Option<Vec<PackItem>>,
    /// How many of its files no list names.
    unlisted: usize,
}

/// A modpack that was compared.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Compared {
    pub name: String,
    /// Empty if it doesn't say.
    pub version: String,
    pub mod_loader: ModLoader,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Comparison {
    pub from: Compared,
    pub to: Compared,
    #[serde(flatten)]
    pub diff: PackDiff,
    /// How many files of both there is nothing to compare by.
    pub unlisted: usize,
}

impl Comparable {
    pub fn local(pack: &LocalModpack) -> Result<Self> {
        if let Some(reason) = &pack.manifest_error {
            return Err(UnreadableManifest {
                modpack: pack.name.clone(),
                reason: reason.clone(),
            }
            .into());
        }
        Ok(Self {
            about: Compared::new(&pack.name, &pack.version, pack.mod_loader),
            mods: pack.mods.clone(),
            off: Some(pack.mods_off().map(PackItem::of).collect()),
            unlisted: pack.unlisted.len(),
        })
    }

    /// A modpack from Quadrant Sync or a share.
    pub fn manifest(pack: InstalledModpack) -> Result<Self> {
        Ok(Self {
            about: Compared::new(&pack.name, &pack.version, pack.mod_loader),
            mods: bounded(pack.mods)?,
            off: None,
            unlisted: 0,
        })
    }

    /// A modpack's file. Asks the providers what its files are, `enabled` ones
    /// where there is a choice.
    pub async fn file(pack: &PackFile, enabled: &[Provider]) -> Result<Self> {
        if pack.file_count() > MAX_MODS {
            return Err(ErrorCode::UnsupportedPackFile.into());
        }
        let contents = resolve(pack, enabled).await?;
        let off = contents.mods.iter().filter(|it| it.is_optional);
        let off = off.map(|it| PackItem::of(&it.entry)).collect();
        let mods = contents.mods.into_iter().map(|it| it.entry).collect();
        let version = pack.minecraft_version.as_deref().unwrap_or_default();
        Ok(Self {
            about: Compared::new(&pack.name, version, pack.mod_loader),
            mods: bounded(mods)?,
            // Quadrant's own export doesn't say.
            off: (pack.kind != crate::identify::FileKind::QuadrantPack).then_some(off),
            unlisted: pack.unlisted + contents.missing.len(),
        })
    }
}

impl Compared {
    fn new(name: &str, version: &str, mod_loader: ModLoader) -> Self {
        Self {
            name: shortened(name),
            version: shortened(stated_version(version).unwrap_or_default()),
            mod_loader,
        }
    }
}

fn bounded(mut mods: Vec<InstalledMod>) -> Result<Vec<InstalledMod>> {
    if mods.len() > MAX_MODS {
        return Err(ErrorCode::BadResponse.into());
    }
    for entry in &mut mods {
        for text in [&mut entry.name, &mut entry.id, &mut entry.slug] {
            *text = shortened(text);
        }
        entry.download_url.retain(|it| !it.is_control());
    }
    Ok(mods)
}

fn shortened(text: &str) -> String {
    let printable = text.chars().filter(|it| !it.is_control());
    printable.take(MAX_NAME).collect()
}

/// What makes `to` of `from`. What is off only counts where both say it.
pub fn compare(from: &Comparable, to: &Comparable) -> Comparison {
    let off = from.off.as_ref().zip(to.off.as_ref());
    let is_off = |off: Option<&Vec<PackItem>>, entry: &InstalledMod| {
        off.is_some_and(|off| off.contains(&PackItem::of(entry)))
    };
    let diff = diff(
        from.side(&|entry| is_off(off.map(|(from, _)| from), entry)),
        to.side(&|entry| is_off(off.map(|(_, to)| to), entry)),
    );
    Comparison {
        from: from.about.clone(),
        to: to.about.clone(),
        diff,
        unlisted: from.unlisted + to.unlisted,
    }
}

impl Comparable {
    fn side<'a>(&'a self, off: &'a dyn Fn(&InstalledMod) -> bool) -> Side<'a> {
        Side {
            version: &self.about.version,
            mod_loader: self.about.mod_loader,
            mods: &self.mods,
            off,
        }
    }
}

impl Comparison {
    /// What installing `entry`, which only the second modpack has, into the first
    /// one takes: its very file where both are for the same version and loader, or
    /// else the newest for the first. `None` for what no provider has.
    pub fn wish_for(&self, entry: &InstalledMod) -> Option<Wish> {
        let provider = entry.source.provider().ok()?;
        if !entry.content_type().is_in_modpacks() {
            return None;
        }
        let (from, to) = (&self.from, &self.to);
        let is_for_both = from.version == to.version && from.mod_loader == to.mod_loader;
        let same_file = provider.file_id_in(&entry.download_url);
        let same_file = same_file.filter(|_| is_for_both).map(FileChoice::Exact);
        let file = same_file.unwrap_or_else(|| self.newest());
        Some(Wish {
            project: ProjectRef {
                provider,
                id: entry.id.clone(),
            },
            file,
        })
    }

    /// `wish`, which is for `entry`, or the newest file if the one that the other
    /// modpack names isn't for what the first one is for. Nobody vouches for the
    /// other one.
    pub async fn checked(&self, wish: Wish, entry: &InstalledMod) -> Result<Wish> {
        let FileChoice::Exact(file_id) = &wish.file else {
            return Ok(wish);
        };
        let ProjectRef { provider, id } = &wish.project;
        let target = FileTarget {
            minecraft: Some(self.from.version.clone()).filter(|it| !it.is_empty()),
            loader: self.from.mod_loader,
            mod_type: entry.content_type(),
            prereleases: true,
        };
        let fits = match provider.release(id, file_id).await {
            Ok(release) => release.fits(&target) && !release.file.is_barred(),
            Err(error) if is_not_found(&error) => false,
            Err(error) => return Err(error),
        };
        let file = if fits { wish.file } else { self.newest() };
        Ok(Wish { file, ..wish })
    }

    fn newest(&self) -> FileChoice {
        FileChoice::Newest {
            minecraft: self.from.version.clone(),
            loader: self.from.mod_loader,
            // The entry may be a stranger's, so the provider says what it is.
            record: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::{ModSource, ModState},
        test_support::{ProviderServer, incoming, online_mod},
    };
    use serde_json::json;

    fn entry(id: &str, file: u32) -> InstalledMod {
        InstalledMod {
            name: id.to_uppercase(),
            ..InstalledMod::minimal(
                id.into(),
                ModSource::Modrinth,
                format!("https://cdn.modrinth.com/data/{id}/versions/v{file}/{id}.jar"),
            )
        }
    }

    fn local(mods: Vec<InstalledMod>, off: &str) -> LocalModpack {
        let states = mods.iter().filter(|entry| entry.id == off);
        let states = states.map(|entry| ModState {
            is_off: true,
            ..ModState::usual(entry)
        });
        LocalModpack {
            name: "Mine".into(),
            version: "1.20.1".into(),
            mod_loader: ModLoader::Fabric,
            mod_states: states.collect(),
            mods,
            server: None,
            notes: Default::default(),
            unknown_mods: false,
            unlisted: Vec::new(),
            is_applied: false,
            last_synced: 0,
            modpack_id: None,
            manifest_error: None,
        }
    }

    #[test]
    fn what_is_off_only_counts_where_both_say_it() {
        let mine = Comparable::local(&local(vec![entry("sodium", 1)], "sodium")).unwrap();
        let on = Comparable::local(&local(vec![entry("sodium", 1)], "")).unwrap();
        assert_eq!(compare(&mine, &on).diff.changed.len(), 1);
        let shared = Comparable::manifest(incoming(vec![entry("sodium", 1)])).unwrap();
        let compared = compare(&mine, &shared);
        assert!(compared.diff.is_empty());
        assert_eq!(compared.to.name, "alpha");
    }

    #[test]
    fn what_is_missing_comes_as_the_other_pack_has_it_if_it_fits() {
        let mine = Comparable::local(&local(Vec::new(), "")).unwrap();
        let link = online_mod("link", "https://example.com/a.jar".into());
        let mut theirs = incoming(vec![entry("iris", 7), link.clone()]);
        let same = compare(&mine, &Comparable::manifest(theirs.clone()).unwrap());
        let iris = same.wish_for(&same.diff.added[0]).unwrap();
        assert_eq!(iris.file, FileChoice::Exact("v7".into()));
        assert_eq!(same.wish_for(&link), None);

        theirs.version = "1.21.1".into();
        let other = compare(&mine, &Comparable::manifest(theirs).unwrap());
        let iris = other.wish_for(&other.diff.added[0]).unwrap();
        assert_eq!(
            iris.file,
            FileChoice::Newest {
                minecraft: "1.20.1".into(),
                loader: ModLoader::Fabric,
                record: None
            }
        );
    }

    #[tokio::test]
    async fn a_file_that_is_for_something_else_is_not_taken_over() {
        let server = ProviderServer::start().await;
        for (id, minecraft) in [("iris", "1.20.1"), ("odd", "1.16.5")] {
            server.mock(|when, then| {
                when.path(format!("/v2/version/v7-{id}"));
                then.status(200).json_body(json!({
                    "id": format!("v7-{id}"), "project_id": id, "version_type": "beta",
                    "date_published": "2026-01-01T00:00:00Z", "dependencies": [],
                    "game_versions": [minecraft], "loaders": ["fabric"],
                    "files": [{
                        "hashes": { "sha1": "", "sha512": "" }, "primary": true, "size": 1,
                        "url": format!("https://cdn.modrinth.com/{id}.jar"),
                        "filename": "it.jar",
                    }],
                }));
            });
        }
        server.mock(|when, then| {
            when.path("/v2/version/v7-gone");
            then.status(404);
        });
        server.mock(|when, then| {
            when.path("/v2/version/v7-down");
            then.status(503);
        });
        let theirs = ["iris", "odd", "gone", "down"].map(|id| InstalledMod {
            download_url: format!("https://cdn.modrinth.com/data/{id}/versions/v7-{id}/it.jar"),
            ..entry(id, 7)
        });
        let mine = Comparable::local(&local(Vec::new(), "")).unwrap();
        let theirs = Comparable::manifest(incoming(theirs.to_vec())).unwrap();
        let compared = compare(&mine, &theirs);
        let checked = async |id: &str| {
            let mut added = compared.diff.added.iter();
            let entry = added.find(|it| it.id == id).unwrap();
            let wish = compared.wish_for(entry).unwrap();
            compared.checked(wish, entry).await.map(|it| it.file)
        };
        assert_eq!(
            checked("iris").await.unwrap(),
            FileChoice::Exact("v7-iris".into())
        );
        for id in ["odd", "gone"] {
            assert_eq!(checked(id).await.unwrap(), compared.newest());
        }
        assert!(checked("down").await.is_err());
    }

    #[test]
    fn a_strangers_pack_is_bounded() {
        let long = InstalledMod {
            name: format!("a\n{}", "b".repeat(5000)),
            id: "\u{1b}[31mlong".into(),
            download_url: "https://example.com/\u{1b}[2Ja.jar".into(),
            ..entry("long", 1)
        };
        let pack = Comparable::manifest(incoming(vec![long])).unwrap();
        assert_eq!(pack.mods[0].name.len(), MAX_NAME);
        let it = &pack.mods[0];
        for text in [&it.name, &it.id, &it.download_url] {
            assert!(!text.contains(char::is_control), "{text:?}");
        }
        let many = vec![entry("one", 1); MAX_MODS + 1];
        assert!(Comparable::manifest(incoming(many)).is_err());
        let broken = LocalModpack {
            manifest_error: Some("no".into()),
            ..local(Vec::new(), "")
        };
        assert!(Comparable::local(&broken).is_err());
    }
}
