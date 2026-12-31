//! The skins kept on this computer, and what the players wear.

use std::path::PathBuf;

use anyhow::{Context as _, Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use quadrant_core::account::minecraft::{
    skin_image::SkinModel,
    skins::{Skin, SkinChange, Skins},
};
use quadrant_host::minecraft::{Outfit, Wardrobe};
use serde_json::{Value, json};

use super::chosen;
use crate::{
    Ctx,
    output::{Report, confirm, table},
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
    /// Delete a skin from this computer. Whoever wears it goes on to.
    Delete {
        skin: String,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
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
            let skin = skins.change(&find(skins, &skin)?.file, change)?;
            Report::new(&describe(&skin), |_| list(std::slice::from_ref(&skin)))
        }
        SkinCommand::Delete { skin, yes } => {
            let skin = find(skins, &skin)?;
            let name = skin.name();
            confirm(&format!("Delete the skin {name} from this computer?"), yes)?;
            skins.delete(&skin.file)?;
            Ok(Report::message(format!("Deleted {name}.")))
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
                Some(skin) => Some(find(skins, &skin)?.file),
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
    })
}

fn list(skins: &[Skin]) -> String {
    if skins.is_empty() {
        return "No skins yet; `quadrantmc minecraft skin add` keeps one.".to_string();
    }
    let rows: Vec<_> = skins
        .iter()
        .map(|skin| [skin.name(), skin.model.name()].map(str::to_string))
        .collect();
    table(&rows)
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
    Report::new(&value, |_| table(&rows))
}

#[cfg(test)]
mod tests {
    use clap::Parser;
    use quadrant_core::account::minecraft::skin_image::Picture;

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

    #[tokio::test]
    async fn skins_are_kept_without_an_account() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let png = Picture {
            width: 64,
            height: 64,
            pixels: vec![255; 64 * 64 * 4],
        };
        let file = dir.path().join("mine.png");
        std::fs::write(&file, png.to_png().unwrap()).unwrap();

        let added = json(&ctx, &format!("add {}", file.display())).await;
        assert_eq!(added["name"], "mine");
        assert_eq!(added["model"], "classic");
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

    #[test]
    fn a_change_has_to_be_said() {
        for wrong in ["wear", "edit x", "add"] {
            assert!(typed(wrong).is_err(), "{wrong}");
        }
        for right in ["wear x", "wear --cape none", "edit x --model slim"] {
            assert!(typed(right).is_ok(), "{right}");
        }
    }
}
