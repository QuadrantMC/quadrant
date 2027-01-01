//! `modpack move`: a copy of a modpack for another Minecraft version or loader.

use anyhow::{Result, anyhow, bail};
use clap::Args;
use quadrant_core::{
    install::moving::{
        Fate, FileFailed, MovePlan, MoveTarget, Moved, PlannedMove, Why, WithoutFile,
    },
    models::{ModLoader, stated_version},
};

use crate::{
    Ctx, args, i18n,
    look::table,
    modpack::{find_modpack, valid_name},
    output::Report,
    pack_files::until_interrupted,
    updates::release_mark,
};

#[derive(Debug, Args)]
pub struct MoveArgs {
    modpack: String,
    /// The Minecraft version of the copy [default: the modpack's]
    #[arg(long, required_unless_present = "loader")]
    version: Option<String>,
    /// The mod loader of the copy [default: the modpack's]
    #[arg(long, value_parser = args::loader)]
    loader: Option<ModLoader>,
    /// What to call the copy [default: the modpack's name with the new version]
    #[arg(long)]
    name: Option<String>,
    /// Leave out what has no file for the target. It is there but off otherwise.
    #[arg(long)]
    leave_out: bool,
    /// Only list what there is for the target.
    #[arg(long)]
    plan: bool,
}

pub async fn move_modpack(ctx: &Ctx, request: MoveArgs) -> Result<Report> {
    let host = &ctx.host;
    let modpack = find_modpack(host, &request.modpack).await?;
    let version = request.version.as_deref();
    let Some(minecraft) = stated_version(version.unwrap_or(&modpack.version)) else {
        bail!("{} has no Minecraft version; pass --version", modpack.name);
    };
    let loader = request.loader.unwrap_or(modpack.mod_loader);
    if loader == ModLoader::Unknown {
        bail!("{} has no mod loader; pass --loader", modpack.name);
    }
    let target = MoveTarget {
        minecraft: minecraft.to_string(),
        loader,
    };
    if target.minecraft == modpack.version && target.loader == modpack.mod_loader {
        bail!("{} is for that already", modpack.name);
    }
    let name = match &request.name {
        Some(name) => valid_name(name)?,
        None => host.name_for_moved(&modpack, &target)?,
    };
    let plan = until_interrupted(host.plan_move(&modpack.name, &target, None)).await?;
    if request.plan {
        return Report::new(&plan, describe_plan);
    }
    let without_file = match request.leave_out {
        true => WithoutFile::LeftOut,
        false => WithoutFile::Off,
    };
    let moved = {
        let _progress = ctx.out.track_progress(host);
        let work = host.move_modpack(&modpack.name, &plan, &name, without_file);
        until_interrupted(work)
            .await
            .map_err(|error| match error.downcast_ref::<FileFailed>() {
                Some(FileFailed { name }) => {
                    let name = name.clone();
                    anyhow!("Couldn't download {name}: {}", i18n::describe(error))
                }
                None => error,
            })?
    };
    for note in notes(&plan) {
        ctx.out.note(note);
    }
    Report::new(&moved, describe_moved)
}

/// What the files for the target say about each other.
fn notes(plan: &MovePlan) -> Vec<String> {
    let mut notes: Vec<_> = plan
        .missing
        .iter()
        .map(|missing| {
            let reason = i18n::Language::ENGLISH.translate(&missing.reason);
            format!(
                "{} is needed by {} and can't be had: {}",
                missing.name,
                missing.needed_by.join(", "),
                reason.unwrap_or(&missing.reason)
            )
        })
        .collect();
    notes.extend(plan.needed_off.iter().map(|it| {
        let because_of = it.because_of.join(", ");
        format!("{because_of} needs {}, which is off.", it.name)
    }));
    if plan.beyond > 0 {
        notes.push(format!(
            "{} more are needed and don't come along.",
            plan.beyond
        ));
    }
    let clashes = plan.clashes.iter();
    notes.extend(clashes.map(|it| format!("{} doesn't work with {}.", it.name, it.with)));
    if !plan.unchecked.is_empty() {
        notes.push(format!(
            "Nobody could say what these need: {}",
            plan.unchecked.join(", ")
        ));
    }
    if plan.not_there_yet > 0 {
        notes.push(format!(
            "Files that the modpack still misses, which the copy doesn't ask for: {}",
            plan.not_there_yet
        ));
    }
    notes
}

const READY: &str = "Ready";
const PRERELEASE: &str = "Only a beta or an alpha";
const ELSEWHERE: &str = "Only on the other website";
const NOT_YET: &str = "Nothing yet";
const UNKNOWN: &str = "Can't be told";
const HEADINGS: [&str; 5] = [READY, PRERELEASE, ELSEWHERE, NOT_YET, UNKNOWN];

fn heading_of(fate: &Fate) -> &'static str {
    match fate {
        Fate::Ready { .. } => READY,
        Fate::Prerelease { .. } => PRERELEASE,
        Fate::Elsewhere { .. } => ELSEWHERE,
        Fate::NotYet => NOT_YET,
        Fate::Unknown { .. } => UNKNOWN,
    }
}

fn describe_plan(plan: &MovePlan) -> String {
    let mut parts = vec![format!(
        "For {} on {}",
        plan.target.minecraft, plan.target.loader
    )];
    for heading in HEADINGS {
        let of_group = plan
            .mods
            .iter()
            .filter(|it| heading_of(&it.fate) == heading);
        let rows: Vec<_> = of_group.map(row).collect();
        if !rows.is_empty() {
            parts.push(format!(
                "{heading}: {}\n{}",
                rows.len(),
                table(["Name", "File", "State"], &rows)
            ));
        }
    }
    if !plan.needed.is_empty() {
        let rows: Vec<_> = plan
            .needed
            .iter()
            .map(|file| {
                let needed_by = format!("needed by {}", file.needed_by.join(", "));
                [file.details.name.clone(), needed_by]
            })
            .collect();
        parts.push(format!(
            "Comes along: {}\n{}",
            rows.len(),
            table(["Name", "Why"], &rows)
        ));
    }
    let notes = notes(plan);
    if !notes.is_empty() {
        parts.push(notes.join("\n"));
    }
    parts.join("\n\n")
}

fn row(planned: &PlannedMove) -> [String; 3] {
    let says = match &planned.fate {
        Fate::Ready { version } => version.clone(),
        Fate::Prerelease {
            version,
            release_type,
        } => format!("{version}{}", release_mark(*release_type)),
        Fate::Elsewhere {
            provider,
            name,
            version,
            release_type,
        } => {
            let called = match *name == planned.name {
                true => String::new(),
                false => format!(" as {name}"),
            };
            format!(
                "{version}{}, {}{called}",
                release_mark(*release_type),
                args::source_name(&(*provider).into())
            )
        }
        Fate::NotYet => String::new(),
        Fate::Unknown { why } => match why {
            Why::Link => "a link",
            Why::Upload => "an uploaded file",
            Why::File => "a file only this computer has",
            Why::Barred => "its author doesn't let other apps download it",
            Why::NoCurseForge => "this build can't ask CurseForge",
            Why::Nameless => "its website doesn't know it any more",
            Why::Failed => "the website didn't answer",
        }
        .to_string(),
    };
    let off = match (planned.is_absent, planned.is_off) {
        (true, _) => "its file is missing",
        (_, true) => "off",
        _ => "",
    };
    [planned.name.clone(), says, off.to_string()]
}

fn describe_moved(moved: &Moved) -> String {
    let mut text = format!("Made {}.", moved.name);
    for (says, names) in [
        ("Turned off, without a file for it", &moved.off),
        ("Left out, without a file for it", &moved.left_out),
    ] {
        if !names.is_empty() {
            text.push_str(&format!("\n{says}: {}", names.join(", ")));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use quadrant_core::models::{InstalledMod, ModSource};

    use super::*;

    #[derive(Parser)]
    struct Typed {
        #[command(flatten)]
        args: MoveArgs,
    }

    fn typed(words: &[&str]) -> Result<MoveArgs, clap::Error> {
        Typed::try_parse_from([&["it"], words].concat()).map(|typed| typed.args)
    }

    #[test]
    fn a_move_needs_a_version_or_a_loader() {
        assert!(typed(&["Pack"]).is_err());
        assert!(typed(&["Pack", "--loader", "magic"]).is_err());
        let args = typed(&["Pack", "--loader", "neoforge", "--plan"]).unwrap();
        assert_eq!(args.loader, Some(ModLoader::NeoForge));
        assert!(args.plan && !args.leave_out);
    }

    /// A link asks nobody.
    #[tokio::test]
    async fn a_modpack_is_planned_and_moved() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let host = &ctx.host;
        host.create_modpack(
            "Pack 1.20.1".to_string(),
            "1.20.1".to_string(),
            ModLoader::Fabric,
        )
        .await
        .unwrap();
        let entry = InstalledMod {
            name: "Link".to_string(),
            ..InstalledMod::minimal(
                "link".to_string(),
                ModSource::Online,
                "https://files.example.com/link.jar".to_string(),
            )
        };
        host.register_mod(entry, "Pack 1.20.1".to_string())
            .await
            .unwrap();
        let run = async |words: &[&str]| {
            let words = [&["Pack 1.20.1", "--version", "1.21.4"], words].concat();
            let report = move_modpack(&ctx, typed(&words).unwrap()).await;
            report.map(|report| report.rendered(false).unwrap().unwrap())
        };
        let plan = "For 1.21.4 on Fabric\n\nCan't be told: 1\nLink\ta link\t";
        assert_eq!(
            run(&["--plan"]).await.unwrap(),
            format!("{plan}its file is missing")
        );
        let folder = dir.path().join("mc/modpacks/Pack 1.20.1");
        std::fs::write(folder.join("link.jar"), "jar").unwrap();
        assert_eq!(run(&["--plan"]).await.unwrap(), plan);
        assert_eq!(host.get_modpacks(true).await.unwrap().len(), 1);
        assert_eq!(
            run(&["--leave-out"]).await.unwrap(),
            "Made Pack 1.21.4.\nLeft out, without a file for it: Link"
        );
        assert!(run(&["--name", "Pack 1.20.1"]).await.is_err());
        let moved = find_modpack(host, "Pack 1.21.4").await.unwrap();
        assert_eq!((&*moved.version, moved.mods.len()), ("1.21.4", 0));
        let back = typed(&["Pack 1.21.4", "--version", "1.21.4"]).unwrap();
        assert!(move_modpack(&ctx, back).await.is_err());
    }

    /// Otherwise everything would be looked for without a loader.
    #[tokio::test]
    async fn a_modpack_without_a_loader_is_moved_to_one_that_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let created =
            ctx.host
                .create_modpack("Pack".to_string(), "1.20.1".to_string(), ModLoader::Unknown);
        created.await.unwrap();
        let run = async |words: &[&str]| {
            let words = [&["Pack", "--version", "1.21.4", "--plan"], words].concat();
            move_modpack(&ctx, typed(&words).unwrap()).await
        };
        let error = run(&[]).await.err().unwrap().to_string();
        assert!(error.contains("--loader"), "{error}");
        assert!(run(&["--loader", "fabric"]).await.is_ok());
    }
}
