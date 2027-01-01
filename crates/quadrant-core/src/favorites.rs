//! The mods, resource packs and other projects the user likes, to find them
//! again and to add several to a modpack at once.
//!
//! They are in a setting that settings sync leaves out. It keeps the newest copy
//! of all settings as a whole, so it would take away what was added on another
//! computer meanwhile, and a Quadrant that doesn't know the setting drops it
//! from the cloud. [`crate::account::library`] syncs each favorite by itself.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    Result,
    error::ErrorCode,
    models::{InstalledMod, ModSource, ModType},
    providers::Project,
    settings::{FAVORITES, FAVORITES_SYNCED, Values},
};

/// A project as it was when it became one, so that it can be shown offline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Favorite {
    pub source: ModSource,
    pub id: String,
    #[serde(default)]
    pub slug: String,
    pub name: String,
    #[serde(rename = "type")]
    pub mod_type: ModType,
    #[serde(default)]
    pub icon: String,
    pub added: DateTime<Utc>,
    /// What another version of Quadrant says of it.
    #[serde(flatten)]
    other: Map<String, Value>,
}

impl Favorite {
    /// `None` of what no provider has.
    pub fn new(project: &Project, added: DateTime<Utc>) -> Option<Self> {
        project.source.site()?;
        Some(Self {
            source: project.source.clone(),
            id: project.id.clone(),
            slug: project.slug.clone(),
            name: project.name.clone(),
            mod_type: project.mod_type,
            icon: project.mod_icon_url.clone(),
            added,
            other: Map::new(),
        })
    }

    /// Whether it is `project`, from either provider.
    pub fn is(&self, project: &Project) -> bool {
        let Project {
            id, source, slug, ..
        } = project;
        self.entry().is_mod(id, source, slug, project.mod_type)
    }

    /// Whether the user calls it `id`: its id there or its slug.
    pub fn is_called(&self, id: &str) -> bool {
        self.id == id || !self.slug.is_empty() && self.slug.eq_ignore_ascii_case(id)
    }

    /// It with what another version of Quadrant says only in `other`, added when
    /// the later one was: who adds it again doesn't want it to go because somebody
    /// removed the earlier one.
    pub(crate) fn with_what_only(&self, other: &Self) -> Self {
        let mut it = self.clone();
        for (key, value) in &other.other {
            it.other.entry(key).or_insert_with(|| value.clone());
        }
        it.added = it.added.max(other.added);
        it
    }

    /// As a modpack would list it.
    fn entry(&self) -> InstalledMod {
        InstalledMod {
            name: self.name.clone(),
            slug: self.slug.clone(),
            mod_icon_url: self.icon.clone(),
            mod_type: self.mod_type.into(),
            ..InstalledMod::minimal(self.id.clone(), self.source.clone(), String::new())
        }
    }
}

impl From<&Favorite> for Project {
    fn from(favorite: &Favorite) -> Self {
        Self::from(&favorite.entry())
    }
}

/// All of them, what was added last first.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Favorites {
    all: Vec<Favorite>,
    /// The same projects again, from the other provider, because another
    /// computer added them there. Each is shown once and goes with the one shown.
    twins: Vec<Favorite>,
    /// What another version of Quadrant wrote and this one can't read. It is
    /// written again as it was.
    unread: Vec<Value>,
    /// Whether the setting holds something else than a list.
    is_damaged: bool,
    /// The places in `all` by id and by slug, since every card on the screen
    /// asks in every frame.
    places: HashMap<String, Vec<usize>>,
}

impl Favorites {
    pub const MAX: usize = 500;

    pub fn read(values: &Values) -> Self {
        let mut all = Vec::new();
        let mut unread = Vec::new();
        for value in FAVORITES.read(values) {
            match Favorite::deserialize(&value) {
                Ok(favorite) if favorite.source.site().is_some() => all.push(favorite),
                _ => unread.push(value),
            }
        }
        let is_list = |value: &Value| value.is_array() || value.is_null();
        let mut favorites = Self {
            unread,
            is_damaged: !values.get(FAVORITES.key).is_none_or(is_list),
            ..Self::default()
        };
        favorites.replace(all);
        favorites
    }

    pub fn write(&self, values: &mut Values) {
        let all = self.each();
        let all = all.filter_map(|it| serde_json::to_value(it).ok());
        FAVORITES.write(values, all.chain(self.unread.iter().cloned()).collect());
        if self.is_damaged {
            // Those that were there aren't deleted from the account.
            values.remove(FAVORITES_SYNCED.key);
        }
    }

    /// The favorites that are there and can't be read, by their provider and id.
    /// `None` if there is no telling what one of them is.
    pub(crate) fn unread(&self) -> Option<Vec<(ModSource, String)>> {
        #[derive(Deserialize)]
        struct Named {
            source: Value,
            id: String,
        }
        if self.is_damaged {
            return None;
        }
        let mut unread = Vec::new();
        for value in &self.unread {
            let Named { source, id } = Named::deserialize(value).ok()?;
            // Otherwise it is from a provider that only a later Quadrant knows.
            if let Ok(source) = ModSource::deserialize(source) {
                unread.push((source, id));
            }
        }
        Some(unread)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Favorite> {
        self.all.iter()
    }

    /// Every one that is kept, also those that are shown as another one.
    pub(crate) fn each(&self) -> impl Iterator<Item = &Favorite> {
        self.all.iter().chain(&self.twins)
    }

    /// Keeps `each` instead, also over the limit: what another computer added
    /// isn't lost here.
    pub(crate) fn replace(&mut self, mut each: Vec<Favorite>) {
        each.sort_by_key(|favorite| std::cmp::Reverse(favorite.added));
        (self.all, self.twins) = Default::default();
        self.places.clear();
        for favorite in each {
            if self.has(&Project::from(&favorite)) {
                self.twins.push(favorite);
            } else {
                self.all.push(favorite);
                self.note_place(self.all.len() - 1);
            }
        }
    }

    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }

    pub fn has(&self, project: &Project) -> bool {
        let places = [&project.id, &project.slug].into_iter();
        let places = places.filter_map(|name| self.places.get(&place_key(name)));
        places.flatten().any(|place| self.all[*place].is(project))
    }

    /// Adds it, unless it is one from either provider.
    pub fn add(&mut self, favorite: Favorite) -> Result<()> {
        if self.has(&Project::from(&favorite)) {
            return Ok(());
        }
        if self.all.len() >= Self::MAX {
            return Err(ErrorCode::TooManyFavorites.into());
        }
        let place = self.all.partition_point(|it| it.added > favorite.added);
        self.all.insert(place, favorite);
        self.find_places();
        Ok(())
    }

    /// Removes what is `project`, from whichever provider.
    pub fn remove(&mut self, project: &Project) {
        self.all.retain(|favorite| !favorite.is(project));
        self.twins.retain(|favorite| !favorite.is(project));
        self.find_places();
    }

    fn find_places(&mut self) {
        self.places.clear();
        (0..self.all.len()).for_each(|place| self.note_place(place));
    }

    fn note_place(&mut self, place: usize) {
        let favorite = &self.all[place];
        for name in [&favorite.id, &favorite.slug] {
            self.places.entry(place_key(name)).or_default().push(place);
        }
    }
}

/// As [`Favorite::is`] compares names, or coarser.
fn place_key(name: &str) -> String {
    name.trim().to_lowercase()
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;

    fn project(source: ModSource, id: &str, slug: &str) -> Project {
        Project::from(&InstalledMod {
            name: format!("The {slug}"),
            slug: slug.into(),
            mod_type: ModType::Mod.into(),
            ..InstalledMod::minimal(id.into(), source, String::new())
        })
    }

    fn favorite(project: &Project, second: i64) -> Favorite {
        let added = DateTime::UNIX_EPOCH + TimeDelta::seconds(second);
        Favorite::new(project, added).unwrap()
    }

    #[test]
    fn a_favorite_is_one_on_both_providers() {
        let sodium = project(ModSource::Modrinth, "AANobbMI", "sodium");
        let twin = project(ModSource::CurseForge, "394468", "Sodium");
        let pack = Project {
            mod_type: ModType::ResourcePack,
            ..twin.clone()
        };
        let mut favorites = Favorites::default();
        favorites.add(favorite(&sodium, 1)).unwrap();
        favorites.add(favorite(&twin, 2)).unwrap();
        assert_eq!(favorites.iter().count(), 1);
        assert!(favorites.has(&twin) && !favorites.has(&pack));
        favorites.remove(&twin);
        assert!(favorites.is_empty());
    }

    #[test]
    fn one_that_another_computer_added_from_the_other_provider_is_shown_once() {
        let sodium = project(ModSource::Modrinth, "AANobbMI", "sodium");
        let twin = project(ModSource::CurseForge, "394468", "Sodium");
        let other = project(ModSource::CurseForge, "1", "other");
        let mut favorites = Favorites::default();
        let each = [
            favorite(&sodium, 1),
            favorite(&twin, 2),
            favorite(&other, 3),
        ];
        favorites.replace(each.to_vec());
        let shown: Vec<_> = favorites.iter().map(|it| it.id.as_str()).collect();
        assert_eq!(shown, ["1", "394468"]);
        let mut values = Values::new();
        favorites.write(&mut values);
        assert_eq!(values["favorites"].as_array().unwrap().len(), 3);
        let mut read = Favorites::read(&values);
        assert_eq!(read, favorites);
        read.remove(&sodium);
        assert_eq!(read.each().count(), 1);
    }

    #[test]
    fn the_newest_is_first_and_one_that_cant_be_read_costs_no_other() {
        let [a, b] = ["a", "b"].map(|id| project(ModSource::Modrinth, id, id));
        let mut favorites = Favorites::default();
        favorites.add(favorite(&b, 2)).unwrap();
        favorites.add(favorite(&a, 1)).unwrap();
        let mut values = Values::new();
        favorites.write(&mut values);
        let stored = values["favorites"].as_array_mut().unwrap();
        stored[0]["folder"] = "later".into();
        stored.push(serde_json::json!({ "id": 5 }));
        let written = values.clone();
        let mut read = Favorites::read(&values);
        let ids: Vec<_> = read.iter().map(|it| it.id.as_str()).collect();
        assert_eq!(ids, ["b", "a"]);
        assert_eq!(Project::from(read.iter().next().unwrap()), b);
        read.add(favorite(&a, 3)).unwrap();
        read.write(&mut values);
        assert_eq!(values, written);
    }

    #[test]
    fn there_are_only_so_many_and_none_of_a_link() {
        let mut favorites = Favorites::default();
        for id in 0..Favorites::MAX {
            let id = id.to_string();
            let it = project(ModSource::CurseForge, &id, &id);
            favorites.add(favorite(&it, 0)).unwrap();
        }
        let more = project(ModSource::Modrinth, "more", "more");
        let error = favorites.add(favorite(&more, 0)).unwrap_err();
        assert_eq!(
            ErrorCode::classify(&error),
            Some(ErrorCode::TooManyFavorites)
        );
        let link = project(ModSource::Online, "link", "");
        assert_eq!(Favorite::new(&link, Utc::now()), None);
    }
}
