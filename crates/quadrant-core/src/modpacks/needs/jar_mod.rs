//! What the jar of a mod brings and needs, with the jars inside it.

use std::{
    io::{Read, Seek},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock},
    time::SystemTime,
};

use crate::{
    archive::Archive,
    jar::{
        about::{About, Format},
        inner::{Budget, inner_jars},
    },
    models::{ModLoader, Side},
};

/// Fabric API has some fifty jars inside.
const MAX_INNER_JARS: usize = 256;
const MAX_INNER_BYTES: u64 = 128 * 1024 * 1024;
const MAX_DEPTH: usize = 3;

/// What the jar of a mod brings and needs, by the ids mods have in jars.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct JarMod {
    name: Option<String>,
    pub version: Option<String>,
    /// The lowercase ids that the jar itself has.
    #[cfg(feature = "launcher")]
    pub own: Vec<String>,
    /// Those and what the jars inside it have that a player's game loads.
    pub brings: Vec<String>,
    /// What it brings to a dedicated server.
    #[cfg(feature = "launcher")]
    pub server_brings: Vec<String>,
    pub needs: Vec<Need>,
    #[cfg(feature = "launcher")]
    pub server_needs: Vec<Need>,
    /// Where the mod does something, if it says so.
    pub side: Option<crate::models::Side>,
    /// See [`About`].
    #[cfg(feature = "launcher")]
    pub seems_client: bool,
    /// Which versions it asks for of what it needs, by lowercase ids. The game
    /// is one of them.
    #[cfg(feature = "launcher")]
    pub versions: Vec<(String, Vec<crate::jar::about::Range>)>,
}

/// Something a mod needs: one of these ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Need(Vec<String>);

impl Need {
    fn new(ids: Vec<String>) -> Option<Self> {
        let ids: Vec<_> = ids.into_iter().map(|id| id.to_lowercase()).collect();
        let is_loaders = ids.iter().any(|id| LOADERS_OWN.contains(&id.as_str()));
        (!ids.is_empty() && !is_loaders).then_some(Self(ids))
    }

    pub fn name(&self) -> &str {
        &self.0[0]
    }
}

/// What the game and the loaders bring, which no pack holds a file of.
const LOADERS_OWN: [&str; 14] = [
    "minecraft",
    "java",
    "mixinextras",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "forge",
    "neoforge",
    "fml",
    "fmlloader",
    "javafml",
    "lowcodefml",
    "mcp",
    "mixin",
];

impl JarMod {
    pub fn brings(&self, need: &Need) -> bool {
        need.0.iter().any(|id| self.brings.contains(id))
    }

    #[cfg(feature = "launcher")]
    pub fn brings_to_server(&self, need: &Need) -> bool {
        need.0.iter().any(|id| self.server_brings.contains(id))
    }

    /// What to call it: the name in the pack's list, or else the jar's own.
    pub fn name_or(&self, listed: &str, fallback: &str) -> String {
        let own = self.name.as_deref().unwrap_or(fallback);
        if listed.trim().is_empty() {
            own
        } else {
            listed
        }
        .to_string()
    }
}

impl From<About> for JarMod {
    fn from(about: About) -> Self {
        let ids = about.mods.iter().map(|it| &it.id).chain(&about.provides);
        let own: Vec<_> = ids.map(|id| id.to_lowercase()).collect();
        Self {
            brings: own.clone(),
            #[cfg(feature = "launcher")]
            server_brings: own.clone(),
            #[cfg(feature = "launcher")]
            own,
            #[cfg(feature = "launcher")]
            versions: (about.versions.into_iter())
                .map(|(id, ranges)| (id.to_lowercase(), ranges))
                .collect(),
            name: about.mods.first().and_then(|it| it.name.clone()),
            version: about.mods.first().and_then(|it| it.version.clone()),
            needs: about.needs.into_iter().filter_map(Need::new).collect(),
            #[cfg(feature = "launcher")]
            server_needs: (about.server_needs.into_iter())
                .filter_map(Need::new)
                .collect(),
            side: about.side,
            #[cfg(feature = "launcher")]
            seems_client: about.seems_client,
        }
    }
}

/// What the jar says, remembered until its size or modification time changes.
/// One that says nothing, or can't be read, brings and needs nothing.
pub(super) fn read_jar(path: &Path, loader: ModLoader) -> Arc<JarMod> {
    type Key = (PathBuf, u64, Option<SystemTime>, Format);
    static JARS: LazyLock<moka::sync::Cache<Key, Arc<JarMod>>> =
        LazyLock::new(|| moka::sync::Cache::new(4096));

    let Ok(metadata) = std::fs::metadata(path) else {
        return Arc::default();
    };
    let [first, ..] = Format::in_order_for(loader);
    let key = (
        path.to_path_buf(),
        metadata.len(),
        metadata.modified().ok(),
        first,
    );
    JARS.get_with(key, || match Archive::open(path) {
        Ok(mut archive) => {
            let mut budget = Budget {
                jars: MAX_INNER_JARS,
                bytes: MAX_INNER_BYTES,
            };
            Arc::new(read_archive(&mut archive, loader, &mut budget, 0))
        }
        Err(error) => {
            log::warn!("Can't look into {}: {error:#}", path.display());
            Arc::default()
        }
    })
}

fn read_archive(
    archive: &mut Archive<impl Read + Seek>,
    loader: ModLoader,
    budget: &mut Budget,
    depth: usize,
) -> JarMod {
    let mut jar = About::read(archive, loader).map_or_else(JarMod::default, JarMod::from);
    if depth < MAX_DEPTH {
        for mut inner in inner_jars(archive, budget) {
            let inner = read_archive(&mut inner, loader, budget, depth + 1);
            #[cfg(feature = "launcher")]
            jar.server_brings.extend(inner.server_brings);
            // One for servers only can stand in for a mod that a player needs,
            // which the game doesn't load.
            if inner.side != Some(Side::Server) {
                jar.brings.extend(inner.brings);
            }
        }
    }
    let mut needs = std::mem::take(&mut jar.needs);
    needs.retain(|need| !jar.brings(need));
    jar.needs = needs;
    #[cfg(feature = "launcher")]
    {
        let mut needs = std::mem::take(&mut jar.server_needs);
        needs.retain(|need| !jar.brings_to_server(need));
        jar.server_needs = needs;
    }
    jar
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{jar::about::MAX_ABOUT, test_support::zip_of};

    fn read(contents: &[u8], loader: ModLoader) -> Arc<JarMod> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.jar");
        std::fs::write(&path, contents).unwrap();
        read_jar(&path, loader)
    }

    #[test]
    fn a_jar_brings_what_the_jars_inside_it_bring() {
        let deepest = zip_of(&[("fabric.mod.json", br#"{"id":"deepest"}"#)]);
        let inner = zip_of(&[
            ("fabric.mod.json", br#"{"id":"inner","depends":{"x":"*"}}"#),
            ("META-INF/jars/deepest.jar", &deepest),
        ]);
        let library = zip_of(&[("some/Library.class", b"class")]);
        let jar = read(
            &zip_of(&[
                (
                    "fabric.mod.json",
                    br#"{"id":"Outer","name":"Out","provides":["other"],"depends":
                    {"inner":"*","deepest":"*","other":"*","java":"17","else":"*"}}"#,
                ),
                ("META-INF/jars/inner.jar", &inner),
                ("META-INF/jars/library.jar", &library),
                ("META-INF/jars/broken.jar", b"no jar"),
            ]),
            ModLoader::Fabric,
        );
        assert_eq!(jar.brings, ["outer", "other", "inner", "deepest"]);
        // What an inner one needs is the author's business.
        assert_eq!(jar.needs.len(), 1);
        assert_eq!(jar.needs[0].name(), "else");
        assert_eq!(jar.name_or("", "file.jar"), "Out");
        assert_eq!(jar.name_or("Listed", "file.jar"), "Listed");
    }

    #[test]
    fn a_stand_in_for_servers_brings_a_player_nothing() {
        let stand_in = zip_of(&[(
            "fabric.mod.json",
            br#"{"id":"stand-in","environment":"server","provides":["sodium"]}"#,
        )]);
        let jar = read(
            &zip_of(&[
                (
                    "fabric.mod.json",
                    br#"{"id":"voxy","depends":{"sodium":"*"}}"#,
                ),
                ("META-INF/jars/stand-in.jar", &stand_in),
            ]),
            ModLoader::Fabric,
        );
        assert_eq!(jar.brings, ["voxy"]);
        assert_eq!(jar.needs[0].name(), "sodium");
        #[cfg(feature = "launcher")]
        {
            assert_eq!(jar.server_brings, ["voxy", "stand-in", "sodium"]);
            assert!(jar.server_needs.is_empty());
        }
    }

    #[test]
    fn a_jar_for_several_loaders_is_read_as_the_packs() {
        let jar = zip_of(&[
            ("fabric.mod.json", br#"{"id":"on-fabric"}"#),
            ("META-INF/mods.toml", b"[[mods]]\nmodId=\"on_forge\""),
        ]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.jar");
        std::fs::write(&path, jar).unwrap();
        let brings = |loader| read_jar(&path, loader).brings.clone();
        assert_eq!(brings(ModLoader::Fabric), ["on-fabric"]);
        assert_eq!(brings(ModLoader::NeoForge), ["on_forge"]);
    }

    #[test]
    fn what_is_too_large_or_no_jar_says_nothing() {
        let huge = format!(
            r#"{{"id":"huge","name":"{}"}}"#,
            "x".repeat(MAX_ABOUT as usize)
        );
        let jar = zip_of(&[("fabric.mod.json", huge.as_bytes())]);
        assert_eq!(*read(&jar, ModLoader::Fabric), JarMod::default());
        assert_eq!(*read(b"no jar", ModLoader::Fabric), JarMod::default());
    }

    #[test]
    fn another_file_in_its_place_is_read_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.jar");
        for id in ["one", "another"] {
            let metadata = format!(r#"{{"id":"{id}"}}"#);
            std::fs::write(&path, zip_of(&[("fabric.mod.json", metadata.as_bytes())])).unwrap();
            assert_eq!(read_jar(&path, ModLoader::Fabric).brings, [id]);
        }
    }
}
