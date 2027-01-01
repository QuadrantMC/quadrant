//! What is synced, one by one, and what becomes of an item that was changed on
//! more than one computer.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    favorites::Favorite,
    models::{ModSource, Note},
};

/// What the API calls a kind of item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Favorite,
    Modpack,
    Mod,
    /// One that only a later Quadrant knows.
    #[serde(other)]
    Other,
}

/// Names an item, the same on every computer. It tells what somebody likes and
/// has, so it is in no log.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Key {
    pub kind: Kind,
    pub key: String,
}

impl Key {
    /// `None` of what no provider has.
    pub fn favorite(favorite: &Favorite) -> Option<Self> {
        let key = project(&favorite.source, &favorite.id)?;
        Some(Self {
            kind: Kind::Favorite,
            key,
        })
    }

    pub fn modpack(id: &str) -> Self {
        Self {
            kind: Kind::Modpack,
            key: id.to_string(),
        }
    }

    /// `None` of a mod that is from nowhere another computer could know.
    pub fn of_mod(modpack: &str, source: &ModSource, id: &str) -> Option<Self> {
        Some(Self {
            kind: Kind::Mod,
            key: format!("{modpack}/{}", project(source, id)?),
        })
    }

    /// The synced modpack that it is about, unless it is a favorite.
    pub fn modpack_id(&self) -> Option<&str> {
        match self.kind {
            Kind::Modpack => Some(&self.key),
            Kind::Mod => self.key.split_once('/').map(|(modpack, _)| modpack),
            Kind::Favorite | Kind::Other => None,
        }
    }
}

fn project(source: &ModSource, id: &str) -> Option<String> {
    let source = match source {
        ModSource::Modrinth => "modrinth",
        ModSource::CurseForge => "curseforge",
        ModSource::Quadrant => "quadrant",
        ModSource::Online => return None,
    };
    let is_id = (1..=200).contains(&id.len()) && id.bytes().all(|c| c.is_ascii_graphic());
    is_id.then(|| format!("{source}:{id}"))
}

/// One that is there. A note that says nothing isn't.
#[derive(Clone, PartialEq)]
pub enum Item {
    Favorite(Box<Favorite>),
    Note(Note),
}

impl Item {
    /// What another computer wrote, or nothing when this Quadrant can't make
    /// sense of it.
    pub fn read(key: &Key, value: &Value) -> Option<Self> {
        match key.kind {
            Kind::Favorite => {
                let favorite = Box::new(Favorite::deserialize(value).ok()?);
                let is_it = Key::favorite(&favorite).as_ref() == Some(key);
                is_it.then_some(Self::Favorite(favorite))
            }
            Kind::Modpack | Kind::Mod => {
                let note = Note::deserialize(value.get("note")?).ok()?;
                let note = note.cleaned_to_sync().ok()?;
                (!note.is_empty()).then_some(Self::Note(note))
            }
            Kind::Other => None,
        }
    }

    pub fn note(note: Note) -> Option<Self> {
        // One that is too long for the account is still compared as it is.
        let note = note.cleaned_to_sync().unwrap_or(note);
        (!note.is_empty()).then_some(Self::Note(note))
    }

    pub fn value(&self) -> Value {
        match self {
            Self::Favorite(favorite) => serde_json::to_value(favorite).unwrap_or_default(),
            Self::Note(note) => json!({ "note": note }),
        }
    }

    /// Whether it is within what an account takes, which a merged note may not
    /// be.
    pub fn fits(&self) -> bool {
        match self {
            Self::Favorite(_) => true,
            Self::Note(note) => !note.is_too_long_to_sync(),
        }
    }

    /// Both changes at once. What was written in two places stays twice.
    fn merged(before: Option<&Self>, ours: &Self, theirs: &Self) -> Self {
        match (ours, theirs) {
            (Self::Note(ours), Self::Note(theirs)) => {
                let before = match before {
                    Some(Self::Note(before)) => before.clone(),
                    _ => Note::default(),
                };
                Self::Note(merged_note(&before, ours, theirs))
            }
            (Self::Favorite(ours), Self::Favorite(theirs)) => {
                Self::Favorite(Box::new(theirs.with_what_only(ours)))
            }
            (_, theirs) => theirs.clone(),
        }
    }
}

fn merged_note(before: &Note, ours: &Note, theirs: &Note) -> Note {
    let mut note = theirs.clone();
    note.redo(before, ours);
    note.text = if ours.text == before.text || has_lines(&theirs.text, &ours.text) {
        theirs.text.clone()
    } else if theirs.text == before.text || has_lines(&ours.text, &theirs.text) {
        ours.text.clone()
    } else {
        format!("{}\n\n{}", theirs.text, ours.text)
    };
    note
}

/// Whether all of `part` is in `text` already, in lines of its own.
fn has_lines(text: &str, part: &str) -> bool {
    part.is_empty() || format!("\n{text}\n").contains(&format!("\n{part}\n"))
}

/// What an item is once everybody knows of every change: `ours` was made here
/// and `theirs` elsewhere since it was `before`, for which both can be the same
/// still. `None` is one that isn't there. Whoever changed it wins over whoever
/// deleted it.
pub fn resolve(before: Option<&Item>, ours: Option<&Item>, theirs: Option<&Item>) -> Option<Item> {
    if ours == before {
        return theirs.cloned();
    }
    if theirs == before {
        return ours.cloned();
    }
    match (ours, theirs) {
        (Some(ours), Some(theirs)) if ours == theirs => Some(ours.clone()),
        (Some(ours), Some(theirs)) => Some(Item::merged(before, ours, theirs)),
        (ours, theirs) => ours.or(theirs).cloned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str, tags: &[&str]) -> Option<Item> {
        Item::note(Note {
            text: text.into(),
            tags: tags.iter().map(ToString::to_string).collect(),
        })
    }

    fn resolved(before: &Option<Item>, ours: &Option<Item>, theirs: &Option<Item>) -> Option<Note> {
        match resolve(before.as_ref(), ours.as_ref(), theirs.as_ref()) {
            Some(Item::Note(note)) => Some(note),
            _ => None,
        }
    }

    #[test]
    fn one_change_wins_over_none_and_an_edit_over_a_deletion() {
        let [a, b] = [note("a", &[]), note("b", &["lan"])];
        for (before, ours, theirs, result) in [
            (&a, &a, &b, &b),
            (&a, &b, &a, &b),
            (&a, &None, &a, &None),
            (&a, &a, &None, &None),
            (&a, &None, &b, &b),
            (&a, &b, &None, &b),
            (&a, &None, &None, &None),
            (&None, &a, &None, &a),
            (&None, &None, &a, &a),
            (&None, &a, &a, &a),
        ] {
            let found = resolve(before.as_ref(), ours.as_ref(), theirs.as_ref());
            assert!(found == *result);
        }
    }

    #[test]
    fn two_texts_are_both_kept_and_tags_follow_each_change() {
        let before = note("Old", &["lan", "slow"]);
        let ours = note("Ours", &["slow", "quests"]);
        let theirs = note("Theirs", &["lan", "slow", "magic"]);
        let it = resolved(&before, &ours, &theirs).unwrap();
        assert_eq!(it.text, "Theirs\n\nOurs");
        assert_eq!(it.tags, ["slow", "magic", "quests"]);

        // One of them only changed the tags.
        let tagged = note("Old", &["lan"]);
        let it = resolved(&before, &tagged, &theirs).unwrap();
        assert_eq!((it.text.as_str(), it.tags.len()), ("Theirs", 2));
        let it = resolved(&before, &theirs, &tagged).unwrap();
        assert_eq!((it.text.as_str(), it.tags.len()), ("Theirs", 2));

        let it = resolved(&None, &note("1", &[]), &note("10", &[])).unwrap();
        assert_eq!(it.text, "10\n\n1");

        // Nothing is known of before, and one has the other's text already.
        let both = note("Theirs\n\nOurs", &[]);
        for (ours, theirs) in [(&ours, &both), (&both, &ours)] {
            let it = resolved(&None, ours, theirs).unwrap();
            assert_eq!(it.text, "Theirs\n\nOurs");
        }
    }

    #[test]
    fn a_merge_cuts_nothing_even_if_it_is_too_long_then() {
        let [ours, theirs] = ["a", "b"].map(|c| note(&c.repeat(2100), &[]));
        let it = resolve(None, ours.as_ref(), theirs.as_ref()).unwrap();
        assert!(!it.fits());
        let Item::Note(it) = it else { panic!() };
        assert_eq!(it.text.len(), 4202);
    }

    #[test]
    fn only_what_another_computer_can_find_has_a_key() {
        let key = |source, id| Key::of_mod("pack", &source, id).map(|key| key.key);
        assert_eq!(
            key(ModSource::Modrinth, "AANobbMI").unwrap(),
            "pack/modrinth:AANobbMI"
        );
        assert_eq!(key(ModSource::Quadrant, "ab").unwrap(), "pack/quadrant:ab");
        assert_eq!(key(ModSource::Online, "ab"), None);
        assert_eq!(key(ModSource::CurseForge, ""), None);
        assert_eq!(key(ModSource::CurseForge, "a b"), None);
    }

    #[test]
    fn what_this_quadrant_cant_read_is_no_item() {
        let key = Key::modpack("pack");
        for value in [
            json!({ "note": { "text": "a".repeat(4101) } }),
            json!({ "note": "text" }),
            json!({}),
            json!(null),
        ] {
            assert!(Item::read(&key, &value).is_none(), "{value}");
        }
        let note = json!({ "note": { "text": " a ", "color": "red" } });
        assert!(Item::read(&key, &note) == self::note("a", &[]));

        let favorite = json!({
            "source": "ModSource.modRinth", "id": "a", "name": "A", "type": "Mod",
            "added": "2026-01-01T00:00:00Z", "later": 1,
        });
        let read = |id: &str| {
            let key = Key {
                kind: Kind::Favorite,
                key: id.into(),
            };
            Item::read(&key, &favorite)
        };
        assert_eq!(read("modrinth:a").unwrap().value()["later"], 1);
        assert!(read("modrinth:b").is_none() && read("curseforge:a").is_none());
    }
}
