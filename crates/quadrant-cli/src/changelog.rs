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
use serde::Serialize;

use crate::{Ctx, args, batch, modpack::find_modpack, output::Report};

#[derive(Debug, Args)]
pub struct ChangelogArgs {
    /// Project ids (or Modrinth slugs). One from another provider than
    /// --source says so itself, as in curseforge:238222.
    #[arg(required = true, value_name = "ID")]
    ids: Vec<String>,
    /// curseforge (cf) or modrinth (mr)
    #[arg(long, value_parser = args::source)]
    source: Option<ModSource>,
    /// The file to read about [default: the newest, or with --modpack the one
    /// it can be updated to]
    #[arg(long)]
    file_id: Option<String>,
    /// Read about every version since the one this modpack has.
    #[arg(long)]
    modpack: Option<String>,
}

const NO_UPDATE: &str = "There is no update to read about.";

#[derive(Serialize)]
struct Asked {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<ModSource>,
}

pub async fn run(asked: ChangelogArgs, ctx: &Ctx) -> Result<Report> {
    if asked.file_id.is_some() && asked.ids.len() > 1 {
        bail!("--file-id is a file of one mod; pass one ID with it");
    }
    let mods = asked
        .ids
        .iter()
        .map(|id| {
            Ok(match id.split_once(':') {
                Some((source, id)) => Asked {
                    id: id.to_string(),
                    source: Some(args::source(source).map_err(|it| anyhow!(it))?),
                },
                None => Asked {
                    id: id.clone(),
                    source: asked.source.clone(),
                },
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let name = |it: &Asked| it.id.clone();
    let get = async |it: &Asked| match (&asked.modpack, &it.source) {
        (Some(modpack), source) => since_installed(ctx, &asked, &it.id, modpack, source).await,
        (None, Some(source)) => {
            let provider = source.provider()?;
            let file_id = match &asked.file_id {
                Some(file_id) => file_id.clone(),
                None => {
                    let page = provider.files(&it.id, FileQuery::default()).await?;
                    page.files
                        .into_iter()
                        .next()
                        .ok_or(ErrorCode::NoVersion)?
                        .id
                }
            };
            Ok(vec![changelog(provider, &it.id, &file_id).await?])
        }
        (None, None) => bail!("pass --source or --modpack"),
    };
    let show = |changelogs: &Vec<Changelog>| {
        if changelogs.is_empty() {
            return NO_UPDATE.to_string();
        }
        let texts: Vec<_> = changelogs.iter().map(describe).collect();
        texts.join("\n\n")
    };
    if let [only] = mods.as_slice() {
        let changelogs = get(only).await?;
        return match changelogs.is_empty() {
            true => Ok(Report::message(NO_UPDATE)),
            false => Report::new(&changelogs, show),
        };
    }
    batch::each(mods, name, get, show).await
}

async fn since_installed(
    ctx: &Ctx,
    asked: &ChangelogArgs,
    id: &str,
    modpack: &str,
    source: &Option<ModSource>,
) -> Result<Vec<Changelog>> {
    let host = &ctx.host;
    let modpack = find_modpack(host, modpack).await?;
    let items: Vec<_> = items_named(&modpack.mods, id)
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
        .ok_or_else(|| anyhow!("{} has no mod with id {id}", modpack.name))?;
    let offered = match &asked.file_id {
        Some(file_id) => file_id.clone(),
        None => {
            let checked = host.check_mods(&modpack, Some(&items)).await?;
            match checked.into_iter().next().map(|checked| checked.offer) {
                Some(Ok(UpdateOffer::Available(release))) => release.listed.id,
                Some(Ok(UpdateOffer::Barred)) => bail!(ErrorCode::ThirdPartyDownloadDisabled),
                Some(Err(error)) => return Err(error),
                Some(Ok(_)) | None => return Ok(Vec::new()),
            }
        }
    };
    let changelogs = host.changelogs_since(&modpack, entry, &offered).await?;
    Ok(changelogs)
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
