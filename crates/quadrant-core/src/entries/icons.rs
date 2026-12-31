//! Which icon each entry of the list has.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{EntryKey, pictures::is_picture_name};
use crate::settings::{ENTRY_ICONS, Values};

/// An icon that the user chose.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Icon {
    /// The one drawn from the name, over the picture from a website.
    Name,
    /// The pictures of its mods.
    Mods,
    /// The picture of the world that was played last.
    World,
    /// One of the drawn ones, by its number.
    Look(u8),
    /// A picture of the user's own, by the name that
    /// [`pictures`](super::pictures) keeps it under.
    Picture(String),
}

impl From<Icon> for String {
    fn from(icon: Icon) -> Self {
        match icon {
            Icon::Name => "name".to_string(),
            Icon::Mods => "mods".to_string(),
            Icon::World => "world".to_string(),
            Icon::Look(number) => format!("look:{number}"),
            Icon::Picture(name) => format!("picture:{name}"),
        }
    }
}

impl TryFrom<String> for Icon {
    type Error = String;

    fn try_from(stored: String) -> Result<Self, String> {
        let icon = match stored.split_once(':') {
            None if stored == "name" => Some(Self::Name),
            None if stored == "mods" => Some(Self::Mods),
            None if stored == "world" => Some(Self::World),
            Some(("look", number)) => number.parse().ok().map(Self::Look),
            Some(("picture", name)) if is_picture_name(name) => {
                Some(Self::Picture(name.to_string()))
            }
            _ => None,
        };
        icon.ok_or_else(|| format!("{stored:?} is no icon"))
    }
}

/// What is known of an entry's icon. While nothing is chosen it is the picture
/// from the website, or else the best that the entry has by itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntryIcon {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "known"
    )]
    pub chosen: Option<Icon>,
    /// The address of the picture that the modpack has where it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
}

/// One that a later Quadrant wrote counts as none.
fn known<'de, D: serde::Deserializer<'de>>(stored: D) -> Result<Option<Icon>, D::Error> {
    let stored = Value::deserialize(stored)?;
    Ok(serde_json::from_value(stored).ok())
}

impl EntryIcon {
    pub fn is_unset(&self) -> bool {
        *self == Self::default()
    }
}

/// The icons by the entries that have one of their own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Icons(BTreeMap<String, EntryIcon>);

impl Icons {
    pub fn read(values: &Values) -> Self {
        let stored = ENTRY_ICONS.read(values).into_iter();
        let icons =
            stored.filter_map(|(key, icon)| Some((key, serde_json::from_value(icon).ok()?)));
        Self(icons.collect())
    }

    pub fn write(&self, values: &mut Values) {
        if self.0.is_empty() {
            values.remove(ENTRY_ICONS.key);
            return;
        }
        let icons = self.0.iter();
        let icons = icons.map(|(key, icon)| (key.clone(), serde_json::json!(icon)));
        ENTRY_ICONS.write(values, icons.collect());
    }

    pub fn of(&self, key: &EntryKey) -> &EntryIcon {
        static UNSET: EntryIcon = EntryIcon {
            chosen: None,
            website: None,
        };
        self.0.get(&key.to_string()).unwrap_or(&UNSET)
    }

    pub fn set(&mut self, key: &EntryKey, icon: EntryIcon) {
        let key = key.to_string();
        if icon.is_unset() {
            self.0.remove(&key);
        } else {
            self.0.insert(key, icon);
        }
    }

    /// Has the entry show `chosen`, or what it shows by itself.
    pub fn choose(&mut self, key: &EntryKey, chosen: Option<Icon>) {
        let website = self.of(key).website.clone();
        self.set(key, EntryIcon { chosen, website });
    }

    /// Whether any entry shows the picture kept under this name.
    pub fn have_picture(&self, name: &str) -> bool {
        let mut chosen = self.0.values().filter_map(|icon| icon.chosen.as_ref());
        chosen.any(|icon| matches!(icon, Icon::Picture(picture) if picture == name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_choice_is_read_again_and_keeps_what_the_website_has() {
        let mut values = Values::new();
        let key = EntryKey::pack("A");
        let picture = format!("{}.png", "0f".repeat(32));
        let mut icons = Icons::default();
        let website = Some("https://cdn.modrinth.com/a.png".to_string());
        let chosen = None;
        icons.set(&key, EntryIcon { chosen, website });
        icons.choose(&key, Some(Icon::Picture(picture.clone())));
        icons.choose(&EntryKey::own("b"), Some(Icon::Look(2)));
        icons.choose(&EntryKey::own("c"), Some(Icon::Name));
        icons.choose(&EntryKey::own("d"), Some(Icon::World));
        icons.choose(&EntryKey::pack("E"), Some(Icon::Mods));
        icons.write(&mut values);
        assert_eq!(
            values["entryIcons"],
            json!({
                "pack:A": {
                    "chosen": format!("picture:{picture}"),
                    "website": "https://cdn.modrinth.com/a.png",
                },
                "own:b": {"chosen": "look:2"},
                "own:c": {"chosen": "name"},
                "own:d": {"chosen": "world"},
                "pack:E": {"chosen": "mods"},
            })
        );
        let mut read = Icons::read(&values);
        assert_eq!(read, icons);
        assert!(read.have_picture(&picture) && !read.have_picture("other"));

        read.choose(&key, None);
        assert_eq!(read.of(&key).chosen, None);
        assert!(read.of(&key).website.is_some());
        read.choose(&EntryKey::own("b"), None);
        assert_eq!(read.of(&EntryKey::own("b")), &EntryIcon::default());
    }

    #[test]
    fn what_is_no_icon_counts_as_none() {
        let mut values = Values::new();
        values.insert(
            "entryIcons".into(),
            json!({
                "pack:A": {"chosen": "picture:../../secret.png", "website": "w"},
                "pack:B": {"chosen": "look:900"},
                "pack:C": 3,
                "pack:D": {"chosen": "animated:3"},
            }),
        );
        let icons = Icons::read(&values);
        for name in ["A", "B", "C", "D"] {
            assert_eq!(icons.of(&EntryKey::pack(name)).chosen, None, "{name}");
        }
        assert!(icons.of(&EntryKey::pack("A")).website.is_some());
    }
}
