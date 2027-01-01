//! Exports of a modpack as a dedicated server.

use std::{collections::BTreeSet, path::PathBuf};

use anyhow::{Result, bail};
use clap::Args;
use quadrant_core::{
    fs::file_name_for,
    launcher::server_pack::{
        Destination, ExportPart, MEMORY, Reason, ServerMod, ServerOptions, ServerPlan, Verdict,
    },
    providers::Provider,
};
use quadrant_host::launcher::GiveUp;
use serde::Serialize;

use crate::{
    Ctx,
    hidden::Feature,
    instance::{
        export::{is_named, name_of},
        until_given_up,
    },
    look::table,
    output::{Report, confirm},
};

#[derive(Debug, Args)]
pub struct ExportServerArgs {
    pub name: String,
    /// Only list which mods the server would have and why, and what else can go
    /// along.
    #[arg(long)]
    pub plan: bool,
    /// The folder to make, or an archive if this ends with .zip [default:
    /// ./<NAME>-server]
    #[arg(long, short)]
    pub output: Option<PathBuf>,
    /// Make an archive.
    #[arg(long)]
    pub zip: bool,
    /// Leave out this mod, by its name or file name.
    #[arg(long, value_name = "MOD")]
    pub leave_out: Vec<String>,
    /// Add this mod, which is left out otherwise.
    #[arg(long, value_name = "MOD")]
    pub keep: Vec<String>,
    /// Add this from the game's folder, as --plan names it.
    #[arg(long, value_name = "PART")]
    pub with: Vec<String>,
    /// Leave out this from the game's folder: config, kubejs or scripts.
    #[arg(long, value_name = "PART")]
    pub without: Vec<String>,
    /// The most memory the server may use, in MB.
    #[arg(long, value_name = "MB", value_parser = memory)]
    pub memory: Option<u64>,
    /// Make it without asking about the mods, and overwrite an archive that is
    /// there.
    #[arg(long, short)]
    pub yes: bool,
}

fn memory(typed: &str) -> Result<u64, String> {
    let memory: u64 = typed.parse().map_err(|_| "no number".to_string())?;
    match MEMORY.contains(&memory) {
        true => Ok(memory),
        false => Err(format!("{} to {}", MEMORY.start(), MEMORY.end())),
    }
}

/// Parts to leave out that a game needs not have.
const USUAL: [&str; 3] = ["config", "kubejs", "scripts"];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Planned<'a> {
    #[serde(flatten)]
    plan: &'a ServerPlan,
    parts: Vec<Part>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Part {
    name: String,
    bytes: u64,
    /// Whether it goes in while nobody says anything else.
    is_usual: bool,
}

pub async fn run(args: ExportServerArgs, ctx: &Ctx) -> Result<Report> {
    Feature::Launcher.require(&ctx.host).await?;
    let launcher = ctx.host.launcher();
    let plan = launcher.plan_server_pack(&args.name).await?;
    let options = options(&plan, &args)?;
    if args.plan {
        let usual = plan.usual().parts;
        let parts = plan.parts.iter().map(|it| Part {
            name: name_of(&it.part),
            bytes: it.bytes,
            is_usual: usual.contains(&it.part),
        });
        let planned = Planned {
            plan: &plan,
            parts: parts.collect(),
        };
        return Report::new(&planned, |_| describe(&plan, &options));
    }
    let to = destination(&plan, &args)?;
    ctx.out.note(describe(&plan, &options));
    confirm("Make the server with these mods?", args.yes)?;
    if let Some(parent) = to.path().parent() {
        std::fs::create_dir_all(parent)?;
    }
    {
        let _progress = ctx.out.track_progress(&ctx.host);
        let give_up = GiveUp::default();
        let write = launcher.write_server_pack(&plan, &options, &to, give_up.clone());
        until_given_up(write, &give_up).await?;
    }
    Report::new(&to.path(), |to| {
        format!(
            "Made a server in {}. It needs Java {}. README.txt there says how to start it and where to \
             agree to Minecraft's EULA, which nobody has done for you.",
            to.display(),
            plan.java
        )
    })
}

fn options(plan: &ServerPlan, args: &ExportServerArgs) -> Result<ServerOptions> {
    let mut options = plan.usual();
    let find = |typed: &String| -> Result<&ServerMod> {
        let is_it = |it: &&ServerMod| {
            it.name.eq_ignore_ascii_case(typed) || it.file_name.eq_ignore_ascii_case(typed)
        };
        match plan.mods.iter().find(is_it) {
            Some(it) => Ok(it),
            None => bail!("{} has no mod {typed:?} that is on", plan.modpack),
        }
    };
    for typed in &args.leave_out {
        options.mods.remove(&find(typed)?.file_name);
    }
    for typed in &args.keep {
        options.mods.insert(find(typed)?.file_name.clone());
    }
    let named = |typed: &str| plan.parts.iter().find(|it| is_named(&it.part, typed));
    for typed in &args.with {
        let Some(found) = named(typed) else {
            let names: Vec<_> = plan.parts.iter().map(|it| name_of(&it.part)).collect();
            match names.is_empty() {
                true => bail!("no game plays {}, so there is no {typed:?}", plan.modpack),
                false => bail!("there is no {typed:?}; there is {}", names.join(", ")),
            }
        };
        options.parts.insert(found.part.clone());
    }
    for typed in &args.without {
        match named(typed) {
            Some(found) => {
                options.parts.remove(&found.part);
            }
            None if USUAL.contains(&typed.as_str()) => {}
            None => bail!("there is no {typed:?} to leave out"),
        }
    }
    options.memory = args.memory.unwrap_or(options.memory);
    Ok(options)
}

fn destination(plan: &ServerPlan, args: &ExportServerArgs) -> Result<Destination> {
    let is_zip = |path: &PathBuf| {
        path.extension()
            .is_some_and(|it| it.eq_ignore_ascii_case("zip"))
    };
    let is_zip = args.zip || args.output.as_ref().is_some_and(is_zip);
    let ending = if is_zip { "-server.zip" } else { "-server" };
    let file = file_name_for(&plan.modpack, ending);
    let to = match &args.output {
        Some(folder) if is_zip && folder.is_dir() => folder.join(file),
        Some(to) => to.clone(),
        None => file.into(),
    };
    let to = std::path::absolute(to)?;
    if !is_zip {
        return Ok(Destination::Folder(to));
    }
    if to.exists() {
        let question = format!("{} already exists. Overwrite it?", to.display());
        confirm(&question, args.yes)?;
    }
    Ok(Destination::Zip(to))
}

fn describe(plan: &ServerPlan, options: &ServerOptions) -> String {
    let mut text = format!(
        "{} as a server: Minecraft {}, {} {}, Java {}, {} MB of memory",
        plan.modpack,
        plan.minecraft_version,
        plan.mod_loader,
        plan.loader_version,
        plan.java,
        options.memory
    );
    let is_in = |it: &&ServerMod| options.mods.contains(&it.file_name);
    let (inside, outside): (Vec<_>, Vec<_>) = plan.mods.iter().partition(is_in);
    for (mods, heading) in [(inside, "Goes in"), (outside, "Stays out")] {
        if mods.is_empty() {
            continue;
        }
        let rows = mods.iter().map(|it| {
            [
                format!("  {}", it.name),
                it.file_name.clone(),
                because(&it.verdict),
            ]
        });
        let rows: Vec<_> = rows.collect();
        text.push_str(&format!(
            "\n\n{heading}\n{}",
            table(["Name", "File", "Why"], &rows)
        ));
    }
    for unmet in plan.unmet(options) {
        let needs = unmet.needs.join(", ");
        text.push_str(&format!(
            "\n\n{} needs {needs}, which the server wouldn't have.",
            unmet.name
        ));
    }
    if !plan.parts.is_empty() {
        let names = |wanted: bool| {
            let parts: BTreeSet<&ExportPart> = plan.parts.iter().map(|it| &it.part).collect();
            let parts = parts.into_iter();
            let parts = parts.filter(|part| options.parts.contains(part) == wanted);
            let names: Vec<_> = parts.map(name_of).collect();
            match names.is_empty() {
                true => "nothing".to_string(),
                false => names.join(", "),
            }
        };
        text.push_str(&format!(
            "\n\nFrom the game's folder: {}\nNot from there: {}",
            names(true),
            names(false)
        ));
    }
    if !plan.missing.is_empty() {
        let missing = plan.missing.join(", ");
        text.push_str(&format!("\n\nTheir files are missing: {missing}"));
    }
    for site in &plan.silent {
        text.push_str(&format!(
            "\n\n{} didn't answer, so it isn't known what it says of these mods.",
            site_name(*site)
        ));
    }
    text
}

fn because(verdict: &Verdict) -> String {
    match verdict {
        Verdict::Runs(Reason::Jar) => "the mod says it runs on servers".into(),
        Verdict::ClientOnly(Reason::Jar) => "the mod says it is only for players".into(),
        Verdict::Runs(Reason::Site(site)) => {
            format!("{} says it runs on servers", site_name(*site))
        }
        Verdict::ClientOnly(Reason::Site(site)) => {
            format!("{} says it is only for players", site_name(*site))
        }
        Verdict::Runs(Reason::Mod(name)) => format!("{name} needs it"),
        Verdict::ClientOnly(Reason::Mod(name)) => {
            format!("needs {name}, which is only for players")
        }
        Verdict::NobodySays => "nobody says whether servers need it".into(),
    }
}

fn site_name(provider: Provider) -> &'static str {
    match provider {
        Provider::CurseForge => "CurseForge",
        Provider::Modrinth => "Modrinth",
    }
}

#[cfg(all(test, unix))]
mod tests {
    use quadrant_core::models::ModLoader;

    use super::*;
    use crate::{Cli, dispatch};

    fn verdict(name: &str, verdict: &Verdict) -> String {
        format!("{name}: {}", because(verdict))
    }

    #[test]
    fn a_verdict_says_who_it_is_from() {
        let needs = Verdict::ClientOnly(Reason::Mod("Sodium".into()));
        assert_eq!(
            verdict("Extra", &needs),
            "Extra: needs Sodium, which is only for players"
        );
        let site = Verdict::Runs(Reason::Site(Provider::Modrinth));
        assert_eq!(
            verdict("Chat", &site),
            "Chat: Modrinth says it runs on servers"
        );
    }

    #[test]
    fn memory_has_limits() {
        assert_eq!(memory("4096"), Ok(4096));
        for wrong in ["1", "4G", "", "99999999"] {
            assert!(memory(wrong).is_err(), "{wrong}");
        }
    }

    #[tokio::test]
    async fn a_modpack_without_a_loader_for_servers_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let create = |name: &str, loader| {
            let (name, version) = (name.to_string(), "1.21.1".to_string());
            ctx.host.create_modpack(name, version, loader)
        };
        create("Old", ModLoader::LiteLoader).await.unwrap();
        let run = async |words: &str| {
            let words = format!("quadrantmc modpack export-server {words}");
            let words = words.split_whitespace();
            let command = <Cli as clap::Parser>::try_parse_from(words)?.command;
            dispatch(command, &ctx).await
        };
        let error = run("Old --plan").await.err().unwrap();
        assert!(format!("{error:#}").contains("errorServerLoaderUnsupported"));
        assert!(run("Nothing --plan").await.is_err());
        assert!(run("Old --memory 1").await.is_err());
    }
}
