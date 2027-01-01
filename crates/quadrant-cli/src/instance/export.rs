//! Exports for Prism Launcher.

use std::{collections::BTreeSet, path::PathBuf};

use anyhow::{Result, bail};
use clap::Args;
use quadrant_core::{
    fs::file_name_for,
    launcher::to_prism::{ExportPart, LostSetting},
};
use quadrant_host::launcher::GiveUp;

use super::{find, until_given_up};
use crate::{
    Ctx,
    output::{Report, confirm},
    pack_server::in_words,
};

#[derive(Debug, Args)]
pub struct ExportArgs {
    pub instance: String,
    /// Archive path, or a folder for it [default: ./<NAME>.zip]
    #[arg(long, short)]
    pub output: Option<PathBuf>,
    /// Overwrite an existing file at the archive path without asking.
    #[arg(long, short)]
    pub yes: bool,
    /// Leave this out: settings, worlds, mods, config, resourcepacks,
    /// shaderpacks, options, saves/<WORLD>, or something else at the top of the
    /// game's folder.
    #[arg(long, value_name = "PART")]
    pub without: Vec<String>,
    /// Add this, which is left out otherwise: commands for the path of Java, the
    /// variables and the commands, screenshots, modpack-server for the address of
    /// the modpack's server, or a hidden or set aside folder.
    #[arg(long, value_name = "PART")]
    pub with: Vec<String>,
}

/// Parts to leave out that an instance needs not have.
const ALWAYS: [&str; 11] = [
    "settings",
    "commands",
    "worlds",
    "saves",
    "mods",
    "modpack-server",
    "config",
    "resourcepacks",
    "shaderpacks",
    "screenshots",
    "options",
];

pub async fn run(args: ExportArgs, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    let id = find(launcher, &args.instance)?;
    let name = launcher.get(&id)?.instance.name;
    let choices = launcher.export_choices(&id, GiveUp::default()).await?;
    let has: Vec<_> = choices
        .parts
        .into_iter()
        .map(|choice| choice.part)
        .collect();
    // One command can do for many instances, of which some lack a part.
    let without = args
        .without
        .iter()
        .filter(|typed| !ALWAYS.contains(&&typed[..]));
    for typed in without.chain(&args.with) {
        if !has.iter().any(|part| is_named(part, typed)) {
            let names: Vec<_> = has.iter().map(name_of).collect();
            bail!(
                "{id} has no {typed:?} to export; it has {}",
                names.join(", ")
            );
        }
    }
    let is_in = |part: &ExportPart, typed: &[String]| typed.iter().any(|name| is_named(part, name));
    let chosen = has
        .into_iter()
        .filter(|part| !is_in(part, &args.without) && (part.is_usual() || is_in(part, &args.with)));
    let parts: BTreeSet<_> = chosen.collect();

    let file = file_name_for(&name, ".zip");
    let to = match args.output {
        Some(folder) if folder.is_dir() => folder.join(file),
        Some(to) => to,
        None => file.into(),
    };
    let to = std::path::absolute(to)?;
    if to.exists() {
        let question = format!("{} already exists. Overwrite it?", to.display());
        confirm(&question, args.yes)?;
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if parts.contains(&ExportPart::Settings) {
        for lost in &choices.loses {
            ctx.out.warn(match lost {
                LostSetting::GameArguments => {
                    "Prism Launcher has no setting for arguments for the game, so they stay behind."
                }
                LostSetting::Java => {
                    "Prism Launcher chooses Java itself, so the version that is set stays behind."
                }
            });
        }
    }
    if let Some(server) = &choices.server {
        let has_it = [ExportPart::Mods, ExportPart::ModpackServer];
        ctx.out
            .note(match has_it.iter().all(|part| parts.contains(part)) {
                true => format!("This includes {}.", in_words(server)),
                false => format!(
                    "The modpack is for {}, which stays out. --with modpack-server adds it.",
                    in_words(server)
                ),
            });
    }
    let names: Vec<_> = parts.iter().map(name_of).collect();
    ctx.out.note(format!("Exporting {}", names.join(", ")));
    let exported = {
        let _progress = ctx.out.track_progress(&ctx.host);
        let give_up = GiveUp::default();
        let export = launcher.export_to_prism(&id, parts, to.clone(), give_up.clone());
        until_given_up(export, &give_up).await?
    };
    if let Some(loader) = exported.missing_loader {
        ctx.out.warn(format!(
            "Prism Launcher can't download {loader} now. Choose another version of it there."
        ));
    }
    Report::new(&to, |to| format!("Exported to {}", to.display()))
}

pub(crate) fn name_of(part: &ExportPart) -> String {
    let name = match part {
        ExportPart::Settings => "settings",
        ExportPart::Commands => "commands",
        ExportPart::World(name) => return format!("saves/{name}"),
        ExportPart::Mods => "mods",
        ExportPart::ModpackServer => "modpack-server",
        ExportPart::Config => "config",
        ExportPart::ResourcePacks => "resourcepacks",
        ExportPart::ShaderPacks => "shaderpacks",
        ExportPart::Screenshots => "screenshots",
        ExportPart::WorldBackups => "backups",
        ExportPart::GameOptions => "options",
        ExportPart::Other(name) => name,
    };
    name.to_string()
}

pub(crate) fn is_named(part: &ExportPart, typed: &str) -> bool {
    let is_world = matches!(part, ExportPart::World(_));
    is_world && matches!(typed, "worlds" | "saves") || name_of(part) == typed
}
