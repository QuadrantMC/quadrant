//! Where each modpack was last chosen to be played or applied, which is what
//! its main button does from then on.
//!
//! They are in the setting [`PACK_PLACES`], one entry for each modpack's name.
//! What a later Quadrant or a person wrote there stays as it is, and counts for
//! nothing where it can't be read.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::settings::{PACK_PLACES, Values};

/// Where a modpack can go.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Place {
    /// It is played with an instance of Quadrant's.
    #[default]
    Quadrant,
    /// The Minecraft folder, which Minecraft's own launcher starts.
    Minecraft,
    /// The Prism Launcher instance with this id.
    Prism(String),
}

impl From<Place> for String {
    fn from(place: Place) -> Self {
        match place {
            Place::Quadrant => "quadrant".to_string(),
            Place::Minecraft => "minecraft".to_string(),
            Place::Prism(id) => format!("prism:{id}"),
        }
    }
}

impl TryFrom<String> for Place {
    type Error = String;

    fn try_from(stored: String) -> Result<Self, String> {
        match stored.as_str() {
            "quadrant" => Ok(Self::Quadrant),
            "minecraft" => Ok(Self::Minecraft),
            _ => match stored.strip_prefix("prism:") {
                Some(id) if !id.is_empty() => Ok(Self::Prism(id.to_string())),
                _ => Err(format!("{stored:?} is no place")),
            },
        }
    }
}

/// The place chosen for a modpack.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UsedPlace {
    pub place: Place,
    /// When the modpack was last applied or played there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<DateTime<Utc>>,
    /// When its game last started in Quadrant. Modpacks can share an instance,
    /// which doesn't know which of them was played then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub played: Option<DateTime<Utc>>,
}

/// By the names of the modpacks.
pub type PackPlaces = BTreeMap<String, UsedPlace>;

pub fn read(values: &Values) -> PackPlaces {
    let stored = PACK_PLACES.read(values).into_iter();
    stored
        .filter_map(|(pack, used)| Some((pack, parse(&used)?)))
        .collect()
}

fn parse(stored: &Value) -> Option<UsedPlace> {
    UsedPlace::deserialize(stored).ok()
}

/// Remembers `place` for the modpack.
pub fn choose(values: &mut Values, pack: &str, place: &Place) {
    change(values, pack, |used| used.place = place.clone());
}

/// Remembers when the modpack was last used.
pub fn used(values: &mut Values, pack: &str, at: DateTime<Utc>) {
    change(values, pack, |used| used.at = Some(at));
}

/// Remembers when the modpack's game last started in Quadrant.
pub fn played(values: &mut Values, pack: &str, at: DateTime<Utc>) {
    change(values, pack, |used| used.played = Some(at));
}

fn change(values: &mut Values, pack: &str, change: impl FnOnce(&mut UsedPlace)) {
    let mut places = PACK_PLACES.read(values);
    let mut used = places.get(pack).and_then(parse).unwrap_or_default();
    change(&mut used);
    places.insert(pack.to_string(), serde_json::json!(used));
    PACK_PLACES.write(values, places);
}

/// Keeps the place of a modpack that was renamed `to` or forgets that of one
/// that was deleted. Answers whether that changed anything.
pub fn follow(values: &mut Values, pack: &str, to: Option<&str>) -> bool {
    let mut places = PACK_PLACES.read(values);
    let used = places.remove(pack);
    // What is there for the new name is about a modpack that is gone.
    let replaced = to.and_then(|to| places.remove(to));
    if used.is_none() && replaced.is_none() {
        return false;
    }
    if let (Some(to), Some(used)) = (to, used) {
        places.insert(to.to_string(), used);
    }
    PACK_PLACES.write(values, places);
    true
}

/// What is stored for the modpack, for as long as it is deleted.
pub fn kept(values: &Values, pack: &str) -> Option<Value> {
    PACK_PLACES.read(values).remove(pack)
}

/// Gives a modpack that is back its place, or takes that of another away.
pub fn give(values: &mut Values, pack: &str, kept: Option<Value>) {
    let mut places = PACK_PLACES.read(values);
    let had = places.get(pack);
    if had == kept.as_ref() {
        return;
    }
    match kept {
        Some(kept) => places.insert(pack.to_string(), kept),
        None => places.remove(pack),
    };
    PACK_PLACES.write(values, places);
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stored(places: Value) -> Values {
        let mut values = Values::new();
        values.insert(PACK_PLACES.key.to_string(), places);
        values
    }

    #[test]
    fn a_chosen_place_is_read_again() {
        let mut values = Values::new();
        let prism = Place::Prism("1.21: mods".to_string());
        choose(&mut values, "A", &Place::Quadrant);
        choose(&mut values, "B", &Place::Minecraft);
        choose(&mut values, "C", &prism);
        assert_eq!(
            values["packPlaces"],
            json!({
                "A": {"place": "quadrant"},
                "B": {"place": "minecraft"},
                "C": {"place": "prism:1.21: mods"},
            })
        );
        let places = read(&values);
        let place = |pack: &str| places[pack].place.clone();
        assert_eq!(
            [place("A"), place("B"), place("C")],
            [Place::Quadrant, Place::Minecraft, prism]
        );
    }

    #[test]
    fn a_choice_keeps_when_the_modpack_was_used_and_a_use_keeps_the_choice() {
        let at = "2026-12-30T12:00:00Z".parse().unwrap();
        let mut values = Values::new();
        choose(&mut values, "A", &Place::Minecraft);
        used(&mut values, "A", at);
        let started = "2026-12-30T11:00:00.123456789Z".parse().unwrap();
        played(&mut values, "A", started);
        let now = |values: &Values| read(values)["A"].clone();
        let expected = |place| UsedPlace {
            place,
            at: Some(at),
            played: Some(started),
        };
        assert_eq!(now(&values), expected(Place::Minecraft));
        choose(&mut values, "A", &Place::Quadrant);
        assert_eq!(now(&values), expected(Place::Quadrant));
    }

    #[test]
    fn what_cannot_be_read_counts_for_nothing_and_stays() {
        let broken = json!({
            "Word": {"place": "moon"},
            "Prism": {"place": "prism:"},
            "Type": 3,
            "Date": {"place": "minecraft", "at": "yesterday"},
            "Fine": {"place": "minecraft", "later": true},
        });
        let mut values = stored(broken.clone());
        assert_eq!(read(&values).keys().collect::<Vec<_>>(), ["Fine"]);

        choose(&mut values, "Type", &Place::Minecraft);
        assert_eq!(read(&values)["Type"].place, Place::Minecraft);
        for kept in ["Word", "Prism", "Date", "Fine"] {
            assert_eq!(values["packPlaces"][kept], broken[kept], "{kept}");
        }
        assert!(read(&stored(json!("minecraft"))).is_empty());
    }

    #[test]
    fn a_place_follows_its_modpack() {
        let mut values = Values::new();
        assert!(!follow(&mut values, "A", Some("B")));
        assert!(!follow(&mut values, "A", None));
        assert!(values.is_empty());

        choose(&mut values, "A", &Place::Minecraft);
        choose(&mut values, "B", &Place::Prism("old".to_string()));
        assert!(follow(&mut values, "A", Some("B")));
        assert_eq!(
            values["packPlaces"],
            json!({"B": {"place": "minecraft"}}),
            "it takes the place of an old entry"
        );
        // One without a choice doesn't take over that of a modpack that is gone.
        assert!(follow(&mut values, "New", Some("B")));
        assert!(read(&values).is_empty());

        choose(&mut values, "A", &Place::Minecraft);
        assert!(follow(&mut values, "A", None));
        assert!(read(&values).is_empty());
    }

    #[test]
    fn a_modpack_that_is_back_has_the_place_it_had() {
        let mut values = Values::new();
        choose(&mut values, "A", &Place::Minecraft);
        let had = kept(&values, "A");
        follow(&mut values, "A", None);
        give(&mut values, "A 2", had);
        assert_eq!(read(&values)["A 2"].place, Place::Minecraft);
        give(&mut values, "A 2", None);
        assert!(read(&values).is_empty());

        let mut untouched = Values::new();
        give(&mut untouched, "A", kept(&Values::new(), "A"));
        assert!(untouched.is_empty());
    }
}
