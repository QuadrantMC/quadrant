//! The `mod` commands about mods a modpack has: turning them on and off,
//! deciding which updates they get, writing something down about them, and
//! removing them.

use anyhow::{Result, anyhow};
use clap::{Args, Subcommand, ValueEnum};
use quadrant_core::{
    models::{LocalModpack, PrereleaseChoice},
    modpacks::{
        items::{PackItem, RulesChange, items_named},
        needs::{Lacking, RelatedMod},
    },
};
use serde::Serialize;

use crate::{
    Ctx,
    modpack::find_modpack,
    notes::{NoteArgs, TagArgs},
    output::Report,
    updates::updates,
};

#[derive(Debug, Subcommand)]
pub enum PackModCommand {
    /// Turn mods of a modpack on.
    On {
        #[command(flatten)]
        picked: Picked,
        /// Also turn on the mods they need.
        #[arg(long)]
        with_deps: bool,
    },
    /// Turn mods of a modpack off, on this computer only. The game doesn't
    /// load them, and share codes and exports leave them out.
    Off {
        #[command(flatten)]
        picked: Picked,
        /// Also turn off the mods that need them.
        #[arg(long)]
        with_dependents: bool,
    },
    /// Remove mods from a modpack.
    Remove {
        #[command(flatten)]
        picked: Picked,
        /// Also remove the mods that need them.
        #[arg(long)]
        with_dependents: bool,
    },
    /// Update mods of a modpack to their newest compatible files.
    Update(Picked),
    /// Stop offering updates of mods.
    Lock(Picked),
    /// Offer updates of mods again.
    Unlock(Picked),
    /// Decide whether betas and alphas of mods are offered as updates.
    Prereleases {
        modpack: String,
        choice: Choice,
        #[arg(required = true, value_name = "ID")]
        ids: Vec<String>,
    },
    /// Show what mods need of the modpack, and what needs them.
    Needs(Picked),
    /// Show or write the note about a mod of a modpack.
    Note {
        modpack: String,
        /// Project id (or Modrinth slug).
        id: String,
        #[command(flatten)]
        note: NoteArgs,
    },
    /// Show, add or remove the tags of a mod of a modpack.
    Tag {
        modpack: String,
        /// Project id (or Modrinth slug).
        id: String,
        #[command(flatten)]
        tags: TagArgs,
    },
}

#[derive(Debug, Args)]
pub struct Picked {
    pub modpack: String,
    /// Project ids (or Modrinth slugs), or names of files the modpack
    /// doesn't track, as `uploads unknown` lists them.
    #[arg(required = true, value_name = "ID")]
    pub ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Choice {
    /// As the setting modPrereleases says.
    Default,
    Always,
    Never,
}

pub async fn run(command: PackModCommand, ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    match command {
        PackModCommand::On { picked, with_deps } => {
            let (modpack, mut items) = picked.find(ctx).await?;
            let Lacking { off, missing } = host.mod_needs(&modpack.name).await?.lacking(&items);
            for needed in &off {
                if !with_deps {
                    ctx.out.note(format!(
                        "{} is off and needed by {}; pass --with-deps to turn it on too.",
                        needed.name,
                        needed.because_of.join(", ")
                    ));
                }
            }
            for needed in &missing {
                ctx.out.note(format!(
                    "{} is needed by {} and isn't in {}.",
                    needed.id,
                    needed.needed_by.join(", "),
                    modpack.name
                ));
            }
            if with_deps {
                items.extend(off.into_iter().map(|needed| needed.item));
            }
            let names = names(&modpack, &items);
            host.switch_mods(&modpack.name, items, true).await?;
            Ok(Report::message(format!(
                "Turned on {names} in {}.",
                modpack.name
            )))
        }
        PackModCommand::Off {
            picked,
            with_dependents,
        } => {
            let (modpack, items) = picked.find_with_dependents(ctx, with_dependents).await?;
            let names = names(&modpack, &items);
            host.switch_mods(&modpack.name, items, false).await?;
            Ok(Report::message(format!(
                "Turned off {names} in {}.",
                modpack.name
            )))
        }
        PackModCommand::Remove {
            picked,
            with_dependents,
        } => {
            let (modpack, items) = picked.find_with_dependents(ctx, with_dependents).await?;
            let names = names(&modpack, &items);
            host.delete_mods(&modpack.name, items).await?;
            Ok(Report::message(format!(
                "Removed {names} from {}.",
                modpack.name
            )))
        }
        PackModCommand::Update(picked) => {
            let (modpack, items) = picked.find(ctx).await?;
            updates(ctx, &modpack, Some(&items), true).await
        }
        PackModCommand::Lock(picked) => {
            let change = RulesChange {
                locked: Some(true),
                prereleases: None,
            };
            let changed = change_rules(ctx, &picked, change).await?;
            Ok(Report::message(format!("Locked {changed}.")))
        }
        PackModCommand::Unlock(picked) => {
            let change = RulesChange {
                locked: Some(false),
                prereleases: None,
            };
            let changed = change_rules(ctx, &picked, change).await?;
            Ok(Report::message(format!("Unlocked {changed}.")))
        }
        PackModCommand::Prereleases {
            modpack,
            choice,
            ids,
        } => {
            let (choice, says) = match choice {
                Choice::Default => (PrereleaseChoice::AsInSettings, "as the settings say"),
                Choice::Always => (PrereleaseChoice::Always, "always"),
                Choice::Never => (PrereleaseChoice::Never, "never"),
            };
            let change = RulesChange {
                locked: None,
                prereleases: Some(choice),
            };
            let changed = change_rules(ctx, &Picked { modpack, ids }, change).await?;
            Ok(Report::message(format!(
                "Prereleases of {changed} are offered {says}."
            )))
        }
        PackModCommand::Note { modpack, id, note } => {
            let ids = vec![id];
            let (modpack, items) = Picked { modpack, ids }.find(ctx).await?;
            note.run(ctx, &modpack, Some(&items))
        }
        PackModCommand::Tag { modpack, id, tags } => {
            let ids = vec![id];
            let (modpack, items) = Picked { modpack, ids }.find(ctx).await?;
            tags.run(ctx, &modpack, Some(&items))
        }
        PackModCommand::Needs(picked) => {
            let (modpack, items) = picked.find(ctx).await?;
            let needs = host.mod_needs(&modpack.name).await?;
            let needs = Needs {
                needed_by: needs.needing(&items),
                lacking: needs.lacking(&items),
            };
            Report::new(&needs, describe_needs)
        }
    }
}

impl Picked {
    async fn find(&self, ctx: &Ctx) -> Result<(LocalModpack, Vec<PackItem>)> {
        let modpack = find_modpack(&ctx.host, &self.modpack).await?;
        let mut items: Vec<PackItem> = Vec::new();
        for id in &self.ids {
            let mut named = items_named(&modpack.mods, id);
            if named.is_empty() {
                return Err(anyhow!("{} has no mod with id {id}", modpack.name));
            }
            named.retain(|item| !items.contains(item));
            items.extend(named);
        }
        Ok((modpack, items))
    }

    /// [`Self::find`] for what is about to go. Adds the mods that don't work
    /// without it, or says which those are.
    async fn find_with_dependents(
        &self,
        ctx: &Ctx,
        with_dependents: bool,
    ) -> Result<(LocalModpack, Vec<PackItem>)> {
        let (modpack, mut items) = self.find(ctx).await?;
        let needing = ctx.host.mod_needs(&modpack.name).await?.needing(&items);
        if with_dependents {
            items.extend(needing.into_iter().map(|dependent| dependent.item));
        } else {
            for dependent in needing {
                ctx.out.note(format!(
                    "{} needs {}; pass --with-dependents to include it.",
                    dependent.name,
                    dependent.because_of.join(", ")
                ));
            }
        }
        Ok((modpack, items))
    }
}

/// Changes the rules of the picked mods and names them.
async fn change_rules(ctx: &Ctx, picked: &Picked, change: RulesChange) -> Result<String> {
    let (modpack, items) = picked.find(ctx).await?;
    ctx.host.set_mod_rules(&modpack.name, &items, change)?;
    Ok(format!("{} in {}", names(&modpack, &items), modpack.name))
}

pub fn names(modpack: &LocalModpack, items: &[PackItem]) -> String {
    let name = |item: &PackItem| match item {
        PackItem::File(name) => name.clone(),
        item => {
            let mut mods = modpack.mods.iter();
            let entry = mods.find(|entry| PackItem::of(entry) == *item);
            entry.map_or_else(String::new, |entry| entry.display_name().to_string())
        }
    };
    items.iter().map(name).collect::<Vec<_>>().join(", ")
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Needs {
    needed_by: Vec<RelatedMod>,
    #[serde(flatten)]
    lacking: Lacking,
}

fn describe_needs(needs: &Needs) -> String {
    let lines = [
        needs
            .needed_by
            .iter()
            .map(|it| format!("{} needs {}.", it.name, it.because_of.join(", ")))
            .collect::<Vec<_>>(),
        needs
            .lacking
            .off
            .iter()
            .map(|it| format!("{} is off. {} needs it.", it.name, it.because_of.join(", ")))
            .collect(),
        needs
            .lacking
            .missing
            .iter()
            .map(|it| {
                format!(
                    "{} is missing. {} needs it.",
                    it.id,
                    it.needed_by.join(", ")
                )
            })
            .collect(),
    ]
    .concat();
    if lines.is_empty() {
        return "Nothing needs them, and they have what they need.".to_string();
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::{InstalledMod, ModLoader, ModSource};

    use super::*;
    use crate::{
        modpack::{self, ModpackCommand},
        mods::{self, ModCommand},
    };

    /// A pack with two links and a jar it doesn't track.
    async fn pack(ctx: &Ctx) -> std::path::PathBuf {
        let host = &ctx.host;
        host.create_modpack("Pack".to_string(), "1.21.1".to_string(), ModLoader::Fabric)
            .await
            .unwrap();
        let folder = host.get_modpacks_folder().unwrap().join("Pack");
        for id in ["one", "two"] {
            let link = format!("https://files.example.com/{id}.jar");
            let entry = InstalledMod::minimal(id.to_string(), ModSource::Online, link);
            host.register_mod(entry, "Pack".to_string()).await.unwrap();
        }
        for name in ["one.jar", "two.jar", "mine.jar"] {
            std::fs::write(folder.join(name), name).unwrap();
        }
        folder
    }

    fn picked(ids: &[&str]) -> Picked {
        Picked {
            modpack: "Pack".to_string(),
            ids: ids.iter().map(ToString::to_string).collect(),
        }
    }

    async fn says(command: PackModCommand, ctx: &Ctx) -> Result<String> {
        let report = mods::run(ModCommand::InPack(command), ctx).await?;
        Ok(report.rendered(false)?.unwrap_or_default())
    }

    #[tokio::test]
    async fn mods_are_turned_off_locked_and_removed_by_id_and_by_file_name() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let folder = pack(&ctx).await;

        let off = |ids: &[&str]| PackModCommand::Off {
            picked: picked(ids),
            with_dependents: false,
        };
        let text = says(off(&["one", "mine.jar"]), &ctx).await.unwrap();
        assert_eq!(text, "Turned off one, mine.jar in Pack.");
        assert!(folder.join("one.jar.disabled").is_file());
        assert!(folder.join("mine.jar.disabled").is_file());
        assert!(says(off(&["three"]), &ctx).await.is_err());

        says(PackModCommand::Lock(picked(&["one"])), &ctx)
            .await
            .unwrap();
        let prereleases = PackModCommand::Prereleases {
            modpack: "Pack".to_string(),
            choice: Choice::Always,
            ids: vec!["two".to_string()],
        };
        says(prereleases, &ctx).await.unwrap();
        let show = ModpackCommand::Show {
            name: "Pack".to_string(),
            no_details: true,
        };
        let shown = modpack::run(show, &ctx).await.unwrap();
        assert_eq!(
            shown.rendered(false).unwrap().unwrap(),
            "Pack  1.21.1  Fabric  untracked files\n2 mods, 1 off\n\n\
             one  one  online  one.jar  off, locked\n\
             two  two  online  two.jar  prereleases always"
        );

        let on = PackModCommand::On {
            picked: picked(&["mine.jar"]),
            with_deps: false,
        };
        says(on, &ctx).await.unwrap();
        assert!(folder.join("mine.jar").is_file());

        let remove = PackModCommand::Remove {
            picked: picked(&["one", "two"]),
            with_dependents: false,
        };
        let text = says(remove, &ctx).await.unwrap();
        assert_eq!(text, "Removed one, two from Pack.");
        assert!(!folder.join("one.jar.disabled").exists());
        assert!(
            find_modpack(&ctx.host, "Pack")
                .await
                .unwrap()
                .mods
                .is_empty()
        );
    }

    #[test]
    fn needs_are_told_in_sentences() {
        let related = |name: &str, because: &str| RelatedMod {
            item: PackItem::File(name.to_string()),
            name: name.to_string(),
            because_of: vec![because.to_string()],
        };
        let mut needs = Needs {
            needed_by: vec![related("Iris", "Sodium")],
            lacking: Lacking {
                off: vec![related("Fabric API", "Sodium")],
                missing: Vec::new(),
            },
        };
        assert_eq!(
            describe_needs(&needs),
            "Iris needs Sodium.\nFabric API is off. Sodium needs it."
        );
        needs.needed_by.clear();
        needs.lacking.off.clear();
        assert_eq!(
            describe_needs(&needs),
            "Nothing needs them, and they have what they need."
        );
    }
}
