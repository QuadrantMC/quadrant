//! Updates of packs that no modpack lists: resource packs, shaders and data
//! packs. They are looked up by what is in them.

use anyhow::{Result, anyhow, bail};
use clap::{Args, ValueEnum};
use quadrant_core::{
    loose::{
        LooseFile, LooseFiles,
        rules::{LooseRules, PrereleaseChoice},
    },
    models::ModSource,
};

use crate::{
    Ctx,
    args::source_name,
    output::{Report, table},
};

/// What to decide about a pack.
#[derive(Debug, Args)]
#[group(id = "rules", required = true, multiple = true)]
pub struct RuleArgs {
    /// Never offer an update.
    #[arg(long, conflicts_with = "unlock")]
    pub lock: bool,
    /// Offer updates again.
    #[arg(long)]
    pub unlock: bool,
    /// Whether to offer alphas and betas of this one.
    #[arg(long, value_enum)]
    pub prereleases: Option<Prereleases>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Prereleases {
    /// As the settings say.
    Default,
    Always,
    Never,
}

impl RuleArgs {
    /// The project of a file and what is decided about it from now on.
    pub fn decide<'a>(
        &self,
        file: &'a LooseFile,
    ) -> Result<((&'a ModSource, &'a str), LooseRules)> {
        let project = file.project.as_ref();
        let project = project.ok_or_else(|| {
            anyhow!(
                "neither Modrinth nor CurseForge has {}, so it gets no updates anyway",
                file.file_name
            )
        })?;
        Ok(((&project.source, &project.id), self.change(file.rules)))
    }

    fn change(&self, mut rules: LooseRules) -> LooseRules {
        rules.locked = (rules.locked || self.lock) && !self.unlock;
        if let Some(chosen) = self.prereleases {
            rules.prereleases = match chosen {
                Prereleases::Default => PrereleaseChoice::AsInSettings,
                Prereleases::Always => PrereleaseChoice::Always,
                Prereleases::Never => PrereleaseChoice::Never,
            };
        }
        rules
    }
}

pub fn describe_rules(file_name: &str, rules: LooseRules) -> String {
    let updates = match (rules.locked, rules.prereleases) {
        (true, _) => "gets no updates",
        (false, PrereleaseChoice::AsInSettings) => "gets updates",
        (false, PrereleaseChoice::Always) => "gets updates, alphas and betas too",
        (false, PrereleaseChoice::Never) => "gets updates, and only releases",
    };
    format!("{file_name} {updates}.")
}

/// The one file that was looked up.
pub fn only(found: LooseFiles) -> Result<LooseFile> {
    let file = found.files.into_iter().next();
    let file = file.ok_or_else(|| anyhow!("nothing was looked up"))?;
    if file.project.is_none() && found.provider_check_failed {
        bail!("couldn't ask what {} is; try again later", file.file_name);
    }
    Ok(file)
}

/// Lists what the files are and what is newer.
pub fn report(found: &LooseFiles, ctx: &Ctx) -> Result<Report> {
    warn_of_gaps(found, ctx);
    Report::new(found, |found| {
        if found.files.is_empty() {
            return "Nothing is installed.".to_string();
        }
        let rows: Vec<_> = found
            .files
            .iter()
            .map(|file| {
                let project = file.project.as_ref();
                let project = project.map_or_else(
                    || "unknown".to_string(),
                    |project| format!("{} ({})", project.name, source_name(&project.source)),
                );
                let update = match &file.update {
                    Some(update) => format!("update: {}", update.file_name),
                    None if file.rules.locked => "locked".to_string(),
                    None => String::new(),
                };
                [file.file_name.clone(), project, update]
            })
            .collect();
        table(&rows)
    })
}

fn warn_of_gaps(found: &LooseFiles, ctx: &Ctx) {
    if found.provider_check_failed {
        ctx.out
            .warn("Not every site answered, so there may be more updates.");
    }
}

/// Installs every update with `install`, which returns the new file's name. One
/// that fails ends it, after the others are told.
pub async fn update(
    found: &LooseFiles,
    ctx: &Ctx,
    install: impl AsyncFn(&LooseFile) -> Result<String>,
) -> Result<Report> {
    warn_of_gaps(found, ctx);
    let mut updated = Vec::new();
    let mut failure = None;
    for file in &found.files {
        let Some(update) = &file.update else { continue };
        if !update.distributable {
            let url = file.project.as_ref().map(|project| &project.url[..]);
            ctx.out.warn(format!(
                "{} can only be downloaded from {}",
                update.file_name,
                url.unwrap_or("its page")
            ));
            continue;
        }
        match install(file).await {
            Ok(name) => updated.push([file.file_name.clone(), name]),
            Err(error) => {
                ctx.out.warn(format!("Couldn't update {}.", file.file_name));
                failure = Some(error);
                break;
            }
        }
    }
    let report = Report::new(&updated, |updated| {
        if updated.is_empty() {
            return "Nothing to update.".to_string();
        }
        let lines = updated
            .iter()
            .map(|[old, new]| format!("{old} is now {new}"));
        lines.collect::<Vec<_>>().join("\n")
    })?;
    Ok(report.failing_with(failure))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Debug, Parser)]
    struct Typed {
        #[command(flatten)]
        rules: RuleArgs,
    }

    #[test]
    fn only_what_is_named_is_decided_anew() {
        let mut rules = LooseRules::default();
        for (words, expected) in [
            (&["--prereleases", "always"][..], "alphas and betas too"),
            (&["--lock"], "gets no updates"),
            (&["--unlock"], "alphas and betas too"),
            (&["--prereleases", "default"], "a.zip gets updates."),
        ] {
            let typed = Typed::try_parse_from([&["it"], words].concat()).unwrap();
            rules = typed.rules.change(rules);
            let text = describe_rules("a.zip", rules);
            assert!(text.contains(expected), "{words:?}: {text}");
        }
        assert!(Typed::try_parse_from(["it"]).is_err());
        assert!(Typed::try_parse_from(["it", "--lock", "--unlock"]).is_err());
    }
}
