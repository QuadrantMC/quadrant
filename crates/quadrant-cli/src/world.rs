//! The worlds of an instance.

use std::path::PathBuf;

use anyhow::{Result, bail};
use clap::Subcommand;
use quadrant_core::{
    launcher::worlds::{Difficulty, GameMode, World, backups::Backup, fit::WorldFit},
    recently_deleted::DAYS_KEPT,
};
use quadrant_host::launcher::Launcher;

use crate::{
    Ctx,
    content::format_size,
    deleted::way_back,
    instance::find,
    look::table,
    output::{Report, confirm, date},
};

#[derive(Debug, Subcommand)]
pub enum WorldCommand {
    /// List the worlds of an instance, the ones played last first.
    List { instance: String },
    /// Print what a world was made from.
    Seed {
        instance: String,
        /// The folder of the world, or its name.
        world: String,
    },
    /// Change what a world is called. Its folder stays.
    Rename {
        instance: String,
        world: String,
        name: String,
    },
    /// Copy a world, into the same or another instance.
    Copy {
        instance: String,
        world: String,
        /// Copy it into this instance.
        #[arg(long, value_name = "INSTANCE")]
        to: Option<String>,
        /// What to call the copy [default: the same]
        #[arg(long)]
        name: Option<String>,
        /// Copy it even if the other instance has an older Minecraft or lacks
        /// mods.
        #[arg(long, short)]
        yes: bool,
    },
    /// Pack a world into a zip among the backups of its instance.
    Backup { instance: String, world: String },
    /// List the backups of an instance's worlds, those of deleted ones too, the
    /// newest first.
    Backups {
        instance: String,
        /// Only those of this world, by its folder or its name.
        world: Option<String>,
    },
    /// Bring a world back from a backup, as a new world next to the others.
    Restore {
        instance: String,
        /// The backup, as `world backups` lists it.
        backup: String,
        /// Put it where the world was. What is there now moves to what was
        /// recently deleted.
        #[arg(long)]
        in_place: bool,
        /// What to call the new world [default: the same]
        #[arg(long, conflicts_with = "in_place")]
        name: Option<String>,
        /// Don't ask before another world makes room.
        #[arg(long, short)]
        yes: bool,
    },
    /// Bring the worlds of a zip or a folder into an instance.
    Import { instance: String, path: PathBuf },
    /// Delete a world. It can be put back for 30 days.
    Delete {
        instance: String,
        world: String,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
}

pub async fn run(command: WorldCommand, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    match command {
        WorldCommand::List { instance } => {
            let id = find(launcher, &instance)?;
            let worlds = launcher.describe_worlds(&id).await?;
            Report::new(&worlds, |worlds| list(worlds))
        }
        WorldCommand::Seed { instance, world } => {
            let id = find(launcher, &instance)?;
            let world = find_world(launcher, &id, &world).await?;
            let seed = launcher.world_seed(&id, &world).await?;
            Report::new(&seed, |seed| match seed {
                Some(seed) => seed.to_string(),
                None => format!("{world} doesn't say."),
            })
        }
        WorldCommand::Rename {
            instance,
            world,
            name,
        } => {
            let id = find(launcher, &instance)?;
            let world = find_world(launcher, &id, &world).await?;
            launcher.rename_world(&id, &world, &name).await?;
            Ok(Report::message(format!("{world} is called {name} now.")))
        }
        WorldCommand::Copy {
            instance,
            world,
            to,
            name,
            yes,
        } => {
            let id = find(launcher, &instance)?;
            let world = find_world(launcher, &id, &world).await?;
            let to = to.map(|to| find(launcher, &to)).transpose()?;
            let to = to.unwrap_or_else(|| id.clone());
            if to != id {
                let losses = losses(&launcher.world_fit(&id, &world, &to).await?, &to);
                if !losses.is_empty() {
                    confirm(&format!("{} Copy {world} there?", losses.join(" ")), yes)?;
                }
            }
            let copy = launcher.copy_world(&id, &world, &to, name.as_deref());
            let copy = copy.await?;
            Report::new(&copy, |copy| format!("Copied {world} to {copy} of {to}."))
        }
        WorldCommand::Backup { instance, world } => {
            let id = find(launcher, &instance)?;
            let world = find_world(launcher, &id, &world).await?;
            let backup = launcher.back_up_world(&id, &world).await?;
            Report::new(&backup, |backup| {
                format!("Backed {world} up to {}.", backup.display())
            })
        }
        WorldCommand::Backups { instance, world } => {
            let id = find(launcher, &instance)?;
            let mut backups = launcher.world_backups(&id, None).await?;
            if let Some(world) = world {
                let is_named = |backup: &Backup| {
                    backup.world == world || backup.name.eq_ignore_ascii_case(&world)
                };
                backups.retain(is_named);
            }
            Report::new(&backups, |backups| list_backups(backups))
        }
        WorldCommand::Restore {
            instance,
            backup,
            in_place: false,
            name,
            ..
        } => {
            let id = find(launcher, &instance)?;
            let world = launcher.restore_world_as_new(&id, &backup, name.as_deref());
            let world = world.await?;
            Report::new(&world, |world| {
                format!("{backup} is the world {world} now.")
            })
        }
        WorldCommand::Restore {
            instance,
            backup,
            yes,
            ..
        } => {
            let id = find(launcher, &instance)?;
            let question = format!(
                "Put the world of {backup} back? The one that is there now can be restored for {DAYS_KEPT} days."
            );
            confirm(&question, yes)?;
            let back = launcher.restore_world(&id, &backup).await?;
            Report::new(&back, |back| {
                let replaced = back.replaced.as_ref().map(|replaced| {
                    format!(
                        " What was there until now is deleted: {}",
                        way_back(replaced)
                    )
                });
                format!(
                    "{} is as it was in {backup}.{}",
                    back.folder,
                    replaced.unwrap_or_default()
                )
            })
        }
        WorldCommand::Import { instance, path } => {
            let id = find(launcher, &instance)?;
            let worlds = launcher.import_worlds(&id, path).await?;
            Report::new(&worlds, |worlds| format!("Imported {}.", worlds.join(", ")))
        }
        WorldCommand::Delete {
            instance,
            world,
            yes,
        } => {
            let id = find(launcher, &instance)?;
            let world = find_world(launcher, &id, &world).await?;
            confirm(&format!("Delete the world {world} of {id}?"), yes)?;
            let deleted = launcher.delete_world(&id, &world).await?;
            Report::new(&deleted, |deleted| {
                format!("Deleted {world}. {}", way_back(deleted))
            })
        }
    }
}

/// The folder of the world that `named` is the folder or the name of.
pub async fn find_world(launcher: &Launcher, id: &str, named: &str) -> Result<String> {
    if launcher.worlds(id)?.iter().any(|world| world == named) {
        return Ok(named.to_string());
    }
    let worlds = launcher.describe_worlds(id).await?;
    let mut worlds = worlds
        .into_iter()
        .filter(|world| world.name.eq_ignore_ascii_case(named));
    match (worlds.next(), worlds.next()) {
        (Some(world), None) => Ok(world.folder),
        (Some(world), Some(other)) => bail!(
            "{named:?} is the name of {} and {}; use one of these folders",
            world.folder,
            other.folder
        ),
        (None, _) => bail!("{id} has no world {named:?}; see `quadrantmc world list {id}`"),
    }
}

fn losses(fit: &WorldFit, to: &str) -> Vec<String> {
    let mut losses = Vec::new();
    if let Some(version) = &fit.newer_world {
        losses.push(format!(
            "The world is from Minecraft {version}, and {to} has an older one, which most likely can't open it."
        ));
    }
    if let Some(version) = &fit.older_world {
        losses.push(format!(
            "The world is from Minecraft {version}. The newer one of {to} changes the copy, which can't go back then."
        ));
    }
    if !fit.missing_mods.is_empty() {
        losses.push(format!(
            "{to} doesn't have these mods, and what they put into the world gets lost: {}.",
            fit.missing_mods.join(", ")
        ));
    }
    losses
}

fn list(worlds: &[World]) -> String {
    if worlds.is_empty() {
        return "No worlds yet.".to_string();
    }
    let rows: Vec<_> = worlds
        .iter()
        .map(|world| {
            let unknown = || "?".to_string();
            [
                world.folder.clone(),
                world.name.clone(),
                world.version.clone().unwrap_or_else(unknown),
                mode(world),
                format_size(world.size),
                world.last_played.map_or_else(unknown, date),
            ]
        })
        .collect();
    table(
        ["Folder", "Name", "Minecraft", "Mode", "Size", "Last played"],
        &rows,
    )
}

fn list_backups(backups: &[Backup]) -> String {
    if backups.is_empty() {
        return "No backups yet.".to_string();
    }
    let rows: Vec<_> = backups
        .iter()
        .map(|backup| {
            [
                backup.file.clone(),
                backup.world.clone(),
                backup.name.clone(),
                backup.version.clone().unwrap_or_else(|| "?".to_string()),
                format_size(backup.size),
                date(backup.made),
                match backup.is_automatic {
                    true => "automatic".to_string(),
                    false => String::new(),
                },
            ]
        })
        .collect();
    table(
        [
            "Backup",
            "World",
            "Name",
            "Minecraft",
            "Size",
            "Made",
            "Kind",
        ],
        &rows,
    )
}

fn mode(world: &World) -> String {
    if !world.is_readable {
        return "damaged".to_string();
    }
    let mode = world.mode.map_or("?", |mode| match mode {
        GameMode::Survival if world.hardcore => "hardcore",
        GameMode::Survival => "survival",
        GameMode::Creative => "creative",
        GameMode::Adventure => "adventure",
        GameMode::Spectator => "spectator",
    });
    let difficulty = world.difficulty.map(|difficulty| match difficulty {
        Difficulty::Peaceful => "peaceful",
        Difficulty::Easy => "easy",
        Difficulty::Normal => "normal",
        Difficulty::Hard => "hard",
    });
    match difficulty {
        Some(difficulty) if !world.hardcore => format!("{mode}, {difficulty}"),
        _ => mode.to_string(),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use quadrant_core::launcher::{instance::NewInstance, options::InstanceOptions};

    /// An instance with the world `Home` in the folder `World`.
    pub fn instance(ctx: &Ctx, name: &str, minecraft: &str) {
        let launcher = ctx.host.launcher();
        let instance = launcher.create(NewInstance {
            name: name.to_string(),
            minecraft_version: minecraft.to_string(),
            loader: None,
            options: InstanceOptions::default(),
        });
        let game = launcher.game_folder(instance.unwrap().id()).unwrap();
        let world = game.join("saves/World");
        std::fs::create_dir_all(&world).unwrap();
        // A `Data` with a `LevelName`, and a `Version` with a `Name`.
        let level = b"\x0a\0\0\x0a\0\x04Data\x08\0\x09LevelName\0\x04Home\
                      \x0a\0\x07Version\x08\0\x04Name\0\x061.20.1\0\0\0";
        std::fs::write(world.join("level.dat"), level).unwrap();
    }

    #[tokio::test]
    async fn a_world_is_copied_after_a_warning_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        instance(&ctx, "Old", "1.16.5");
        instance(&ctx, "Isles", "1.20.1");
        let text = async |command| {
            let report = run(command, &ctx).await?;
            Ok::<_, anyhow::Error>(report.rendered(false)?.unwrap_or_default())
        };
        let isles = || "Isles".to_string();
        let copy = |to: Option<&str>, yes| WorldCommand::Copy {
            instance: isles(),
            world: "home".to_string(),
            to: to.map(str::to_string),
            name: Some("Away".to_string()),
            yes,
        };

        let warning = text(copy(Some("Old"), false)).await.unwrap_err();
        assert!(warning.to_string().contains("older one"), "{warning}");
        let copied = text(copy(Some("Old"), true)).await.unwrap();
        assert!(copied.contains("Away of Old"), "{copied}");
        text(copy(None, false)).await.unwrap();
        let delete = WorldCommand::Delete {
            instance: isles(),
            world: "Away".to_string(),
            yes: true,
        };
        let deleted = text(delete).await.unwrap();
        assert!(deleted.contains("deleted restore"), "{deleted}");
        let list = text(WorldCommand::List { instance: isles() })
            .await
            .unwrap();
        assert!(list.contains("1.20.1") && !list.contains("Away"), "{list}");
    }

    #[tokio::test]
    async fn a_world_comes_back_from_a_backup() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        instance(&ctx, "Isles", "1.20.1");
        let run = async |command| {
            let report = run(command, &ctx).await?;
            Ok::<_, anyhow::Error>((report.rendered(true)?.unwrap(), report.rendered(false)?))
        };
        let isles = || "Isles".to_string();
        let backups = |world: Option<&str>| WorldCommand::Backups {
            instance: isles(),
            world: world.map(str::to_string),
        };
        let (_, none) = run(backups(None)).await.unwrap();
        assert_eq!(none.unwrap(), "No backups yet.");
        let backup = WorldCommand::Backup {
            instance: isles(),
            world: "home".to_string(),
        };
        run(backup).await.unwrap();
        let (json, shown) = run(backups(Some("home"))).await.unwrap();
        let listed: Vec<serde_json::Value> = serde_json::from_str(&json).unwrap();
        let file = listed[0]["file"].as_str().unwrap();
        assert!(shown.unwrap().starts_with(file));
        assert_eq!(listed[0]["isAutomatic"], false);
        assert_eq!(run(backups(Some("no"))).await.unwrap().0, "[]");

        let restore = |in_place, yes| WorldCommand::Restore {
            instance: isles(),
            backup: file.to_string(),
            in_place,
            name: None,
            yes,
        };
        let refused = run(restore(true, false)).await.unwrap_err();
        assert!(refused.to_string().contains("--yes"), "{refused}");
        let (_, back) = run(restore(true, true)).await.unwrap();
        assert!(back.unwrap().contains("deleted restore"));
        run(restore(false, false)).await.unwrap();
        let id = find(ctx.host.launcher(), "Isles").unwrap();
        assert_eq!(ctx.host.launcher().worlds(&id).unwrap().len(), 2);
    }
}
