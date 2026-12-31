//! The data packs of a world.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Args, Subcommand};
use quadrant_core::{
    content::ContentFile, install::ProjectRef, loose::LooseFile, models::ModSource,
};
use quadrant_host::launcher::Launcher;

use crate::{
    Ctx, args,
    deleted::ways_back,
    instance::find,
    loose::{self, RuleArgs},
    output::{Report, confirm, table},
    world::find_world,
};

#[derive(Debug, Args)]
pub struct WorldRef {
    pub instance: String,
    /// The folder of the world, or its name.
    pub world: String,
}

#[derive(Debug, Subcommand)]
pub enum DataPackCommand {
    /// List the data packs of a world.
    List {
        #[command(flatten)]
        world: WorldRef,
    },
    /// Turn data packs on.
    On {
        #[command(flatten)]
        world: WorldRef,
        #[arg(required = true)]
        files: Vec<String>,
    },
    /// Turn data packs off without deleting them.
    Off {
        #[command(flatten)]
        world: WorldRef,
        #[arg(required = true)]
        files: Vec<String>,
    },
    /// Copy a data pack from this computer into a world.
    Add {
        #[command(flatten)]
        world: WorldRef,
        file: PathBuf,
    },
    /// Download a data pack into a world.
    Install {
        #[command(flatten)]
        world: WorldRef,
        /// Project id (or Modrinth slug).
        id: String,
        /// curseforge (cf) or modrinth (mr)
        #[arg(long, value_parser = args::source)]
        source: ModSource,
        /// A certain file [default: the newest for the instance's Minecraft
        /// version]
        #[arg(long, value_name = "ID")]
        file: Option<String>,
    },
    /// Show what the data packs are and which have an update.
    Updates {
        #[command(flatten)]
        world: WorldRef,
    },
    /// Update data packs.
    Update {
        #[command(flatten)]
        world: WorldRef,
        /// Only these [default: all of them]
        files: Vec<String>,
    },
    /// Decide which updates a data pack gets.
    Rules {
        #[command(flatten)]
        world: WorldRef,
        file: String,
        #[command(flatten)]
        rules: RuleArgs,
    },
    /// Delete data packs. They can be put back for 30 days.
    Delete {
        #[command(flatten)]
        world: WorldRef,
        #[arg(required = true)]
        files: Vec<String>,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
}

pub async fn run(command: DataPackCommand, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    match command {
        DataPackCommand::List { world } => {
            let (id, world) = world.find(launcher).await?;
            let packs = launcher.data_packs(&id, &world).await?;
            Report::new(&packs, |packs| list(packs))
        }
        DataPackCommand::On { world, files } => switch(launcher, world, files, true).await,
        DataPackCommand::Off { world, files } => switch(launcher, world, files, false).await,
        DataPackCommand::Add { world, file } => {
            let (id, world) = world.find(launcher).await?;
            let name = launcher.add_data_pack(&id, &world, file).await?;
            Report::new(&name, |name| format!("{world} has {name} now."))
        }
        DataPackCommand::Install {
            world,
            id: project,
            source,
            file,
        } => {
            let (id, world) = world.find(launcher).await?;
            let project = ProjectRef {
                provider: source.provider()?,
                id: project,
            };
            let _progress = ctx.out.track_progress(&ctx.host);
            let name = launcher
                .install_data_pack(&id, &world, &project, file.as_deref())
                .await?;
            Report::new(&name, |name| format!("{world} has {name} now."))
        }
        DataPackCommand::Updates { world } => {
            let (id, world) = world.find(launcher).await?;
            let files = names(launcher, &id, &world).await?;
            let found = launcher.check_data_packs(&id, &world, files).await?;
            loose::report(&found, ctx)
        }
        DataPackCommand::Update { world, mut files } => {
            let (id, world) = world.find(launcher).await?;
            if files.is_empty() {
                files = names(launcher, &id, &world).await?;
            }
            let found = launcher.check_data_packs(&id, &world, files).await?;
            let _progress = ctx.out.track_progress(&ctx.host);
            let update =
                async |file: &LooseFile| launcher.update_data_pack(&id, &world, file).await;
            loose::update(&found, ctx, update).await
        }
        DataPackCommand::Rules { world, file, rules } => {
            let (id, world) = world.find(launcher).await?;
            let found = launcher.check_data_packs(&id, &world, vec![file]).await?;
            let file = loose::only(found)?;
            let (project, rules) = rules.decide(&file)?;
            launcher.set_data_pack_rules(&id, &world, project, rules)?;
            Report::new(&rules, |rules| {
                loose::describe_rules(&file.file_name, *rules)
            })
        }
        DataPackCommand::Delete { world, files, yes } => {
            let (id, world) = world.find(launcher).await?;
            confirm(&format!("Delete {} of {world}?", files.join(", ")), yes)?;
            let deleted = launcher.delete_data_packs(&id, &world, files).await?;
            Report::new(&deleted, |deleted| match deleted.len() {
                0 => "No such data packs.".to_string(),
                1 => format!("Deleted 1 data pack. {}", ways_back()),
                count => format!("Deleted {count} data packs. {}", ways_back()),
            })
        }
    }
}

impl WorldRef {
    /// The id of the instance and the folder of the world.
    async fn find(&self, launcher: &Launcher) -> Result<(String, String)> {
        let id = find(launcher, &self.instance)?;
        let world = find_world(launcher, &id, &self.world).await?;
        Ok((id, world))
    }
}

async fn names(launcher: &Launcher, id: &str, world: &str) -> Result<Vec<String>> {
    let packs = launcher.data_packs(id, world).await?.into_iter();
    Ok(packs.map(|pack| pack.file_name).collect())
}

async fn switch(
    launcher: &Launcher,
    world: WorldRef,
    files: Vec<String>,
    on: bool,
) -> Result<Report> {
    let (id, world) = world.find(launcher).await?;
    let named = files.join(", ");
    launcher.switch_data_packs(&id, &world, files, on).await?;
    let state = if on { "on" } else { "off" };
    Ok(Report::message(format!("Turned {named} {state}.")))
}

fn list(packs: &[ContentFile]) -> String {
    if packs.is_empty() {
        return "No data packs yet.".to_string();
    }
    let rows: Vec<_> = packs
        .iter()
        .map(|pack| {
            let state = if pack.is_on { "on" } else { "off" };
            [pack.file_name.clone(), state.to_string()]
        })
        .collect();
    table(&rows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn data_packs_are_found_by_the_name_of_their_world() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        crate::world::tests::instance(&ctx, "Isles", "1.20.1");
        let game = ctx.host.launcher().game_folder("Isles").unwrap();
        let pack = game.join("saves/World/datapacks/More");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join("pack.mcmeta"), "{}").unwrap();
        let world = || WorldRef {
            instance: "Isles".to_string(),
            world: "Home".to_string(),
        };
        let files = || vec!["More".to_string()];
        let text = async |command| {
            let report = run(command, &ctx).await?;
            Ok::<_, anyhow::Error>(report.rendered(false)?.unwrap_or_default())
        };
        let list = async || {
            text(DataPackCommand::List { world: world() })
                .await
                .unwrap()
        };
        assert_eq!(list().await, "More  on");
        let off = DataPackCommand::Off {
            world: world(),
            files: files(),
        };
        text(off).await.unwrap();
        assert_eq!(list().await, "More  off");
        let delete = DataPackCommand::Delete {
            world: world(),
            files: files(),
            yes: true,
        };
        text(delete).await.unwrap();
        assert_eq!(list().await, "No data packs yet.");
    }
}
