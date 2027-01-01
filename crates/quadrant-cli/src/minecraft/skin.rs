//! The skins kept on this computer, those of them that are synced, and what the
//! players wear.

use std::path::PathBuf;

use anyhow::{Context as _, Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use quadrant_core::account::minecraft::{
    skin_image::SkinModel,
    skins::{Skin, SkinChange, SkinSyncError, Skins, SyncedSkins},
};
use quadrant_host::minecraft::{Outfit, Wardrobe};
use serde_json::{Value, json};

use super::chosen;
use crate::{
    Ctx, i18n,
    look::{facts, table},
    output::{Report, confirm},
};

#[derive(Debug, Subcommand)]
pub enum SkinCommand {
    /// List the skins on this computer.
    List,
    /// Keep a PNG as a skin.
    Add {
        file: PathBuf,
        /// What to call it [default: the file's name]
        #[arg(long)]
        name: Option<String>,
        /// How wide its arms are [default: what the picture looks like]
        #[arg(long)]
        model: Option<Model>,
    },
    /// Rename a skin, or say how wide its arms are.
    Edit {
        skin: String,
        #[arg(long, required_unless_present = "model")]
        name: Option<String>,
        #[arg(long)]
        model: Option<Model>,
    },
    /// Delete a skin from this computer, and a synced one from your Quadrant ID.
    /// Whoever wears it goes on to.
    Delete {
        skin: String,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Keep a skin with your Quadrant ID, on every computer. Without a skin,
    /// bring the ones you sync up to date.
    Sync { skin: Option<String> },
    /// Stop syncing a skin. Every computer keeps it.
    Unsync { skin: String },
    /// Print the folder with the skins. A PNG put there is in the list.
    Folder,
    /// Show what a player wears and which capes they have.
    Worn {
        #[command(flatten)]
        who: Who,
    },
    /// Put on a skin, a cape or both, for everybody who sees you play.
    Wear {
        #[arg(required_unless_present = "cape")]
        skin: Option<String>,
        /// The name of one of the player's capes, or `none`.
        #[arg(long)]
        cape: Option<String>,
        #[command(flatten)]
        who: Who,
    },
    /// Go back to the skin that the game gives the player.
    Reset {
        #[command(flatten)]
        who: Who,
    },
}

#[derive(Debug, Args)]
pub struct Who {
    /// The Minecraft account [default: the default one]
    #[arg(long, value_name = "ACCOUNT")]
    account: Option<String>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum Model {
    Classic,
    Slim,
}

impl From<Model> for SkinModel {
    fn from(model: Model) -> Self {
        match model {
            Model::Classic => Self::Classic,
            Model::Slim => Self::Slim,
        }
    }
}

pub async fn run(command: SkinCommand, ctx: &Ctx) -> Result<Report> {
    let minecraft = ctx.host.minecraft();
    let skins = minecraft.skins();
    match command {
        SkinCommand::List => {
            let listed = skins.list()?;
            let values: Vec<_> = listed.iter().map(describe).collect();
            Report::new(&values, |_| list(&listed))
        }
        SkinCommand::Add { file, name, model } => {
            let model = model.map(SkinModel::from);
            let skin = skins
                .import(&file, name.as_deref(), model)
                .with_context(|| format!("couldn't add {}", file.display()))?;
            Report::new(&describe(&skin), |_| {
                format!("{} is in the skins.", skin.name())
            })
        }
        SkinCommand::Edit { skin, name, model } => {
            let change = SkinChange {
                name,
                model: model.map(SkinModel::from),
                cape: None,
            };
            let mut skin = skins.change(&find(skins, &skin)?.as_seen(), change)?;
            if skin.is_synced {
                sync_after_change(ctx).await;
                // The account can have another name for it by now.
                let mut listed = skins.list()?.into_iter();
                skin = listed.find(|now| now.image == skin.image).unwrap_or(skin);
            }
            Report::new(&describe(&skin), |_| list(std::slice::from_ref(&skin)))
        }
        SkinCommand::Delete { skin, yes } => {
            let skin = find(skins, &skin)?;
            let name = skin.name();
            confirm(&question(&skins.list()?, &skin), yes)?;
            if skins.delete(&skin.as_seen())?.is_synced {
                sync_after_change(ctx).await;
            }
            Ok(Report::message(format!("Deleted {name}.")))
        }
        SkinCommand::Sync { skin: None } => {
            ctx.require_account_build()?;
            synced(minecraft.sync_skins().await?, None)
        }
        SkinCommand::Sync { skin: Some(skin) } => {
            ctx.require_account_build()?;
            let skin = find(skins, &skin)?;
            let done = started(minecraft.start_syncing_skin(&skin.as_seen()).await)?;
            synced(done, Some(format!("{} is synced.", skin.name())))
        }
        SkinCommand::Unsync { skin } => {
            ctx.require_account_build()?;
            let skin = find(skins, &skin)?;
            let done = minecraft.stop_syncing_skin(&skin.id).await?;
            let said = format!("{} is no longer synced. It stays here.", skin.name());
            synced(done, Some(said))
        }
        SkinCommand::Folder => Report::new(&skins.folder()?, |folder| folder.display().to_string()),
        SkinCommand::Worn { who } => {
            ctx.require_account_build()?;
            let connection = chosen(minecraft, who.account.as_deref()).await?;
            worn(&minecraft.wardrobe(connection.id).await?)
        }
        SkinCommand::Wear { skin, cape, who } => {
            ctx.require_account_build()?;
            let skin = match skin {
                Some(skin) => Some(find(skins, &skin)?.as_seen()),
                None => None,
            };
            let connection = chosen(minecraft, who.account.as_deref()).await?;
            let cape = match cape.as_deref() {
                None => None,
                Some("none") => Some(None),
                Some(cape) => {
                    let wardrobe = minecraft.wardrobe(connection.id).await?;
                    Some(Some(find_cape(&wardrobe, cape)?))
                }
            };
            let outfit = Outfit { skin, cape };
            worn(&minecraft.wear(connection.id, outfit).await?)
        }
        SkinCommand::Reset { who } => {
            ctx.require_account_build()?;
            let connection = chosen(minecraft, who.account.as_deref()).await?;
            worn(&minecraft.take_off_skin(connection.id).await?)
        }
    }
}

/// The number that the account may have is in the words of this program only.
fn started(synced: Result<SyncedSkins, SkinSyncError>) -> Result<SyncedSkins> {
    synced.map_err(|error| match error {
        SkinSyncError::LimitReached(_) => anyhow!("{error}"),
        error => error.into(),
    })
}

/// The change is made here already, and reaches the account with a later sync
/// if this one fails.
async fn sync_after_change(ctx: &Ctx) {
    let failed = match ctx.host.minecraft().sync_skins().await {
        Ok(synced) => synced.failed,
        Err(error) => Some(error.into()),
    };
    if let Some(error) = failed {
        ctx.out.warn(format!(
            "Not synced yet: {} `quadrantmc minecraft skin sync` tries again.",
            i18n::describe(error)
        ));
    }
}

/// What came of a sync. Part of it can have failed.
fn synced(synced: SyncedSkins, said: Option<String>) -> Result<Report> {
    let SyncedSkins {
        files,
        count,
        limit,
        failed,
    } = synced;
    let value = json!({ "files": files, "count": count, "limit": limit });
    let count = format!("Your Quadrant ID has {count} of {limit} skins.");
    let text = said.into_iter().chain([count]).collect::<Vec<_>>();
    Ok(Report::new(&value, |_| text.join("\n"))?.failing_with(failed))
}

/// The skin of this name, or of this file where two have it.
fn find(skins: &Skins, named: &str) -> Result<Skin> {
    let listed = skins.list()?;
    let found = listed
        .iter()
        .find(|skin| skin.file == named || skin.name() == named)
        .or_else(|| {
            let mut skins = listed.iter();
            skins.find(|skin| skin.name().to_lowercase() == named.to_lowercase())
        });
    found
        .cloned()
        .ok_or_else(|| anyhow!("no skin {named:?}; `quadrantmc minecraft skin list` shows them"))
}

/// The account keeps a synced skin while another file has the same picture.
fn question(skins: &[Skin], skin: &Skin) -> String {
    let is_last = skins.iter().filter(|each| each.id == skin.id).count() < 2;
    let from = if skin.is_synced && is_last {
        "this computer and your Quadrant ID"
    } else {
        "this computer"
    };
    format!("Delete the skin {} from {from}?", skin.name())
}

fn find_cape(wardrobe: &Wardrobe, named: &str) -> Result<String> {
    let capes = &wardrobe.look.capes;
    let found = capes
        .iter()
        .find(|cape| cape.id == named || cape.name.eq_ignore_ascii_case(named));
    match found {
        Some(cape) => Ok(cape.id.clone()),
        None if capes.is_empty() => bail!("this player has no capes"),
        None => {
            let names: Vec<_> = capes.iter().map(|cape| cape.name.as_str()).collect();
            bail!("no cape {named:?}; there is {}", names.join(", "))
        }
    }
}

fn describe(skin: &Skin) -> Value {
    json!({
        "file": skin.file,
        "name": skin.name(),
        "model": skin.model.name(),
        "cape": skin.cape,
        "synced": skin.is_synced,
    })
}

fn list(skins: &[Skin]) -> String {
    if skins.is_empty() {
        return "No skins yet; `quadrantmc minecraft skin add` keeps one.".to_string();
    }
    let rows: Vec<_> = skins
        .iter()
        .map(|skin| {
            let synced = if skin.is_synced { "synced" } else { "" };
            [skin.name(), skin.model.name(), synced].map(str::to_string)
        })
        .collect();
    table(["Name", "Model", "State"], &rows)
}

fn worn(wardrobe: &Wardrobe) -> Result<Report> {
    let look = &wardrobe.look;
    let capes: Vec<_> = look
        .capes
        .iter()
        .map(|cape| json!({ "id": cape.id, "name": cape.name, "worn": cape.is_worn }))
        .collect();
    let model = look.skin.as_ref().map(|skin| skin.model.name());
    let value = json!({
        "uuid": look.profile.uuid,
        "name": look.profile.name,
        "skin": wardrobe.skin.as_ref().map(describe),
        "model": model,
        "capes": capes,
        "paused": wardrobe.is_paused,
    });
    let skin = match (&wardrobe.skin, model) {
        (Some(skin), Some(model)) => format!("{}, {model}", skin.name()),
        _ => "one of the game's own".to_string(),
    };
    let all = look.capes.iter().map(|cape| cape.name.as_str());
    let all = all.collect::<Vec<_>>().join(", ");
    let rows = [
        ["player", &look.profile.name],
        ["skin", &skin],
        ["cape", look.cape().map_or("none", |cape| &cape.name)],
        ["capes", if all.is_empty() { "none" } else { &all }],
    ]
    .map(|row| row.map(str::to_string));
    Report::new(&value, |_| facts(&rows))
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use quadrant_core::account::minecraft::{
        cloud_skins::SkinId,
        skin_image::{Picture, SkinImage},
    };

    use super::*;

    #[derive(Debug, Parser)]
    struct Typed {
        #[command(subcommand)]
        command: SkinCommand,
    }

    fn typed(line: &str) -> Result<SkinCommand, clap::Error> {
        let words = std::iter::once("skin").chain(line.split(' '));
        Typed::try_parse_from(words).map(|typed| typed.command)
    }

    async fn json(ctx: &Ctx, line: &str) -> Value {
        let report = run(typed(line).unwrap(), ctx).await.unwrap();
        serde_json::from_str(&report.rendered(true).unwrap().unwrap()).unwrap()
    }

    /// A white skin.
    fn white() -> Vec<u8> {
        let picture = Picture {
            width: 64,
            height: 64,
            pixels: vec![255; 64 * 64 * 4],
        };
        picture.to_png().unwrap()
    }

    #[tokio::test]
    async fn skins_are_kept_without_an_account() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let file = dir.path().join("mine.png");
        std::fs::write(&file, white()).unwrap();

        let added = json(&ctx, &format!("add {}", file.display())).await;
        assert_eq!(added["name"], "mine");
        assert_eq!(added["model"], "classic");
        assert_eq!(added["synced"], false);
        let edited = json(&ctx, "edit MINE --name Gold --model slim").await;
        assert_eq!(
            (&edited["name"], &edited["model"]),
            (&json!("Gold"), &json!("slim"))
        );
        assert_eq!(json(&ctx, "list").await.as_array().unwrap().len(), 1);

        let gone = run(typed("delete mine --yes").unwrap(), &ctx).await;
        assert!(gone.err().unwrap().to_string().contains("no skin"));
        run(typed("delete gold --yes").unwrap(), &ctx)
            .await
            .unwrap();
        assert_eq!(json(&ctx, "list").await, json!([]));

        std::fs::write(&file, "no picture").unwrap();
        let line = format!("add {}", file.display());
        assert!(run(typed(&line).unwrap(), &ctx).await.is_err());
    }

    /// A library whose only skin, "Autumn", was synced when there was a network.
    fn with_a_synced_skin(dir: &std::path::Path) -> Ctx {
        let ctx = Ctx::in_dir(dir);
        let image = SkinImage::read(&white()).unwrap();
        let skins = ctx.host.minecraft().skins();
        skins.add("Autumn", &image, None).unwrap();
        let link = json!({ "name": "Autumn", "kept_as": "Autumn", "model": "classic" });
        let mut links = serde_json::Map::new();
        let id = serde_json::to_value(SkinId::of(&image)).unwrap();
        links.insert(id.as_str().unwrap().to_string(), link);
        let noted = json!({ "cloud": { "account": "user-1", "links": links, "removed": [] } });
        let index = skins.folder().unwrap().join("skins.json");
        std::fs::write(index, noted.to_string()).unwrap();
        ctx
    }

    #[tokio::test]
    async fn a_synced_skin_can_be_changed_without_a_network() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = with_a_synced_skin(dir.path());
        assert_eq!(json(&ctx, "list").await[0]["synced"], true);
        let listed = run(typed("list").unwrap(), &ctx).await.unwrap();
        let text = listed.rendered(false).unwrap().unwrap();
        assert_eq!(text, "Autumn\tclassic\tsynced");

        let edited = json(&ctx, "edit Autumn --name Winter").await;
        assert_eq!(
            (&edited["name"], &edited["synced"]),
            (&json!("Winter"), &json!(true))
        );
        run(typed("delete Winter --yes").unwrap(), &ctx)
            .await
            .unwrap();
        // The next sync knows what to delete.
        let index = ctx
            .host
            .minecraft()
            .skins()
            .folder()
            .unwrap()
            .join("skins.json");
        let index: Value = serde_json::from_slice(&std::fs::read(index).unwrap()).unwrap();
        assert_eq!(index["cloud"]["removed"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn the_question_names_the_account_only_when_it_loses_the_skin() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = with_a_synced_skin(dir.path());
        let skins = ctx.host.minecraft().skins();
        let asked = || {
            let listed = skins.list().unwrap();
            question(&listed, &listed[0])
        };
        let both = "Delete the skin Autumn from this computer and your Quadrant ID?";
        assert_eq!(asked(), both);
        let folder = skins.folder().unwrap();
        std::fs::copy(folder.join("Autumn.png"), folder.join("Copy.png")).unwrap();
        assert_eq!(asked(), "Delete the skin Autumn from this computer?");
    }

    #[test]
    fn a_sync_says_how_many_of_how_many() {
        let done = |failed| SyncedSkins {
            files: vec!["Autumn.png".to_string()],
            count: 2,
            limit: 3,
            failed,
        };
        let report = synced(done(None), Some("Autumn is synced.".to_string())).unwrap();
        assert_eq!(
            report.rendered(false).unwrap().unwrap(),
            "Autumn is synced.\nYour Quadrant ID has 2 of 3 skins."
        );
        let value: Value = serde_json::from_str(&report.rendered(true).unwrap().unwrap()).unwrap();
        assert_eq!(
            value,
            json!({ "files": ["Autumn.png"], "count": 2, "limit": 3 })
        );
        let out = crate::output::Output {
            json: false,
            quiet: true,
            remarks: None,
        };
        let partly = synced(done(Some(anyhow!("one picture is missing"))), None).unwrap();
        assert!(out.print(partly).is_err());

        let full = started(Err(SkinSyncError::LimitReached(3))).unwrap_err();
        assert!(i18n::describe(full).contains("up to 3 skins"));
        let older = started(Err(SkinSyncError::Unavailable)).unwrap_err();
        assert_eq!(i18n::describe(older), "This server can't sync skins yet.");
    }

    #[test]
    fn a_change_has_to_be_said() {
        for wrong in ["wear", "edit x", "add", "unsync"] {
            assert!(typed(wrong).is_err(), "{wrong}");
        }
        for right in [
            "wear x",
            "wear --cape none",
            "edit x --model slim",
            "sync",
            "sync x",
        ] {
            assert!(typed(right).is_ok(), "{right}");
        }
    }
}
