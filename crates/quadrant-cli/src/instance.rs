//! Quadrant's own instances: keeping, installing and playing them.

mod choices;
mod export;
mod play;
mod show;

use std::path::Path;

use anyhow::{Result, bail};
use clap::{Args, Subcommand};
use quadrant_core::{
    launcher::{
        files::Check,
        instance::{Instance, NewInstance},
        java,
        loaders::{self, ListedLoader},
        manifest::{RECENT, VersionKind, VersionList},
        options::InstanceOptions,
        platform::Platform,
    },
    models::ModLoader,
};
use quadrant_host::launcher::{Launcher, Stop};
use serde_json::json;

use crate::{
    Ctx, args,
    minecraft::find_player,
    output::{Report, confirm, table},
};
use choices::{Choices, LoaderChoice};

#[derive(Debug, Subcommand)]
pub enum InstanceCommand {
    /// List the instances.
    List,
    /// Show everything about one instance.
    Show { instance: String },
    /// Create an instance.
    Create(Box<CreateArgs>),
    /// Change what an instance is and how it starts.
    Set(Box<SetArgs>),
    /// Copy an instance with its worlds and mods.
    Duplicate { instance: String, name: String },
    /// Delete an instance with its worlds.
    Delete {
        instance: String,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Export an instance as a zip archive that Prism Launcher imports.
    Export(export::ExportArgs),
    /// List the Minecraft versions that can be played.
    Versions {
        /// Snapshots and the old alphas and betas too.
        #[arg(long)]
        all: bool,
    },
    /// List the versions of the mod loaders for a Minecraft version.
    Loaders {
        minecraft: String,
        /// Every version of this one, instead of what each has.
        #[arg(long, value_parser = args::loader)]
        loader: Option<ModLoader>,
    },
    /// List the Javas on this computer and those Quadrant can install.
    Java {
        /// Start the Java at this path and say what it is.
        #[arg(long, value_name = "PATH")]
        check: Option<String>,
    },
    /// Download what an instance needs, without starting it.
    Install {
        instance: String,
        /// Look at the contents of every file, and replace the changed ones.
        #[arg(long)]
        repair: bool,
    },
    /// Play an instance. Prints the game's log until it ends.
    Play(play::PlayArgs),
    /// Always play a modpack with this instance. It gets the modpack when that
    /// is played.
    Bind { modpack: String, instance: String },
    /// Play a modpack with no instance in particular again.
    Unbind { modpack: String },
    /// End an instance's game, whoever started it.
    Stop {
        instance: String,
        /// Don't let it save the world first.
        #[arg(long)]
        force: bool,
    },
    /// Print what the last game of an instance printed.
    Logs {
        instance: String,
        /// Only this many lines from the end.
        #[arg(long, short = 'n', value_name = "N")]
        lines: Option<usize>,
        /// Print the instance's folder instead, where the game's own logs are
        /// in `logs` and `crash-reports`.
        #[arg(long)]
        folder: bool,
    },
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    pub name: String,
    /// The Minecraft version [default: the latest release]
    #[arg(long, value_name = "VERSION", conflicts_with = "for_modpack")]
    pub minecraft: Option<String>,
    #[command(flatten)]
    pub loader: LoaderChoice,
    /// Apply this modpack.
    #[arg(long, value_name = "NAME")]
    pub modpack: Option<String>,
    /// Apply this modpack and take its Minecraft version and loader.
    #[arg(long, value_name = "NAME", conflicts_with_all = ["modpack", "loader", "loader_version"])]
    pub for_modpack: Option<String>,
    #[command(flatten)]
    pub choices: Choices,
}

#[derive(Debug, Args)]
pub struct SetArgs {
    pub instance: String,
    /// The name it is shown with. Its folder stays.
    #[arg(long)]
    pub name: Option<String>,
    #[arg(long, value_name = "VERSION")]
    pub minecraft: Option<String>,
    #[command(flatten)]
    pub loader: LoaderChoice,
    /// Apply this modpack.
    #[arg(long, value_name = "NAME", conflicts_with = "no_modpack")]
    pub modpack: Option<String>,
    /// Take the modpack's Minecraft version and loader too.
    #[arg(long, requires = "modpack", conflicts_with_all = ["minecraft", "loader", "loader_version"])]
    pub take_game: bool,
    /// Give the instance its own mods back.
    #[arg(long)]
    pub no_modpack: bool,
    /// Always play it as this Minecraft account, or as the `default` one again.
    #[arg(long, value_name = "ACCOUNT")]
    pub account: Option<String>,
    #[command(flatten)]
    pub choices: Choices,
}

pub async fn run(command: InstanceCommand, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    match command {
        InstanceCommand::List => {
            let list = launcher.list()?;
            for id in &list.unreadable {
                ctx.out.warn(format!("The settings of {id} can't be read."));
            }
            let infos: Vec<_> = list.instances.iter().map(show::json).collect();
            Report::new(&infos, |_| show::list(&list.instances))
        }
        InstanceCommand::Show { instance } => shown(ctx, &find(launcher, &instance)?),
        InstanceCommand::Create(args) => create(*args, ctx).await,
        InstanceCommand::Set(args) => set(*args, ctx).await,
        InstanceCommand::Duplicate { instance, name } => {
            let id = find(launcher, &instance)?;
            let copy = launcher.duplicate(&id, name).await?;
            shown(ctx, copy.id())
        }
        InstanceCommand::Delete { instance, yes } => {
            let id = find(launcher, &instance)?;
            let folder = launcher.game_folder(&id)?;
            let question = format!(
                "Delete {id}? {} are deleted with it.",
                show::losses(&folder)
            );
            confirm(&question, yes)?;
            launcher.delete(&id).await?;
            Ok(Report::message(format!("Deleted {id}.")))
        }
        InstanceCommand::Export(args) => export::run(args, ctx).await,
        InstanceCommand::Versions { all } => versions(launcher, all).await,
        InstanceCommand::Loaders { minecraft, loader } => {
            list_loaders(ctx, &minecraft, loader).await
        }
        InstanceCommand::Java { check } => javas(launcher, check.as_deref()).await,
        InstanceCommand::Install { instance, repair } => {
            let id = find(launcher, &instance)?;
            let _progress = ctx.out.track_progress(&ctx.host);
            let check = if repair { Check::Full } else { Check::Quick };
            launcher.install(&id, check).await?;
            Ok(Report::message(format!("{id} is ready to play.")))
        }
        InstanceCommand::Play(args) => play::run(args, ctx).await,
        InstanceCommand::Bind { modpack, instance } => {
            let id = find(launcher, &instance)?;
            launcher.bind_modpack(&modpack, Some(&id))?;
            Ok(Report::message(format!(
                "{modpack} is always played with {id}."
            )))
        }
        InstanceCommand::Unbind { modpack } => {
            launcher.bind_modpack(&modpack, None)?;
            Ok(Report::message(format!("{modpack} has no instance now.")))
        }
        InstanceCommand::Stop { instance, force } => {
            let id = find(launcher, &instance)?;
            let how = if force { Stop::ByForce } else { Stop::Politely };
            launcher.stop(&id, how).await?;
            Ok(Report::message(format!("{id} doesn't run.")))
        }
        InstanceCommand::Logs {
            instance,
            lines,
            folder,
        } => {
            let id = find(launcher, &instance)?;
            if folder {
                let folder = launcher.game_folder(&id)?;
                return Report::new(&folder, |folder| folder.display().to_string());
            }
            let mut log = launcher.log(&id)?;
            let extra = log.len().saturating_sub(lines.unwrap_or(usize::MAX));
            log.drain(..extra);
            Report::new(&log, |log| {
                let lines: Vec<_> = log.iter().map(show::indented).collect();
                lines.join("\n")
            })
        }
    }
}

/// The id of the instance that `named` is the id or the name of.
fn find(launcher: &Launcher, named: &str) -> Result<String> {
    let list = launcher.list()?;
    // Not by whether its folder is there: Windows and macOS find that in any
    // case, and an id is compared exactly everywhere else.
    if list
        .instances
        .iter()
        .any(|info| info.instance.id() == named)
    {
        return Ok(named.to_string());
    }
    let mut ids = list
        .instances
        .iter()
        .filter(|info| info.instance.name.eq_ignore_ascii_case(named))
        .map(|info| info.instance.id());
    match (ids.next(), ids.next()) {
        (Some(id), None) => Ok(id.to_string()),
        (Some(id), Some(other)) => {
            bail!("{named:?} is the name of {id} and {other}; use one of these ids")
        }
        // It can still be deleted.
        (None, _) if list.unreadable.iter().any(|id| id == named) => Ok(named.to_string()),
        (None, _) => bail!("no instance {named:?}; `quadrantmc instance list` shows them"),
    }
}

fn shown(ctx: &Ctx, id: &str) -> Result<Report> {
    let launcher = ctx.host.launcher();
    let info = launcher.get(id)?;
    let folder = launcher.game_folder(id)?;
    let players = ctx.host.minecraft().offline_players();
    Report::new(&show::json(&info), |_| show::one(&info, &folder, &players))
}

async fn create(args: CreateArgs, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    let mut options = InstanceOptions::default();
    let defaults = InstanceOptions::defaults(&ctx.host.config_values()?);
    args.choices.make(&mut options, &defaults)?;
    let minecraft_version = match (&args.for_modpack, args.minecraft) {
        // The modpack says it below. An instance has to have one until then.
        (Some(_), _) => "-".to_string(),
        (None, wanted) => minecraft_version(launcher, wanted.as_deref()).await?,
    };
    let instance = launcher.create(NewInstance {
        name: args.name,
        minecraft_version,
        loader: args.loader.new_loader()?,
        options,
    })?;
    let take_game = args.for_modpack.is_some();
    if let Some(modpack) = args.for_modpack.or(args.modpack) {
        let applied = launcher
            .apply_modpack(instance.id(), &modpack, take_game)
            .await;
        if let Err(error) = applied {
            launcher.delete(instance.id()).await?;
            return Err(error);
        }
    }
    shown(ctx, instance.id())
}

async fn set(args: SetArgs, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    let defaults = InstanceOptions::defaults(&ctx.host.config_values()?);
    let id = find(launcher, &args.instance)?;
    let minecraft = match &args.minecraft {
        Some(wanted) => Some(minecraft_version(launcher, Some(wanted)).await?),
        None => None,
    };
    let account = match args.account.as_deref() {
        None => None,
        Some("default") => Some(None),
        Some(account) => Some(Some(find_player(ctx.host.minecraft(), account).await?)),
    };
    // Tried on a copy, so that a mistake changes nothing.
    let mut changed = launcher.get(&id)?.instance;
    let change = |instance: &mut Instance| -> Result<()> {
        if let Some(name) = &args.name {
            instance.name.clone_from(name);
        }
        if let Some(minecraft) = &minecraft {
            instance.minecraft_version.clone_from(minecraft);
        }
        if let Some(account) = account {
            instance.account = account;
        }
        args.loader.change(&mut instance.loader)?;
        args.choices.make(&mut instance.options, &defaults)
    };
    change(&mut changed)?;
    if let Some(modpack) = &args.modpack {
        launcher.apply_modpack(&id, modpack, args.take_game).await?;
    } else if args.no_modpack {
        launcher.detach_modpack(&id).await?;
    }
    let mut failure = Ok(());
    launcher.edit(&id, |instance| failure = change(instance))?;
    failure?;
    shown(ctx, &id)
}

/// The id that Mojang's list has for `wanted`. Without the list, any is taken.
async fn minecraft_version(launcher: &Launcher, wanted: Option<&str>) -> Result<String> {
    let list = VersionList::load(launcher.shared(), RECENT).await;
    let named = match wanted {
        None | Some("latest" | "release") => list?.latest.release,
        Some("snapshot") => list?.latest.snapshot,
        Some(wanted) => {
            if let Ok(list) = list {
                list.find(wanted)?;
            }
            wanted.to_string()
        }
    };
    Ok(named)
}

async fn versions(launcher: &Launcher, all: bool) -> Result<Report> {
    let list = VersionList::load(launcher.shared(), RECENT).await?;
    let shown = list
        .versions
        .iter()
        .filter(|version| all || version.kind == VersionKind::Release);
    let rows: Vec<_> = shown
        .map(|version| {
            let kind = match version.kind {
                VersionKind::Release => "release",
                VersionKind::Snapshot => "snapshot",
                VersionKind::OldBeta => "beta",
                VersionKind::OldAlpha => "alpha",
                VersionKind::Unknown => "unknown",
            };
            let released = version.release_time.format("%Y-%m-%d").to_string();
            [version.id.clone(), kind.to_string(), released]
        })
        .collect();
    let json: Vec<_> = rows
        .iter()
        .map(|[id, kind, released]| json!({"id": id, "kind": kind, "released": released}))
        .collect();
    Report::new(&json, |_| table(&rows))
}

async fn list_loaders(ctx: &Ctx, minecraft: &str, only: Option<ModLoader>) -> Result<Report> {
    let shared = ctx.host.launcher().shared();
    let listed = match only {
        Some(kind) => vec![(
            kind,
            loaders::versions(shared, kind, minecraft, RECENT).await?,
        )],
        None => {
            let mut found = Vec::new();
            for (kind, versions) in loaders::available(shared, minecraft, RECENT).await {
                match versions {
                    Ok(versions) => found.push((kind, versions)),
                    Err(error) => ctx
                        .out
                        .warn(format!("{kind}: {}", crate::i18n::describe(error))),
                }
            }
            found.retain(|(_, versions)| !versions.is_empty());
            found
        }
    };
    let mark = |loader: &ListedLoader| match (loader.recommended, loader.stable) {
        (true, _) => "recommended",
        (false, true) => "",
        (false, false) => "beta",
    };
    let json: Vec<_> = listed
        .iter()
        .map(|(kind, versions)| {
            let versions: Vec<_> = versions
                .iter()
                .map(|loader| {
                    json!({
                        "version": loader.version,
                        "stable": loader.stable,
                        "recommended": loader.recommended,
                    })
                })
                .collect();
            json!({"loader": kind, "versions": versions})
        })
        .collect();
    Report::new(&json, |_| {
        let rows: Vec<[String; 3]> = listed
            .iter()
            .flat_map(|(kind, versions)| {
                // Of several loaders, the one that `latest` means.
                let latest = loaders::choose(versions, &Default::default());
                let shown: Vec<_> = match only {
                    Some(_) => versions.iter().collect(),
                    None => latest.into_iter().collect(),
                };
                shown.into_iter().map(|loader| {
                    [
                        kind.to_string(),
                        loader.version.clone(),
                        mark(loader).into(),
                    ]
                })
            })
            .collect();
        if rows.is_empty() {
            format!("No loader has Minecraft {minecraft}.")
        } else {
            table(&rows)
        }
    })
}

async fn javas(launcher: &Launcher, check: Option<&str>) -> Result<Report> {
    let row = |java: &java::Java| {
        [
            java.major.to_string(),
            java.version.clone(),
            java.vendor.clone().unwrap_or_default(),
            java.program.display().to_string(),
        ]
    };
    let json = |java: &java::Java| {
        json!({
            "major": java.major,
            "version": java.version,
            "vendor": java.vendor,
            "path": java.program,
            "managed": java.managed,
        })
    };
    if let Some(path) = check {
        let java = java::check(Path::new(path)).await?;
        return Report::new(&json(&java), |_| table(&[row(&java)]));
    }
    let platform = Platform::current();
    let mut found = java::installed_builds(launcher.shared(), platform);
    found.extend(java::find_installed());
    let available = java::available(launcher.shared(), platform).await;
    let installable: Vec<_> = available
        .iter()
        .map(|(vendor, majors)| json!({"vendor": vendor, "majors": majors}))
        .collect();
    let report = json!({
        "found": found.iter().map(json).collect::<Vec<_>>(),
        "installable": installable,
    });
    Report::new(&report, |_| {
        let rows: Vec<_> = found.iter().map(row).collect();
        let installable: Vec<_> = available
            .iter()
            .flat_map(|(vendor, majors)| {
                let id = vendor.id();
                majors.iter().map(move |major| format!("{id}-{major}"))
            })
            .collect();
        let installable = format!("Quadrant can install: {}", installable.join(", "));
        format!("{}\n\n{installable}", table(&rows))
            .trim_start()
            .to_string()
    })
}

#[cfg(test)]
mod tests;
