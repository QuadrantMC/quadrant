//! `open`, which acts on a link the way the desktop app does when the OS
//! hands one to it.

use anyhow::{Result, anyhow, bail};
use clap::Args;
use quadrant_core::{
    links::{Link, ModLink},
    models::ModLoader,
};

use crate::{
    Ctx, account, args,
    modpack::{self, ModpackCommand},
    mods,
    output::Report,
};

#[derive(Debug, Args)]
pub struct OpenArgs {
    /// A curseforge://, modrinth:// or quadrantnext:// link, or a
    /// https://usequadrant.dev/modpack/<code> share link.
    url: String,
    /// For mod links: the modpack to install into.
    #[arg(long)]
    modpack: Option<String>,
    /// For mod links: the Minecraft version to install for.
    #[arg(long)]
    version: Option<String>,
    /// For mod links: the mod loader to install for.
    #[arg(long, value_parser = args::loader)]
    loader: Option<ModLoader>,
    /// For modpack links: install under a different name.
    #[arg(long)]
    name: Option<String>,
    /// For modpack links: replace a local modpack with the same name without
    /// asking.
    #[arg(long, short)]
    yes: bool,
}

pub async fn open(link: OpenArgs, ctx: &Ctx) -> Result<Report> {
    let asked =
        Link::parse(&link.url).map_err(|error| anyhow!("{:?} is not a link: {error}", link.url))?;
    match asked {
        Link::Mod(ModLink {
            source,
            id,
            file_id,
        }) => {
            mods::install(
                ctx,
                mods::InstallArgs {
                    mods: mods::ModRefs {
                        ids: vec![id],
                        source: Some(source),
                    },
                    modpack: link.modpack,
                    version: link.version,
                    loader: link.loader,
                    file_id,
                    location: None,
                    with_deps: false,
                    without_deps: false,
                    dry_run: false,
                },
            )
            .await
        }
        Link::SharedModpack(code) => modpack::import(ctx, &code, link.name, link.yes).await,
        Link::LocalModpack(name) => {
            let no_details = false;
            modpack::run(ModpackCommand::Show { name, no_details }, ctx).await
        }
        Link::SignIn(link) => account::login_from_link(ctx, link).await,
        Link::Play(_) if ctx.host.shows_play_together() => {
            bail!("playing together is in the app; open this link with Quadrant")
        }
        Link::Unsupported => bail!("Quadrant can't open this kind of link"),
        Link::Play(_) | Link::Foreign => bail!("not a Quadrant, CurseForge or Modrinth link"),
    }
}

#[cfg(all(test, feature = "launcher"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_link_into_a_world_belongs_to_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let refusal = async |features: &[&str]| {
            let link = OpenArgs {
                url: "quadrantnext://play?code=01ABCDEFGH".to_string(),
                modpack: None,
                version: None,
                loader: None,
                name: None,
                yes: false,
            };
            let ctx = Ctx::showing(features, dir.path());
            open(link, &ctx).await.err().unwrap().to_string()
        };
        assert!(
            refusal(&["launcher", "social"])
                .await
                .contains("not a Quadrant")
        );
        let refusal = refusal(&["launcher", "social", "p2p"]).await;
        assert!(refusal.contains("open this link with Quadrant"));
    }
}
