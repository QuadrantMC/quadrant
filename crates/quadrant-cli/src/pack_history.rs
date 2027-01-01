//! What was changed in a modpack, and going back to before a change.

use anyhow::{Context as _, Result};
use quadrant_core::{
    models::{InstalledMod, NO_VERSION},
    modpacks::{diff::PackDiff, history::PastChange},
    on_off::file_of,
    pack_dir::history::Reason,
};
use serde::Serialize;

use crate::{
    Ctx,
    modpack::find_modpack,
    output::{Report, date},
};

/// The changes of the modpack, or with a `point` what going back there changes.
pub async fn history(ctx: &Ctx, name: &str, point: Option<u32>) -> Result<Report> {
    find_modpack(&ctx.host, name).await?;
    let changes = ctx.host.modpack_history(name).await?;
    let Some(point) = point else {
        return Report::new(&changes, |changes| {
            if changes.is_empty() {
                return format!("Nothing was changed in {name} yet.");
            }
            let changes: Vec<_> = changes.iter().map(describe).collect();
            changes.join("\n\n")
        });
    };
    let mut changes = changes.into_iter();
    let change = changes
        .find(|change| change.point == point)
        .with_context(|| format!("{name} has no point {point}; see `modpack history {name}`"))?;
    Report::new(&change.going_back, |diff| match diff.is_empty() {
        true => format!("{name} is the same now."),
        false => lines(diff).join("\n"),
    })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WentBack {
    /// The point that leads forward again, unless there was nothing to do.
    point: Option<u32>,
}

pub async fn go_back(ctx: &Ctx, name: &str, point: u32) -> Result<Report> {
    find_modpack(&ctx.host, name).await?;
    let went = WentBack {
        point: ctx.host.go_back(name, point).await?,
    };
    Report::new(&went, |went| match went.point {
        None => format!("{name} is like that already."),
        Some(forward) => format!(
            "{name} is as it was before change {point}. `modpack go-back` with {forward} undoes this."
        ),
    })
}

fn describe(change: &PastChange) -> String {
    let what = match change.reason {
        Reason::Installed => "Installed",
        Reason::Updated => "Updated",
        Reason::Deleted => "Removed",
        Reason::TurnedOn => "Turned on",
        Reason::TurnedOff => "Turned off",
        Reason::Switched => "Turned on or off",
        Reason::Edited => "Edited",
        Reason::AddedFiles => "Added files",
        Reason::Listed => "Registered",
        Reason::Synced => "Updated from Quadrant Sync",
        Reason::Replaced => "Replaced by another modpack",
        Reason::Repaired => "Repaired",
        Reason::WentBack => "Went back",
        Reason::Unknown => "Changed",
    };
    let mut text = format!("{}  {}  {what}", change.point, date(change.made));
    for line in lines(&change.changed) {
        text.push_str("\n    ");
        text.push_str(&line);
    }
    text
}

fn lines(diff: &PackDiff) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(version) = &diff.version {
        let known = |version: &str| match version {
            "" => NO_VERSION.to_string(),
            version => version.to_string(),
        };
        let (from, to) = (known(&version.from), known(&version.to));
        lines.push(format!("Minecraft {from} -> {to}"));
    }
    if let Some(loader) = &diff.mod_loader {
        lines.push(format!("{} -> {}", loader.from, loader.to));
    }
    let named = |entry: &InstalledMod| match entry.version.as_str() {
        "" => entry.display_name().to_string(),
        version => format!("{} {version}", entry.display_name()),
    };
    lines.extend(diff.added.iter().map(|entry| format!("+ {}", named(entry))));
    let removed = diff.removed.iter();
    lines.extend(removed.map(|entry| format!("- {}", named(entry))));
    for changed in &diff.changed {
        let file = changed.other_file.then(|| {
            let (from, to) = (&changed.from, &changed.to);
            let file = |entry| file_of(entry).map(|file| file.name);
            let versions = (from.version.clone(), to.version.clone());
            let files = file(from).zip(file(to));
            // Not every entry has a version.
            let mut names = [Some(versions), files].into_iter().flatten();
            names.find(|(from, to)| from != to).map_or_else(
                || "another file".to_string(),
                |(from, to)| format!("{from} -> {to}"),
            )
        });
        let switched = changed.is_off.as_ref().map(|is_off| match is_off.to {
            true => "off".to_string(),
            false => "on".to_string(),
        });
        let what: Vec<_> = file.into_iter().chain(switched).collect();
        let name = changed.to.display_name();
        lines.push(format!("{name}: {}", what.join(", ")));
    }
    lines
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;
    use quadrant_core::models::{ModLoader, ModSource};

    use super::*;
    use crate::{Cli, modpack};

    async fn says(ctx: &Ctx, args: &[&str]) -> Result<String> {
        #[derive(clap::Parser)]
        struct Modpack {
            #[command(subcommand)]
            command: modpack::ModpackCommand,
        }
        let args = Modpack::try_parse_from([&["modpack"], args].concat())?;
        let report = modpack::run(args.command, ctx).await?;
        Ok(report.rendered(false)?.unwrap_or_default())
    }

    #[test]
    fn a_point_is_a_number() {
        let parse = |point| Cli::try_parse_from(["quadrantmc", "modpack", "go-back", "P", point]);
        assert!(parse("3").is_ok());
        assert!(parse("latest").is_err());
        assert!(Cli::try_parse_from(["quadrantmc", "modpack", "go-back", "P"]).is_err());
    }

    #[tokio::test]
    async fn a_modpack_goes_back_and_forth() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let host = &ctx.host;
        host.create_modpack("Pack".into(), "1.21.1".into(), ModLoader::Fabric)
            .await
            .unwrap();
        assert_eq!(
            says(&ctx, &["history", "Pack"]).await.unwrap(),
            "Nothing was changed in Pack yet."
        );
        let link = "https://files.example.com/one.jar".to_string();
        let entry = InstalledMod::minimal("one".into(), ModSource::Online, link);
        host.register_mod(entry, "Pack".into()).await.unwrap();
        says(&ctx, &["edit", "Pack", "--version", "1.21.4"])
            .await
            .unwrap();

        let text = says(&ctx, &["history", "Pack"]).await.unwrap();
        assert!(text.starts_with("2  "), "{text}");
        assert!(text.contains("UTC  Edited\n    Minecraft 1.21.1 -> 1.21.4\n\n1  "));
        assert!(text.ends_with("UTC  Registered\n    + one"), "{text}");
        assert_eq!(
            says(&ctx, &["history", "Pack", "1"]).await.unwrap(),
            "Minecraft 1.21.4 -> 1.21.1\n- one"
        );
        assert!(says(&ctx, &["history", "Pack", "9"]).await.is_err());

        assert_eq!(
            says(&ctx, &["go-back", "Pack", "1"]).await.unwrap(),
            "Pack is as it was before change 1. `modpack go-back` with 3 undoes this."
        );
        let pack = host.get_modpack("Pack").await.unwrap();
        assert!(pack.mods.is_empty() && pack.version == "1.21.1");
        says(&ctx, &["go-back", "Pack", "3"]).await.unwrap();
        assert_eq!(host.get_modpack("Pack").await.unwrap().mods.len(), 1);
        assert!(says(&ctx, &["go-back", "Pack", "99"]).await.is_err());
    }
}
