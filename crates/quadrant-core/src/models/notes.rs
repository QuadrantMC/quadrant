//! What the user wrote down about a modpack and single mods in it, which nobody
//! else is told. Those of a synced modpack are kept with the Quadrant ID.

use serde::{Deserialize, Serialize};

use super::{InstalledMod, LocalModpack, ModSource};
use crate::{Result, error::ErrorCode};

/// A note in plain text, and tags to find what has it by.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Note {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

impl Note {
    /// In characters.
    pub const MAX_TEXT: usize = 2000;
    pub const MAX_TAGS: usize = 10;
    /// In characters.
    pub const MAX_TAG: usize = 30;
    /// What an account takes of a note, which is more than somebody may write:
    /// two texts can have become one below the other.
    const MAX_SYNCED_TEXT: usize = 4100;
    const MAX_SYNCED_TAGS: usize = 20;

    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.tags.is_empty()
    }

    /// As it is kept: without what can't be seen, and with every tag once,
    /// however it is written. An error says what is too long or too much.
    pub fn cleaned(&self) -> Result<Self> {
        self.cleaned_after(&Self::default())
    }

    /// [`Self::cleaned`] of what is different from `before`. One that two
    /// computers wrote to can have more than somebody may write, and only has to
    /// get no longer.
    pub fn cleaned_after(&self, before: &Self) -> Result<Self> {
        let text = match self.text == before.text {
            true => before.text.clone(),
            false => self.cleaned_text(Self::MAX_TEXT.max(before.text.chars().count()))?,
        };
        let tags = match self.tags == before.tags {
            true => before.tags.clone(),
            false => self.cleaned_tags(Self::MAX_TAGS.max(before.tags.len()))?,
        };
        Ok(Self { text, tags })
    }

    /// [`Self::cleaned`] for an account. An error says that it doesn't take it.
    pub(crate) fn cleaned_to_sync(&self) -> Result<Self> {
        Ok(Self {
            text: self.cleaned_text(Self::MAX_SYNCED_TEXT)?,
            tags: self.cleaned_tags(Self::MAX_SYNCED_TAGS)?,
        })
    }

    /// Whether it is so long that it can only be on this computer.
    pub fn is_too_long_to_sync(&self) -> bool {
        self.cleaned_to_sync().is_err()
    }

    fn cleaned_text(&self, max: usize) -> Result<String> {
        let text = clean_text(&self.text);
        if text.chars().count() > max {
            return Err(ErrorCode::NoteTooLong.into());
        }
        Ok(text)
    }

    fn cleaned_tags(&self, max: usize) -> Result<Vec<String>> {
        let mut tags: Vec<String> = Vec::new();
        for tag in self.tags.iter().flat_map(|tag| tag.split(',')) {
            let tag = clean_tag(tag);
            if tag.chars().count() > Self::MAX_TAG {
                return Err(ErrorCode::TagTooLong.into());
            }
            if !tag.is_empty() && !tags.iter().any(|known| is_same_tag(known, &tag)) {
                tags.push(tag);
            }
        }
        if tags.len() > max {
            return Err(ErrorCode::TooManyTags.into());
        }
        Ok(tags)
    }

    /// Puts `tags` after those it has.
    pub fn add_tags(&mut self, tags: &[String]) {
        self.tags.extend_from_slice(tags);
    }

    /// Takes `tags` away, however they are written.
    pub fn remove_tags(&mut self, tags: &[String]) {
        let tags = tags.iter().flat_map(|tag| tag.split(','));
        let tags: Vec<_> = tags.map(clean_tag).collect();
        self.tags
            .retain(|known| !tags.iter().any(|tag| is_same_tag(known, tag)));
    }

    /// Does to it what made `before` into `after`. Of the tags, what it got
    /// meanwhile stays. The text becomes the one of `after`.
    fn redo(&mut self, before: &Self, after: &Self) {
        if before.text != after.text {
            self.text.clone_from(&after.text);
        }
        if self.tags == before.tags {
            self.tags.clone_from(&after.tags);
            return;
        }
        let missing = |from: &Self, of: &Self| -> Vec<String> {
            let tags = of.tags.iter().filter(|tag| !from.has_tag(tag));
            tags.cloned().collect()
        };
        self.remove_tags(&missing(after, before));
        let mut added = missing(before, after);
        added.retain(|tag| !self.has_tag(tag));
        self.add_tags(&added);
    }

    /// It after both what made `before` into it and what made `before` into
    /// `ours`. Two texts stay one below the other, whatever the limit says.
    pub fn merged(&self, before: &Self, ours: &Self) -> Self {
        let mut note = self.clone();
        note.redo(before, ours);
        note.text = if self.text == before.text {
            ours.text.clone()
        } else if ours.text == before.text || has_lines(&self.text, &ours.text) {
            self.text.clone()
        } else if has_lines(&ours.text, &self.text) {
            ours.text.clone()
        } else {
            format!("{}\n\n{}", self.text, ours.text)
        };
        note
    }

    pub fn has_tag(&self, tag: &str) -> bool {
        self.tags.iter().any(|known| is_same_tag(known, tag))
    }

    /// Whether a search for `query` finds something in it, ignoring case. A
    /// search for nothing doesn't, and [one for a tag](search_for) only finds
    /// that one.
    pub fn matches(&self, query: &str) -> bool {
        if let Some(tag) = asked_tag(query) {
            return self.has_tag(tag);
        }
        let query = query.trim().to_lowercase();
        let has = |text: &String| text.to_lowercase().contains(&query);
        !query.is_empty() && (has(&self.text) || self.tags.iter().any(has))
    }
}

/// Whether all of `part` is in `text` already, in lines of its own.
fn has_lines(text: &str, part: &str) -> bool {
    part.is_empty() || format!("\n{text}\n").contains(&format!("\n{part}\n"))
}

/// Whether both are one tag, which doesn't depend on case.
pub fn is_same_tag(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

/// The search that finds what has `tag`, and nothing else.
pub fn search_for(tag: &str) -> String {
    format!("#{tag}")
}

/// The tag that `query` [asks for](search_for), if it does.
pub fn asked_tag(query: &str) -> Option<&str> {
    let tag = query.trim().strip_prefix('#')?.trim();
    Some(tag).filter(|tag| !tag.is_empty())
}

fn clean_text(text: &str) -> String {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let seen = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    let text: String = text.chars().filter(seen).collect();
    text.trim().to_string()
}

fn clean_tag(tag: &str) -> String {
    let words = tag.split(|c: char| c.is_whitespace() || c.is_control());
    let words: Vec<_> = words.filter(|word| !word.is_empty()).collect();
    words.join(" ")
}

/// The notes of a modpack and of the mods in it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PackNotes {
    #[serde(skip_serializing_if = "Note::is_empty")]
    pub pack: Note,
    /// Only the mods that have one.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mods: Vec<ModNote>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModNote {
    pub source: ModSource,
    pub id: String,
    #[serde(flatten)]
    pub note: Note,
}

impl ModNote {
    pub(crate) fn is_of(&self, entry: &InstalledMod) -> bool {
        self.id == entry.id && self.source == entry.source
    }
}

impl PackNotes {
    pub fn is_empty(&self) -> bool {
        self.pack.is_empty() && self.mods.is_empty()
    }

    /// That of one of the modpack's mods, if it has one.
    pub fn of(&self, entry: &InstalledMod) -> Option<&Note> {
        let mut mods = self.mods.iter();
        let found = mods.find(|it| it.is_of(entry));
        found.map(|it| &it.note)
    }

    /// Forgets the mods that aren't in `mods`.
    pub(crate) fn keep_only(&mut self, mods: &[InstalledMod]) {
        self.mods
            .retain(|it| mods.iter().any(|entry| it.is_of(entry)));
    }
}

impl LocalModpack {
    /// The tags of its mods, each once, by name.
    pub fn mod_tags(&self) -> Vec<String> {
        each_tag(self.notes.mods.iter().flat_map(|it| &it.note.tags))
    }
}

/// Every one of `tags` once, by name.
pub fn each_tag<'a>(tags: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut each: Vec<String> = Vec::new();
    for tag in tags {
        if !each.iter().any(|known| is_same_tag(known, tag)) {
            each.push(tag.clone());
        }
    }
    each.sort_by_cached_key(|tag| tag.to_lowercase());
    each
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str, tags: &[&str]) -> Note {
        Note {
            text: text.to_string(),
            tags: tags.iter().map(ToString::to_string).collect(),
        }
    }

    #[test]
    fn a_note_is_kept_without_what_cant_be_seen() {
        let typed = note(
            "  Two\r\nlines\u{0}\u{1b}[31m \n",
            &[" for  friends ", "For Friends", "", "a,b"],
        );
        let kept = note("Two\nlines[31m", &["for friends", "a", "b"]);
        assert_eq!(typed.cleaned().unwrap(), kept);
    }

    #[test]
    fn what_is_too_long_already_can_get_shorter_bit_by_bit() {
        let tags: Vec<_> = (0..12).map(|tag| tag.to_string()).collect();
        let before = Note {
            text: "a".repeat(3000),
            tags,
        };
        let mut after = before.clone();
        after.text.pop();
        after.tags.pop();
        assert_eq!(after.cleaned_after(&before).unwrap(), after);
        let mut longer = before.clone();
        longer.text.push('a');
        assert!(longer.cleaned_after(&before).is_err());
        let mut more = before.clone();
        more.tags.push("more".into());
        assert!(more.cleaned_after(&before).is_err());
    }

    #[test]
    fn what_was_taken_out_of_a_text_is_gone() {
        let before = note("One\nTwo", &[]);
        for after in ["", "One", "Two"] {
            let after = note(after, &[]);
            assert_eq!(before.merged(&before, &after), after);
            assert_eq!(after.merged(&before, &before), after);
        }
        // Not if it was changed on the other side.
        let other = note("One\nTwo\nThree", &[]);
        assert_eq!(other.merged(&before, &note("", &[])), other);
        assert_eq!(note("", &[]).merged(&before, &other), other);
    }

    #[test]
    fn a_tag_that_both_added_is_there_once() {
        let [ours, theirs] = [note("", &["Lan", "new"]), note("", &["old", "lan"])];
        let merged = theirs.merged(&note("", &[]), &ours);
        assert_eq!(merged.tags, ["old", "lan", "new"]);
    }

    #[test]
    fn a_note_has_its_limits_in_characters() {
        let code = |note: Note| ErrorCode::classify(&note.cleaned().unwrap_err()).unwrap();
        assert!(note(&"ї".repeat(2000), &[]).cleaned().is_ok());
        assert_eq!(code(note(&"a".repeat(2001), &[])), ErrorCode::NoteTooLong);
        assert!(note("", &[&"ї".repeat(30)]).cleaned().is_ok());
        assert_eq!(code(note("", &[&"a".repeat(31)])), ErrorCode::TagTooLong);
        let tags: Vec<_> = (0..11).map(|tag| tag.to_string()).collect();
        let mut many = Note::default();
        many.add_tags(&tags[..10]);
        assert!(many.cleaned().is_ok());
        many.add_tags(&tags[10..]);
        assert_eq!(code(many), ErrorCode::TooManyTags);
    }

    #[test]
    fn a_search_finds_text_and_tags() {
        let it = note("Keep it, the boss needs it", &["Performance"]);
        assert!(it.matches("BOSS") && it.matches("perform") && it.has_tag("performance"));
        assert!(!it.matches("shader") && !it.matches(" "));
    }

    #[test]
    fn a_search_for_a_tag_finds_no_other_one_and_no_text() {
        let it = note("Lan #party", &["Slow PC", "#1"]);
        assert!(it.matches("#slow pc") && it.matches(&search_for("#1")));
        for other in ["#slow", "#pc", "#lan", "#party", "#"] {
            assert_eq!(it.matches(other), other == "#", "{other}");
        }
    }

    #[test]
    fn a_change_leaves_what_came_meanwhile() {
        let before = note("Old", &["lan", "slow"]);
        let after = note("New", &["slow", "quests"]);
        let mut it = note("Old", &["lan", "slow", "from outside"]);
        it.redo(&before, &after);
        assert_eq!(it, note("New", &["slow", "from outside", "quests"]));
        let mut it = note("Other", &["lan"]);
        it.redo(&before, &before);
        assert_eq!(it, note("Other", &["lan"]));
        let mut it = before.clone();
        it.redo(&before, &after);
        assert_eq!(it, after);
    }
}
