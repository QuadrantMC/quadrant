//! What the mods of a pack need of each other, as their jars say it.
//!
//! It answers two questions: what stops working when a mod is turned off or
//! deleted, and what has to come along when one is turned on. The providers
//! can't tell, since a jar may come from anywhere, or carry what it needs.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::Serialize;

use crate::{
    Result,
    models::{ContentKind, InstalledMod, ModLoader},
    modpacks::{items::PackItem, jars::unlisted},
    on_off::entry_file,
    pack_dir::{PackDir, files::pack_files},
};

#[cfg(feature = "launcher")]
mod fit;
mod jar_mod;
#[cfg(feature = "launcher")]
mod linked;
#[cfg(feature = "launcher")]
mod together;

#[cfg(feature = "launcher")]
pub(crate) use fit::{Fit, Wanted};
use jar_mod::{JarMod, Need, read_jar};
#[cfg(feature = "launcher")]
pub use linked::LinkedMod;

/// A mod of the pack that has to do with another one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedMod {
    pub item: PackItem,
    pub name: String,
    /// The names of the mods it needs or that need it, whichever was asked.
    pub because_of: Vec<String>,
}

/// Something that no mod of the pack brings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingNeed {
    /// The id it goes by inside jars, which is no provider's.
    pub id: String,
    pub needed_by: Vec<String>,
}

/// What some mods need that isn't on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Lacking {
    /// What to turn on with them, and what that needs in turn.
    pub off: Vec<RelatedMod>,
    pub missing: Vec<MissingNeed>,
}

/// A mod of the pack as its jar has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JarOfMod<'a> {
    pub name: &'a str,
    /// `None` where the jar doesn't say.
    pub version: Option<&'a str>,
    pub path: &'a Path,
}

struct PackMod {
    /// Both, for an uploaded jar that was rebuilt: its entry and its file.
    items: Vec<PackItem>,
    name: String,
    is_on: bool,
    path: PathBuf,
    jar: Arc<JarMod>,
}

impl PackMod {
    fn is_any_of(&self, items: &[PackItem]) -> bool {
        self.items.iter().any(|item| items.contains(item))
    }
}

/// The mods of a pack with what each needs and brings.
#[derive(Default)]
pub struct PackNeeds {
    mods: Vec<PackMod>,
    /// Where its resource packs and shaders are, which need nothing.
    others: Vec<(PackItem, PathBuf)>,
}

impl PackNeeds {
    /// Reads the pack's jars, which takes a while the first time.
    pub async fn read(pack: &PackDir) -> Result<Self> {
        let pack = pack.clone();
        tokio::task::spawn_blocking(move || Self::read_now(&pack)).await?
    }

    pub(crate) fn read_now(pack: &PackDir) -> Result<Self> {
        let manifest = pack.manifest_or_empty()?;
        Self::of_folder(&pack.path(), manifest.mod_loader, &manifest.mods)
    }

    /// What the mods in `folder` need of each other, of which `entries` are
    /// listed. With those of a game without a modpack none is.
    pub(crate) fn of_folder(
        folder: &Path,
        loader: ModLoader,
        entries: &[InstalledMod],
    ) -> Result<Self> {
        let (listed, packs): (Vec<_>, Vec<_>) = entries
            .iter()
            .partition(|entry| ContentKind::of(entry.content_type()).is_none());
        let packs = packs.into_iter();
        let mut others: Vec<_> = packs
            .filter_map(|entry| Some((PackItem::of(entry), entry_file(folder, entry)?.path)))
            .collect();
        let mut mods: Vec<_> = listed
            .into_iter()
            .filter_map(|entry| {
                let file = entry_file(folder, entry)?;
                let jar = read_jar(&file.path, loader);
                Some(PackMod {
                    items: vec![PackItem::of(entry)],
                    name: jar.name_or(&entry.name, &entry.id),
                    is_on: file.is_on,
                    path: file.path,
                    jar,
                })
            })
            .collect();
        let files = unlisted(folder, pack_files(folder)?, entries);
        for file in files {
            if file.file.kind.is_some() {
                others.push((PackItem::File(file.file.to_string()), file.path));
                continue;
            }
            let jar = read_jar(&file.path, loader);
            if let Some(known) = mods.iter_mut().find(|known| Arc::ptr_eq(&known.jar, &jar)) {
                known.items.push(PackItem::File(file.file.name));
                continue;
            }
            mods.push(PackMod {
                name: jar.name_or("", &file.file.name),
                items: vec![PackItem::File(file.file.name)],
                is_on: file.is_on,
                path: file.path,
                jar,
            });
        }
        Ok(Self { mods, others })
    }

    /// Whether a mod that is on and none of `gone` brings what goes by this name
    /// in jars. The projects of mods mostly have the same one.
    pub(crate) fn is_brought(&self, slug: &str, gone: &[PackItem]) -> bool {
        let is_it = |id: &String| id.replace('_', "-") == slug.to_lowercase().replace('_', "-");
        let on = self.mods.iter().filter(|it| it.is_on);
        let mut on = on.filter(|it| !it.is_any_of(gone));
        on.any(|it| it.jar.brings.iter().any(is_it))
    }

    /// What `item` has for a jar, on or off. `None` for a mod whose file isn't
    /// there.
    pub fn jar_of(&self, item: &PackItem) -> Option<JarOfMod<'_>> {
        let it = self.mods.iter().find(|it| it.items.contains(item))?;
        Some(JarOfMod {
            name: &it.name,
            version: it.jar.version.as_deref(),
            path: &it.path,
        })
    }

    /// Where the resource pack or shader `item` is, on or off.
    pub fn pack_of(&self, item: &PackItem) -> Option<&Path> {
        let mut others = self.others.iter();
        others
            .find(|(it, _)| it == item)
            .map(|(_, path)| path.as_path())
    }

    /// The mods that are on and don't work without `items`: what needs one of
    /// them, what needs that, and so on. What another mod that stays brings
    /// too isn't missed.
    pub fn needing(&self, items: &[PackItem]) -> Vec<RelatedMod> {
        let mut stay = self.on_without(items);
        let mut found: Vec<RelatedMod> = Vec::new();
        loop {
            let lost = |place: &usize| {
                let mut names = Vec::new();
                for need in &self.mods[*place].jar.needs {
                    if !self.is_met(need, &stay) {
                        names.extend(
                            self.mods
                                .iter()
                                .enumerate()
                                .filter(|(other, it)| {
                                    it.is_on && !stay.contains(other) && it.jar.brings(need)
                                })
                                .map(|(_, it)| it.name.clone()),
                        );
                    }
                }
                names.sort();
                names.dedup();
                names
            };
            // Looked at together, so that each is named with what it lost and
            // not with what else was lost by it.
            let next: Vec<_> = (0..self.mods.len())
                .filter(|place| stay.contains(place))
                .map(|place| (place, lost(&place)))
                .filter(|(_, names)| !names.is_empty())
                .collect();
            if next.is_empty() {
                return found;
            }
            for (place, because_of) in next {
                stay.remove(&place);
                found.push(self.related(place, because_of));
            }
        }
    }

    /// What `items` need that is off or not in the pack, with what that needs
    /// in turn.
    pub fn lacking(&self, items: &[PackItem]) -> Lacking {
        let asked = |it: &PackMod| it.is_any_of(items);
        let mut on: HashSet<usize> = self
            .mods
            .iter()
            .enumerate()
            .filter(|(_, it)| it.is_on || asked(it))
            .map(|(place, _)| place)
            .collect();
        let mut to_look_at: Vec<usize> = (0..self.mods.len())
            .filter(|place| asked(&self.mods[*place]))
            .collect();
        let mut lacking = Lacking::default();
        let mut at = 0;
        while let Some(place) = to_look_at.get(at).copied() {
            at += 1;
            let it = &self.mods[place];
            for need in &it.jar.needs {
                if self.is_met(need, &on) {
                    // Already on its way for another one, which is worth saying.
                    let brought = lacking.off.iter_mut().find(|related| {
                        self.mods
                            .iter()
                            .any(|other| other.items[0] == related.item && other.jar.brings(need))
                    });
                    if let Some(related) = brought
                        && !related.because_of.contains(&it.name)
                    {
                        related.because_of.push(it.name.clone());
                    }
                    continue;
                }
                let off = self.mods.iter().position(|other| other.jar.brings(need));
                if let Some(off) = off {
                    on.insert(off);
                    to_look_at.push(off);
                    let because_of = vec![it.name.clone()];
                    lacking.off.push(self.related(off, because_of));
                } else {
                    note_missing(&mut lacking.missing, need, &it.name);
                }
            }
        }
        lacking
    }

    fn on_without(&self, items: &[PackItem]) -> HashSet<usize> {
        let mods = self.mods.iter().enumerate();
        mods.filter(|(_, it)| it.is_on && !it.is_any_of(items))
            .map(|(place, _)| place)
            .collect()
    }

    fn is_met(&self, need: &Need, on: &HashSet<usize>) -> bool {
        on.iter().any(|place| self.mods[*place].jar.brings(need))
    }

    fn related(&self, place: usize, because_of: Vec<String>) -> RelatedMod {
        let it = &self.mods[place];
        RelatedMod {
            item: it.items[0].clone(),
            name: it.name.clone(),
            because_of,
        }
    }
}

fn note_missing(missing: &mut Vec<MissingNeed>, need: &Need, needed_by: &str) {
    let id = need.name();
    match missing.iter_mut().find(|known| known.id == id) {
        Some(known) if known.needed_by.iter().any(|name| name == needed_by) => {}
        Some(known) => known.needed_by.push(needed_by.to_string()),
        None => missing.push(MissingNeed {
            id: id.to_string(),
            needed_by: vec![needed_by.to_string()],
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        models::{InstalledMod, ModType},
        modpacks::items::switch_mods,
        test_support::{online_mod, seed_pack, setup_mc_folder, zip_of},
    };

    /// An entry without a name goes by the one in its jar.
    fn entry(id: &str) -> InstalledMod {
        InstalledMod {
            name: String::new(),
            ..online_mod(id, format!("https://example.invalid/{id}.jar"))
        }
    }

    fn item(id: &str) -> PackItem {
        PackItem::of(&entry(id))
    }

    fn put(mc_folder: &Path, file: &str, metadata: &str) {
        let jar = zip_of(&[("fabric.mod.json", metadata.as_bytes())]);
        std::fs::write(mc_folder.join("modpacks/alpha").join(file), jar).unwrap();
    }

    /// Iris needs Sodium, Sodium needs Fabric API, and an extra for Iris that
    /// no entry names needs Iris. Lithium needs nothing here.
    fn pack(mc_folder: &Path) -> PackDir {
        let ids = ["iris", "sodium", "fabric-api", "lithium"];
        seed_pack(mc_folder, ids.map(entry).to_vec(), &[]);
        put(
            mc_folder,
            "iris.jar",
            r#"{"id":"iris","name":"Iris","depends":{"sodium":"*","minecraft":"1.20.1"}}"#,
        );
        put(
            mc_folder,
            "sodium.jar",
            r#"{"id":"sodium","name":"Sodium","depends":{"fabric-api":"*","fabricloader":"*"}}"#,
        );
        put(
            mc_folder,
            "fabric-api.jar",
            r#"{"id":"fabric-api","name":"Fabric API"}"#,
        );
        put(mc_folder, "lithium.jar", r#"{"id":"lithium"}"#);
        put(
            mc_folder,
            "mine.jar",
            r#"{"id":"mine","name":"Mine","depends":{"iris":"*"}}"#,
        );
        PackDir::open(mc_folder, "alpha").unwrap()
    }

    #[cfg(feature = "launcher")]
    #[tokio::test]
    async fn the_mods_that_are_on_know_which_of_them_they_need() {
        let (_dir, mc_folder) = setup_mc_folder();
        let named = |needs: PackNeeds| {
            let linked = needs.linked();
            let named = linked.iter().map(|it| {
                let needs = it.needs.iter().map(|need| linked[*need].name.clone());
                (it.name.clone(), needs.collect::<Vec<_>>().join(", "))
            });
            named.collect::<Vec<_>>()
        };
        let pairs = |list: &[(&str, &str)]| -> Vec<(String, String)> {
            let list = list.iter();
            list.map(|(a, b)| (a.to_string(), b.to_string())).collect()
        };
        let on = named(PackNeeds::read(&pack(&mc_folder)).await.unwrap());
        assert_eq!(on.len(), 5);
        assert_eq!(on[..2], pairs(&[("Fabric API", ""), ("Iris", "Sodium")]));
        assert!(on.contains(&("Mine".into(), "Iris".into())));

        let folder = mc_folder.join("modpacks/alpha");
        std::fs::rename(
            folder.join("sodium.jar"),
            folder.join("sodium.jar.disabled"),
        )
        .unwrap();
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let on = named(PackNeeds::read(&pack).await.unwrap());
        assert_eq!(on.len(), 4);
        assert!(on.contains(&("Iris".into(), String::new())));
    }

    fn names(related: &[RelatedMod]) -> Vec<(&str, String)> {
        related
            .iter()
            .map(|it| (it.name.as_str(), it.because_of.join(", ")))
            .collect()
    }

    #[tokio::test]
    async fn what_stops_working_is_followed_to_the_end() {
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = pack(&mc_folder);
        let needs = PackNeeds::read(&pack).await.unwrap();

        let needing = needs.needing(&[item("fabric-api")]);
        assert_eq!(
            names(&needing),
            [
                ("Sodium", "Fabric API".into()),
                ("Iris", "Sodium".into()),
                ("Mine", "Iris".into())
            ]
        );
        assert_eq!(needing[2].item, PackItem::File("mine.jar".into()));
        // Not what goes too.
        assert_eq!(
            names(&needs.needing(&[item("sodium"), item("iris")])),
            [("Mine", "Iris".into())]
        );
        assert!(needs.needing(&[item("lithium")]).is_empty());

        // What is off doesn't miss anything, and isn't missed.
        switch_mods(&pack, &[item("sodium")], false).unwrap();
        let needs = PackNeeds::read(&pack).await.unwrap();
        assert!(needs.needing(&[item("fabric-api")]).is_empty());
        assert!(needs.needing(&[item("sodium")]).is_empty());
    }

    #[tokio::test]
    async fn a_jar_says_what_it_is_unless_it_is_not_there() {
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = pack(&mc_folder);
        put(
            &mc_folder,
            "lithium.jar",
            r#"{"id":"lithium","version":"0.13.1"}"#,
        );
        switch_mods(&pack, &[item("lithium")], false).unwrap();
        std::fs::remove_file(pack.path().join("iris.jar")).unwrap();
        let needs = PackNeeds::read(&pack).await.unwrap();
        let jar = |item: PackItem| needs.jar_of(&item).map(|jar| (jar.name, jar.version));
        assert_eq!(jar(item("lithium")), Some(("lithium", Some("0.13.1"))));
        let mine = PackItem::File("mine.jar".into());
        assert_eq!(jar(mine), Some(("Mine", None)));
        assert_eq!(jar(item("iris")), None);
        let lithium = needs.jar_of(&item("lithium")).unwrap();
        assert!(lithium.path.ends_with("lithium.jar.disabled"));
    }

    #[tokio::test]
    async fn the_file_of_a_pack_is_there_and_no_mod() {
        let (_dir, mc_folder) = setup_mc_folder();
        let look = InstalledMod {
            mod_type: ModType::ResourcePack.into(),
            ..online_mod("look", "https://example.invalid/Look.zip".into())
        };
        let gone = InstalledMod {
            mod_type: ModType::ShaderPack.into(),
            ..online_mod("gone", "https://example.invalid/Gone.zip".into())
        };
        let (listed, missing) = (PackItem::of(&look), PackItem::of(&gone));
        seed_pack(
            &mc_folder,
            vec![look, gone],
            &[
                ("resourcepacks/Look.zip.disabled", "look"),
                ("shaderpacks/Mine.zip", "mine"),
            ],
        );
        let pack = PackDir::open(&mc_folder, "alpha").unwrap();
        let needs = PackNeeds::read(&pack).await.unwrap();
        let path = |item: &PackItem| Some(needs.pack_of(item)?.strip_prefix(pack.path()).unwrap());
        let mine = PackItem::File("shaderpacks/Mine.zip".into());
        assert_eq!(
            path(&listed),
            Some(Path::new("resourcepacks/Look.zip.disabled"))
        );
        assert_eq!(path(&mine), Some(Path::new("shaderpacks/Mine.zip")));
        assert_eq!(path(&missing), None);
        assert_eq!(needs.jar_of(&listed), None);
    }

    #[tokio::test]
    async fn what_another_mod_brings_too_is_not_missed() {
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = pack(&mc_folder);
        put(
            &mc_folder,
            "embedded.jar",
            r#"{"id":"embeddium","provides":["sodium"]}"#,
        );
        let needs = PackNeeds::read(&pack).await.unwrap();
        assert!(needs.needing(&[item("sodium")]).is_empty());
    }

    #[tokio::test]
    async fn turning_one_on_names_what_is_off_and_what_is_missing() {
        let (_dir, mc_folder) = setup_mc_folder();
        let pack = pack(&mc_folder);
        let all = [item("iris"), item("sodium"), item("fabric-api")];
        switch_mods(&pack, &all, false).unwrap();

        let needs = PackNeeds::read(&pack).await.unwrap();
        let lacking = needs.lacking(&[item("iris")]);
        assert_eq!(
            names(&lacking.off),
            [("Sodium", "Iris".into()), ("Fabric API", "Sodium".into())]
        );
        assert!(lacking.missing.is_empty());
        assert_eq!(needs.lacking(&[item("lithium")]), Lacking::default());

        std::fs::remove_file(pack.path().join("fabric-api.jar.disabled")).unwrap();
        let lacking = PackNeeds::read(&pack).await.unwrap().lacking(&all[..2]);
        assert!(lacking.off.is_empty());
        assert_eq!(
            lacking.missing,
            [MissingNeed {
                id: "fabric-api".into(),
                needed_by: vec!["Sodium".into()]
            }]
        );
    }
}
