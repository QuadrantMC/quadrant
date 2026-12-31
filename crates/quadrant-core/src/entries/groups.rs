//! The groups that the user sorts the list into.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::EntryKey;
use crate::settings::{ENTRY_GROUPS, Values};

/// How long the name of a group may be.
const LONGEST: usize = 60;

/// The groups in the order they were made. Each has something in it: one that
/// loses the last is gone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Groups {
    /// Whether the list has headings, which is a choice even while there are
    /// groups.
    pub shown: bool,
    list: Vec<Group>,
    /// Whether what is in no group is folded.
    rest_folded: bool,
    /// The names of the groups by what is in them.
    members: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Group {
    name: String,
    #[serde(default)]
    folded: bool,
}

impl Default for Groups {
    fn default() -> Self {
        Self {
            shown: true,
            list: Vec::new(),
            rest_folded: false,
            members: BTreeMap::new(),
        }
    }
}

/// `typed` as the name of a group, if it can be one.
pub fn group_name(typed: &str) -> Option<String> {
    let name = typed.trim();
    let fits = !name.is_empty() && name.chars().count() <= LONGEST;
    (fits && !name.contains(char::is_control)).then(|| name.to_string())
}

impl Groups {
    pub fn read(values: &Values) -> Self {
        let stored = Value::Object(ENTRY_GROUPS.read(values));
        let mut groups: Self = serde_json::from_value(stored).unwrap_or_default();
        groups.tidy();
        groups
    }

    pub fn write(&self, values: &mut Values) {
        if *self == Self::default() {
            values.remove(ENTRY_GROUPS.key);
        } else if let Value::Object(stored) = serde_json::json!(self) {
            ENTRY_GROUPS.write(values, stored);
        }
    }

    /// Has a group for each one that something is in, and no other.
    fn tidy(&mut self) {
        let Self { list, members, .. } = self;
        list.retain(|group| members.values().any(|name| *name == group.name));
        for name in members.values() {
            if !list.iter().any(|group| group.name == *name) {
                list.push(Group {
                    name: name.clone(),
                    folded: false,
                });
            }
        }
        if list.is_empty() {
            self.rest_folded = false;
        }
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.list.iter().map(|group| group.name.as_str())
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    /// The group that `typed` names, whatever its capitals.
    pub fn named(&self, typed: &str) -> Option<&str> {
        let wanted = typed.trim().to_lowercase();
        self.names().find(|name| name.to_lowercase() == wanted)
    }

    /// The group that the entry is in.
    pub fn of(&self, key: &EntryKey) -> Option<&str> {
        self.members.get(&key.to_string()).map(String::as_str)
    }

    /// Puts the entry in the group of this name, which is made if there is none,
    /// or in no group.
    pub fn put(&mut self, key: &EntryKey, group: Option<&str>) {
        let key = key.to_string();
        match group {
            Some(group) => {
                let name = self.named(group).unwrap_or(group.trim()).to_string();
                self.members.insert(key, name);
            }
            None => {
                self.members.remove(&key);
            }
        }
        self.tidy();
    }

    /// Calls the group `to`. If there is one of that name already, what is in
    /// both is in that one.
    pub fn rename(&mut self, name: &str, to: &str) {
        let other = self.named(to).filter(|other| *other != name);
        let to = other.unwrap_or(to.trim()).to_string();
        for member in self.members.values_mut().filter(|member| *member == name) {
            member.clone_from(&to);
        }
        if let Some(group) = self.list.iter_mut().find(|group| group.name == name)
            && !self.members.is_empty()
        {
            group.name = to.clone();
        }
        let mut seen = false;
        // The one that was there first keeps its place.
        self.list
            .retain(|group| group.name != to || !std::mem::replace(&mut seen, true));
        self.tidy();
    }

    /// Takes the group away, and nothing that is in it.
    pub fn remove(&mut self, name: &str) {
        self.members.retain(|_, group| group != name);
        self.tidy();
    }

    /// Undoes [`Self::remove`] with the groups from before it. What was put in
    /// another group since stays there.
    pub fn bring_back(&mut self, name: &str, before: &Self) {
        let Some(place) = before.list.iter().position(|group| group.name == name) else {
            return;
        };
        if !self.names().any(|known| known == name) {
            let group = before.list[place].clone();
            self.list.insert(place.min(self.list.len()), group);
        }
        let theirs = before.members.iter().filter(|(_, group)| *group == name);
        for (key, group) in theirs {
            self.members
                .entry(key.clone())
                .or_insert_with(|| group.clone());
        }
        self.tidy();
    }

    /// Whether what is in the group is hidden, or what is in none.
    pub fn is_folded(&self, group: Option<&str>) -> bool {
        match group {
            Some(name) => self
                .list
                .iter()
                .any(|group| group.name == name && group.folded),
            None => self.rest_folded,
        }
    }

    pub fn fold(&mut self, group: Option<&str>, folded: bool) {
        match group {
            Some(name) => {
                for group in self.list.iter_mut().filter(|group| group.name == name) {
                    group.folded = folded;
                }
            }
            None => self.rest_folded = folded,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(name: &str) -> EntryKey {
        EntryKey::pack(name)
    }

    fn groups(members: &[(&str, &str)]) -> Groups {
        let mut groups = Groups::default();
        for (pack, group) in members {
            groups.put(&key(pack), Some(group));
        }
        groups
    }

    fn names(groups: &Groups) -> Vec<&str> {
        groups.names().collect()
    }

    #[test]
    fn a_group_is_there_as_long_as_something_is_in_it() {
        let mut groups = groups(&[("A", "Friends"), ("B", "Testing"), ("C", " friends ")]);
        assert_eq!(names(&groups), ["Friends", "Testing"]);
        assert_eq!(groups.of(&key("C")), Some("Friends"));
        groups.put(&key("A"), None);
        assert_eq!(names(&groups), ["Friends", "Testing"]);
        groups.put(&key("C"), Some("Testing"));
        assert_eq!(names(&groups), ["Testing"]);
        groups.remove("Testing");
        assert_eq!(groups, Groups::default());
        assert!(groups.is_empty());
    }

    #[test]
    fn a_removed_group_comes_back_as_it_was() {
        let mut groups = groups(&[("A", "One"), ("B", "Two"), ("C", "Two"), ("D", "Three")]);
        groups.fold(Some("Two"), true);
        let before = groups.clone();
        groups.remove("Two");
        assert_eq!(names(&groups), ["One", "Three"]);
        groups.bring_back("Two", &before);
        assert_eq!(groups, before);

        groups.remove("Two");
        groups.put(&key("C"), Some("Three"));
        groups.bring_back("Two", &before);
        assert_eq!(names(&groups), ["One", "Two", "Three"]);
        assert_eq!(groups.of(&key("B")), Some("Two"));
        assert_eq!(groups.of(&key("C")), Some("Three"), "it was moved since");
    }

    #[test]
    fn a_group_keeps_its_place_and_fold_when_it_is_renamed() {
        let mut groups = groups(&[("A", "One"), ("B", "Two"), ("C", "Three")]);
        groups.fold(Some("Two"), true);
        groups.rename("Two", "two");
        assert_eq!(names(&groups), ["One", "two", "Three"]);
        assert!(groups.is_folded(Some("two")));
        assert_eq!(groups.of(&key("B")), Some("two"));

        // Into one that is there.
        groups.rename("Three", "ONE");
        assert_eq!(names(&groups), ["One", "two"]);
        assert_eq!(groups.of(&key("C")), Some("One"));
        assert_eq!(groups.of(&key("A")), Some("One"));
        groups.rename("nothing", "Four");
        assert_eq!(names(&groups), ["One", "two"]);
    }

    #[test]
    fn they_are_read_as_they_were_written() {
        let mut values = Values::new();
        Groups::default().write(&mut values);
        assert!(values.is_empty());

        let mut groups = groups(&[("A", "One")]);
        groups.fold(None, true);
        groups.shown = false;
        groups.write(&mut values);
        assert_eq!(
            values["entryGroups"],
            json!({
                "shown": false,
                "list": [{"name": "One", "folded": false}],
                "restFolded": true,
                "members": {"pack:A": "One"},
            })
        );
        assert_eq!(Groups::read(&values), groups);
        assert!(groups.is_folded(None) && !groups.is_folded(Some("One")));
        // Without a heading nothing could unfold it.
        groups.remove("One");
        assert!(!groups.is_folded(None));

        values.insert("entryGroups".into(), json!({"members": {"own:b": "Lost"}}));
        assert_eq!(names(&Groups::read(&values)), ["Lost"]);
        values.insert("entryGroups".into(), json!({"members": 3}));
        assert_eq!(Groups::read(&values), Groups::default());
    }

    #[test]
    fn a_name_is_one_short_line() {
        assert_eq!(group_name("  With friends "), Some("With friends".into()));
        assert_eq!(group_name(&"ї".repeat(60)), Some("ї".repeat(60)));
        for name in ["", "  ", "a\nb", &"a".repeat(61)] {
            assert_eq!(group_name(name), None, "{name:?}");
        }
    }
}
