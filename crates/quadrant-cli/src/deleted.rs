//! What was recently deleted and can still be put back.

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use quadrant_core::recently_deleted::{DAYS_KEPT, DeletedFiles, DeletedItem, DeletedKind};
use serde::Serialize;

use crate::{
    Ctx,
    content::format_size,
    i18n,
    look::table,
    output::{Report, confirm, date},
};

#[derive(Debug, Subcommand)]
pub enum DeletedCommand {
    /// List what was deleted in the last 30 days.
    List,
    /// Put something back where it was.
    Restore {
        /// Its id, as `quadrantmc deleted list` shows it, or the beginning of it.
        id: String,
    },
    /// Delete something for good.
    Delete {
        id: String,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
}

pub async fn run(command: DeletedCommand, ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    match command {
        DeletedCommand::List => {
            let items = host.recently_deleted().await?;
            Report::new(&items, |items| list(items))
        }
        DeletedCommand::Restore { id } => {
            let item = find(ctx, &id).await?;
            let back = host.restore_deleted(&item.id).await?;
            for (game, error) in back.without {
                let game = if game.is_empty() {
                    "the Minecraft folder"
                } else {
                    &game
                };
                let why = i18n::describe(error);
                ctx.out.warn(format!("It isn't back in {game}. {why}"));
            }
            if let Some(game) = back.waits {
                let name = &back.name;
                ctx.out.warn(format!(
                    "{game} can't have it right now. It gets it when you play the modpack: `quadrantmc instance play --modpack {name:?}`."
                ));
            }
            Report::new(&back.name, |name| {
                format!("Put back {}, now {name}.", describe(&item))
            })
        }
        DeletedCommand::Delete { id, yes } => {
            let item = find(ctx, &id).await?;
            let what = describe(&item);
            confirm(
                &format!("Delete {what} for good? This can't be undone."),
                yes,
            )?;
            host.delete_for_good(&item.id).await?;
            Ok(Report::message(format!("Deleted {what} for good.")))
        }
    }
}

async fn find(ctx: &Ctx, id: &str) -> Result<DeletedItem> {
    let items = ctx.host.recently_deleted().await?;
    let mut found = items.into_iter().filter(|item| item.id.starts_with(id));
    match (found.next(), found.next()) {
        (Some(item), None) => Ok(item),
        (Some(_), Some(_)) => bail!("more than one deleted thing has an id with {id:?}"),
        (None, _) => bail!("nothing deleted has the id {id:?}; see `quadrantmc deleted list`"),
    }
}

/// How to undo a deletion, for the end of its message.
pub fn way_back(item: &DeletedItem) -> String {
    format!(
        "`quadrantmc deleted restore {}` puts it back for {DAYS_KEPT} days.",
        short(item)
    )
}

/// Says which files went and how to undo that, and fails if some couldn't go.
/// One and several of them are called `names`, and `json` makes the value of the
/// command.
pub fn report_deleted<T: Serialize>(
    done: DeletedFiles,
    names: [&str; 2],
    json: impl FnOnce(&[DeletedItem]) -> T,
    ctx: &Ctx,
) -> Result<Report> {
    let counted = |count: usize| format!("{count} {}", names[usize::from(count != 1)]);
    let failed = done.failed.len();
    for (name, error) in done.failed {
        ctx.out.warn(format!("{name}: {}", i18n::describe(error)));
    }
    let failure = (failed > 0).then(|| anyhow!("couldn't delete {}", counted(failed)));
    let deleted = &done.deleted;
    let report = Report::new(&json(deleted), |_| match deleted.len() {
        0 if failed > 0 => String::new(),
        0 => format!("No such {}.", names[1]),
        count => format!(
            "Deleted {}. `quadrantmc deleted list` has them for {DAYS_KEPT} days.",
            counted(count)
        ),
    })?;
    Ok(report.failing_with(failure))
}

/// Enough of an id to name it.
fn short(item: &DeletedItem) -> &str {
    item.id.get(..8).unwrap_or(&item.id)
}

fn describe(item: &DeletedItem) -> String {
    let from = item.from.as_ref().map(|from| format!(" of {from}"));
    format!(
        "the {} {}{}",
        kind(item.kind),
        item.name,
        from.unwrap_or_default()
    )
}

fn list(items: &[DeletedItem]) -> String {
    if items.is_empty() {
        return "Nothing was deleted lately.".to_string();
    }
    let rows: Vec<_> = items
        .iter()
        .map(|item| {
            [
                short(item).to_string(),
                kind(item.kind).to_string(),
                item.name.clone(),
                item.from.clone().unwrap_or_default(),
                format_size(item.size),
                format!("until {}", date(item.kept_until)),
            ]
        })
        .collect();
    table(["ID", "Kind", "Name", "From", "Size", "Kept"], &rows)
}

fn kind(kind: DeletedKind) -> &'static str {
    match kind {
        DeletedKind::Instance => "instance",
        DeletedKind::Modpack => "modpack",
        DeletedKind::World => "world",
        DeletedKind::Screenshot => "screenshot",
        DeletedKind::ResourcePack => "resource pack",
        DeletedKind::ShaderPack => "shader pack",
        DeletedKind::DataPack => "data pack",
        DeletedKind::Unknown => "file",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quadrant_core::models::ModLoader;

    #[test]
    fn only_what_is_gone_is_said_to_be() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let text = |failed: Vec<(String, anyhow::Error)>| {
            let done = DeletedFiles {
                deleted: Vec::new(),
                failed,
            };
            let report = report_deleted(done, ["pack", "packs"], <[_]>::len, &ctx).unwrap();
            report.rendered(false).unwrap()
        };
        assert_eq!(text(Vec::new()).as_deref(), Some("No such packs."));
        assert_eq!(text(vec![("a.zip".into(), anyhow!("in use"))]), None);
    }

    #[tokio::test]
    async fn a_deleted_modpack_is_listed_and_put_back() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let host = &ctx.host;
        let create = || host.create_modpack("Isles".into(), "1.21.1".into(), ModLoader::Fabric);
        create().await.unwrap();
        host.delete_modpack("Isles".to_string()).await.unwrap();
        let text = async |command| {
            let report = run(command, &ctx).await?;
            Ok::<_, anyhow::Error>(report.rendered(false)?.unwrap_or_default())
        };

        let listed = text(DeletedCommand::List).await.unwrap();
        assert!(
            listed.contains("modpack") && listed.contains("Isles"),
            "{listed}"
        );
        let id = listed.split_whitespace().next().unwrap().to_string();
        create().await.unwrap();
        let restored = text(DeletedCommand::Restore { id: id.clone() }).await;
        assert!(restored.unwrap().contains("Isles (2)"));
        let gone = text(DeletedCommand::Restore { id }).await.unwrap_err();
        assert!(gone.to_string().contains("deleted list"), "{gone}");

        host.delete_modpack("Isles".to_string()).await.unwrap();
        let only = String::new();
        let refused = text(DeletedCommand::Delete {
            id: only.clone(),
            yes: false,
        })
        .await;
        assert!(refused.unwrap_err().to_string().contains("can't be undone"));
        text(DeletedCommand::Delete {
            id: only,
            yes: true,
        })
        .await
        .unwrap();
        assert!(
            text(DeletedCommand::List)
                .await
                .unwrap()
                .contains("Nothing")
        );
    }
}
