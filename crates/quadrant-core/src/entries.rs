//! How the list of all modpacks and Minecrafts is arranged on this computer:
//! its [`order`], its [`groups`] and the [`icons`] in it.
//!
//! All of it is in settings that stay on this computer. An entry is known there
//! by its [`EntryKey`], so whoever renames, copies, deletes or brings back what
//! an entry stands for has to tell this module, or the entry loses its group and
//! its icon. The functions here change plain [`Values`] for that.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::settings::Values;

pub mod groups;
pub mod icons;
pub mod order;
pub mod pictures;

use groups::Groups;
use icons::{EntryIcon, Icons};

/// What an entry of the list is known by.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum EntryKey {
    /// The modpack of this name.
    Pack(String),
    /// The instance with this id, for a Minecraft without a modpack.
    Own(String),
}

impl EntryKey {
    pub fn pack(name: impl Into<String>) -> Self {
        Self::Pack(name.into())
    }

    pub fn own(id: impl Into<String>) -> Self {
        Self::Own(id.into())
    }
}

/// As it is stored.
impl fmt::Display for EntryKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pack(name) => write!(f, "pack:{name}"),
            Self::Own(id) => write!(f, "own:{id}"),
        }
    }
}

/// What belongs to an entry, for as long as it is deleted.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "EntryIcon::is_unset")]
    pub icon: EntryIcon,
}

impl Kept {
    /// For a new modpack that has the picture at `address` on the website it is
    /// from.
    pub fn from_website(address: Option<String>) -> Self {
        let icon = EntryIcon {
            chosen: None,
            website: address.filter(|address| !address.is_empty()),
        };
        Self { group: None, icon }
    }
}

/// What belongs to the entry `key`.
pub fn of(values: &Values, key: &EntryKey) -> Kept {
    Kept {
        group: Groups::read(values).of(key).map(str::to_string),
        icon: Icons::read(values).of(key).clone(),
    }
}

/// Gives the entry `key` exactly this, whatever one of that name had before.
/// Nothing is written that is already so.
pub fn give(values: &mut Values, key: &EntryKey, kept: &Kept) {
    if of(values, key) == *kept {
        return;
    }
    let mut groups = Groups::read(values);
    groups.put(key, kept.group.as_deref());
    groups.write(values);
    let mut icons = Icons::read(values);
    icons.set(key, kept.icon.clone());
    icons.write(values);
}

/// The entry `from` is called `to` now, or is gone.
pub fn follow(values: &mut Values, from: &EntryKey, to: Option<&EntryKey>) {
    if to == Some(from) {
        return;
    }
    let kept = of(values, from);
    // First, so that a group which only `from` is in stays where it is.
    if let Some(to) = to {
        give(values, to, &kept);
    }
    give(values, from, &Kept::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::{ENTRY_GROUPS, ENTRY_ICONS};
    use icons::Icon;

    fn kept(group: &str, icon: Icon) -> Kept {
        Kept {
            group: Some(group.to_string()),
            icon: EntryIcon {
                chosen: Some(icon),
                website: None,
            },
        }
    }

    #[test]
    fn a_group_and_an_icon_follow_a_rename_and_leave_nothing_behind() {
        let mut values = Values::new();
        let (old, new) = (EntryKey::pack("Alpha"), EntryKey::pack("Beta"));
        let had = kept("Testing", Icon::Look(3));
        give(&mut values, &old, &had);
        give(&mut values, &new, &kept("Other", Icon::Look(1)));

        follow(&mut values, &old, Some(&new));
        assert_eq!(of(&values, &new), had);
        assert_eq!(of(&values, &old), Kept::default());
        let groups = Groups::read(&values);
        let names: Vec<_> = groups.names().collect();
        assert_eq!(names, ["Testing"], "nothing was left in the other");

        follow(&mut values, &new, Some(&new));
        assert_eq!(of(&values, &new), had);
        follow(&mut values, &new, None);
        assert_eq!(of(&values, &new), Kept::default());
    }

    #[test]
    fn what_has_neither_writes_nothing() {
        let mut values = Values::new();
        let key = EntryKey::own("alpha");
        follow(&mut values, &key, Some(&EntryKey::own("beta")));
        follow(&mut values, &key, None);
        give(&mut values, &key, &Kept::default());
        assert!(values.is_empty());

        give(&mut values, &key, &kept("A", Icon::Name));
        follow(&mut values, &key, None);
        assert!(!values.contains_key(ENTRY_ICONS.key));
        assert!(!values.contains_key(ENTRY_GROUPS.key));
    }

    #[test]
    fn a_modpack_and_a_minecraft_of_one_name_are_two() {
        let mut values = Values::new();
        let had = kept("A", Icon::Name);
        give(&mut values, &EntryKey::pack("alpha"), &had);
        assert_eq!(of(&values, &EntryKey::own("alpha")), Kept::default());
        assert_eq!(
            serde_json::from_value::<Kept>(serde_json::json!(had)).unwrap(),
            had
        );
        assert_eq!(serde_json::from_str::<Kept>("{}").unwrap(), Kept::default());
    }
}
