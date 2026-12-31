//! `mod changelog`: what a file changes, or everything between the file a
//! modpack has and the one it can be updated to.

use anyhow::{Result, anyhow, bail};
use clap::Args;
use quadrant_core::{
    error::ErrorCode,
    models::ModSource,
    modpacks::items::{PackItem, items_named},
    providers::{Block, Changelog, FileQuery, changelog},
};
use quadrant_host::UpdateOffer;

use crate::{Ctx, args, modpack::find_modpack, output::Report};

#[derive(Debug, Args)]
pub struct ChangelogArgs {
    /// Project id (or Modrinth slug).
    id: String,
    /// curseforge (cf) or modrinth (mr)
    #[arg(long, value_parser = args::source, required_unless_present = "modpack")]
    source: Option<ModSource>,
    /// The file to read about [default: the newest, or with --modpack the one
    /// it can be updated to]
    #[arg(long)]
    file_id: Option<String>,
    /// Read about every version since the one this modpack has.
    #[arg(long)]
    modpack: Option<String>,
}

pub async fn run(asked: ChangelogArgs, ctx: &Ctx) -> Result<Report> {
    let changelogs = match (&asked.modpack, &asked.source) {
        (Some(modpack), source) => match since_installed(ctx, &asked, modpack, source).await? {
            Some(changelogs) => changelogs,
            None => return Ok(Report::message("There is no update to read about.")),
        },
        (None, Some(source)) => {
            let provider = source.provider()?;
            let file_id = match asked.file_id {
                Some(file_id) => file_id,
                None => {
                    let page = provider.files(&asked.id, FileQuery::default()).await?;
                    page.files
                        .into_iter()
                        .next()
                        .ok_or(ErrorCode::NoVersion)?
                        .id
                }
            };
            vec![changelog(provider, &asked.id, &file_id).await?]
        }
        (None, None) => bail!("pass --source or --modpack"),
    };
    Report::new(&changelogs, |changelogs| {
        let texts: Vec<_> = changelogs.iter().map(describe).collect();
        texts.join("\n\n")
    })
}

async fn since_installed(
    ctx: &Ctx,
    asked: &ChangelogArgs,
    modpack: &str,
    source: &Option<ModSource>,
) -> Result<Option<Vec<Changelog>>> {
    let host = &ctx.host;
    let modpack = find_modpack(host, modpack).await?;
    let items: Vec<_> = items_named(&modpack.mods, &asked.id)
        .into_iter()
        .filter(|item| match item {
            PackItem::Mod { source: of, .. } => source.as_ref().is_none_or(|source| source == of),
            PackItem::File(_) => false,
        })
        .take(1)
        .collect();
    let entry = modpack
        .mods
        .iter()
        .find(|entry| items.contains(&PackItem::of(entry)))
        .ok_or_else(|| anyhow!("{} has no mod with id {}", modpack.name, asked.id))?;
    let offered = match &asked.file_id {
        Some(file_id) => file_id.clone(),
        None => {
            let checked = host.check_mods(&modpack, Some(&items)).await?;
            match checked.into_iter().next().map(|checked| checked.offer) {
                Some(Ok(UpdateOffer::Available(release))) => release.listed.id,
                Some(Ok(UpdateOffer::Barred)) => bail!(ErrorCode::ThirdPartyDownloadDisabled),
                Some(Err(error)) => return Err(error),
                Some(Ok(_)) | None => return Ok(None),
            }
        }
    };
    let changelogs = host.changelogs_since(&modpack, entry, &offered).await?;
    Ok(Some(changelogs))
}

fn describe(changelog: &Changelog) -> String {
    let title = format!(
        "{}  {}",
        changelog.name,
        changelog.published.format("%Y-%m-%d")
    );
    let mut text = title;
    let mut was_item = false;
    for block in &changelog.text {
        let is_item = matches!(block, Block::Item { .. });
        text.push_str(if is_item && was_item { "\n" } else { "\n\n" });
        was_item = is_item;
        match block {
            Block::Heading(heading) => text.push_str(&format!("## {heading}")),
            Block::Paragraph(paragraph) => text.push_str(paragraph),
            Block::Item { depth, text: item } => {
                text.push_str(&format!("{}- {item}", "  ".repeat(*depth)));
            }
            Block::Code(code) => {
                let lines: Vec<_> = code.lines().map(|line| format!("    {line}")).collect();
                text.push_str(&lines.join("\n"));
            }
        }
    }
    if changelog.text.is_empty() {
        text.push_str("\n\nIts author didn't say what changed.");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changelog_reads_like_a_document() {
        let item = |depth, text: &str| Block::Item {
            depth,
            text: text.into(),
        };
        let mut changelog = Changelog {
            id: "1".into(),
            name: "Sodium 0.6".into(),
            published: "2026-03-01T10:00:00Z".parse().unwrap(),
            text: vec![
                Block::Heading("Fixes".into()),
                item(0, "Fog"),
                item(1, "In the Nether"),
                Block::Code("a\nb".into()),
            ],
        };
        assert_eq!(
            describe(&changelog),
            "Sodium 0.6  2026-03-01\n\n## Fixes\n\n- Fog\n  - In the Nether\n\n    a\n    b"
        );
        changelog.text.clear();
        assert!(describe(&changelog).ends_with("Its author didn't say what changed."));
    }
}
