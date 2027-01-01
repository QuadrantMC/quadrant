//! The notes and tags of modpacks and of the mods in them, which stay on this
//! computer.

use std::cell::{Cell, RefCell};

use anyhow::Result;
use clap::Args;
use quadrant_core::{
    models::{LocalModpack, Note},
    modpacks::items::PackItem,
};

use crate::{Ctx, output::Report, pack_mods::names};

#[derive(Debug, Args)]
pub struct NoteArgs {
    /// Up to 2000 characters, in place of what was there [default: show it]
    text: Option<String>,
    /// Delete the note. The tags stay.
    #[arg(long, conflicts_with = "text")]
    clear: bool,
}

#[derive(Debug, Args)]
pub struct TagArgs {
    /// Up to 10 tags of up to 30 characters [default: show them]
    tags: Vec<String>,
    /// Remove these tags instead of adding them.
    #[arg(long, requires = "tags")]
    remove: bool,
}

impl NoteArgs {
    /// About the modpack, or about the mods `items` in it, which are one unless
    /// it has the mod from both providers.
    pub fn run(
        self,
        ctx: &Ctx,
        modpack: &LocalModpack,
        items: Option<&[PackItem]>,
    ) -> Result<Report> {
        let Some(text) = self.text.or(self.clear.then(String::new)) else {
            return show(modpack, items);
        };
        change(ctx, modpack, items, |note| note.text.clone_from(&text))
    }
}

impl TagArgs {
    /// See [`NoteArgs::run`].
    pub fn run(
        self,
        ctx: &Ctx,
        modpack: &LocalModpack,
        items: Option<&[PackItem]>,
    ) -> Result<Report> {
        if self.tags.is_empty() {
            return show(modpack, items);
        }
        change(ctx, modpack, items, |note| match self.remove {
            true => note.remove_tags(&self.tags),
            false => note.add_tags(&self.tags),
        })
    }
}

fn show(modpack: &LocalModpack, items: Option<&[PackItem]>) -> Result<Report> {
    let note = match items {
        None => Some(&modpack.notes.pack),
        Some(items) => {
            let mut mods = modpack.mods.iter();
            let entry = mods.find(|entry| items.contains(&PackItem::of(entry)));
            entry.and_then(|entry| modpack.notes.of(entry))
        }
    };
    report(note.unwrap_or(&Note::default()))
}

fn change(
    ctx: &Ctx,
    modpack: &LocalModpack,
    items: Option<&[PackItem]>,
    change: impl Fn(&mut Note),
) -> Result<Report> {
    let has_changed = Cell::new(false);
    let apply = |item: Option<&PackItem>| -> Result<Note> {
        let before = RefCell::new(Note::default());
        let note = ctx.host.change_note(&modpack.name, item, |note| {
            before.replace(note.clone());
            change(note);
        })?;
        has_changed.set(has_changed.get() || note != before.into_inner());
        Ok(note)
    };
    let note = match items {
        None => apply(None)?,
        Some(items) => {
            let mut note = Note::default();
            for item in items {
                note = apply(Some(item))?;
            }
            note
        }
    };
    let of = match items {
        None => modpack.name.clone(),
        Some(items) => format!("{} in {}", names(modpack, items), modpack.name),
    };
    ctx.out.note(match has_changed.get() {
        true => format!("Saved for {of}."),
        false => format!("Nothing changed for {of}."),
    });
    report(&note)
}

fn report(note: &Note) -> Result<Report> {
    Report::new(note, |note| match note.is_empty() {
        true => "No note and no tags.".to_string(),
        false => describe_note(note),
    })
}

pub fn describe_note(note: &Note) -> String {
    let tags: Vec<_> = note.tags.iter().map(|tag| format!("#{tag}")).collect();
    let parts = [note.text.clone(), tags.join(", ")];
    let parts: Vec<_> = parts.into_iter().filter(|it| !it.is_empty()).collect();
    parts.join("\n")
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;
    use quadrant_core::models::{InstalledMod, ModLoader, ModSource};

    use super::*;
    use crate::{Cli, dispatch};

    #[tokio::test]
    async fn notes_and_tags_are_written_found_and_taken_away() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let created = ctx
            .host
            .create_modpack("Pack".into(), "1.21.1".into(), ModLoader::Fabric);
        created.await.unwrap();
        let entry = InstalledMod {
            name: "Sodium".into(),
            slug: "sodium".into(),
            ..InstalledMod::minimal(
                "AANobbMI".into(),
                ModSource::Modrinth,
                "https://cdn.modrinth.com/sodium.jar".into(),
            )
        };
        ctx.host.register_mod(entry, "Pack".into()).await.unwrap();
        let run = async |words: &[&str]| {
            let words = ["quadrantmc"].iter().chain(words);
            let command = Cli::try_parse_from(words)?.command;
            anyhow::Ok(
                dispatch(command, &ctx)
                    .await?
                    .rendered(false)?
                    .unwrap_or_default(),
            )
        };

        let empty = run(&["modpack", "note", "Pack"]).await.unwrap();
        assert_eq!(empty, "No note and no tags.");
        run(&["modpack", "note", "Pack", "For Friday\nevenings"])
            .await
            .unwrap();
        let tagged = run(&["modpack", "tag", "Pack", "friends", "slow pc"]).await;
        assert_eq!(tagged.unwrap(), "For Friday\nevenings\n#friends, #slow pc");
        let less = run(&["modpack", "tag", "Pack", "--remove", "Friends"]).await;
        assert_eq!(less.unwrap(), "For Friday\nevenings\n#slow pc");
        run(&["modpack", "tag", "Pack", "a", "b", "c"])
            .await
            .unwrap();
        let split = run(&["modpack", "tag", "Pack", "--remove", "a, B", "c"]).await;
        assert_eq!(split.unwrap(), "For Friday\nevenings\n#slow pc");
        for (query, is_found) in [("#Slow PC", true), ("#slow", false), ("#friday", false)] {
            let found = run(&["modpack", "list", "--query", query]).await;
            assert_eq!(found.unwrap().contains("Pack"), is_found, "{query}");
        }
        let found = run(&["modpack", "list", "--query", "friday"])
            .await
            .unwrap();
        assert!(found.contains("Pack"));
        run(&["modpack", "note", "Pack", "--clear"]).await.unwrap();
        let left = run(&["modpack", "note", "Pack"]).await.unwrap();
        assert_eq!(left, "#slow pc");

        run(&["mod", "note", "Pack", "sodium", "Runs better"])
            .await
            .unwrap();
        run(&["mod", "tag", "Pack", "AANobbMI", "speed"])
            .await
            .unwrap();
        let shown = run(&["modpack", "show", "Pack", "--no-details"]).await;
        assert!(shown.unwrap().contains("has a note, #speed"));

        let long = "a".repeat(2001);
        assert!(run(&["modpack", "note", "Pack", &long]).await.is_err());
        for wrong in [
            &["modpack", "note", "Pack", "text", "--clear"][..],
            &["modpack", "tag", "Pack", "--remove"],
            &["mod", "note", "Pack"],
        ] {
            assert!(run(wrong).await.is_err(), "{wrong:?}");
        }
    }
}
