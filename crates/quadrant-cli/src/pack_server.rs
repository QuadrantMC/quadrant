//! The server that a modpack is for.

use anyhow::Result;
use quadrant_core::models::PackServer;
#[cfg(feature = "launcher")]
use {
    crate::{hidden::Feature, output::Report},
    clap::Args,
    quadrant_host::launcher::InstanceInfo,
};

use crate::{Ctx, modpack::find_modpack};

#[cfg(feature = "launcher")]
#[derive(Debug, Args)]
pub struct ServerArgs {
    name: String,
    /// The address that whoever has the modpack joins: a host, with `:port` if it
    /// isn't the usual one.
    #[arg(long, value_name = "ADDRESS")]
    set: Option<String>,
    /// What to call the server [default: what it is called, or its address]
    #[arg(long = "name", value_name = "NAME", requires = "set")]
    title: Option<String>,
    /// Have the modpack be for no server. The games that have it in their list
    /// keep it there.
    #[arg(long, conflicts_with = "set")]
    remove: bool,
}

#[cfg(feature = "launcher")]
pub async fn run(args: ServerArgs, ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    Feature::Launcher.require(host).await?;
    let now = find_modpack(host, &args.name).await?.server;
    if args.remove {
        host.set_modpack_server(&args.name, None).await?;
        return Ok(Report::message(format!("{} is for no server.", args.name)));
    }
    let server = match &args.set {
        Some(address) => {
            let title = args.title.as_deref();
            let title = title.or_else(|| {
                let now = now.as_ref()?;
                (now.name() != now.address()).then(|| now.name())
            });
            let server = PackServer::new(title.unwrap_or_default(), address)?;
            host.set_modpack_server(&args.name, Some(server.clone()))
                .await?;
            Some(server)
        }
        None => now,
    };
    Report::new(&server, |server| match server {
        Some(server) => format!("{} is for {}.", args.name, in_words(server)),
        None => format!("{} is for no server.", args.name),
    })
}

/// A server by its name and address.
pub fn in_words(server: &PackServer) -> String {
    if server.name() == server.address() {
        format!("the server {}", server.address())
    } else {
        format!("the server {} ({})", server.name(), server.address())
    }
}

/// Says that the address of `modpack`'s server goes to whoever gets it.
pub async fn note_shared(ctx: &Ctx, modpack: &str) -> Result<()> {
    let server = find_modpack(&ctx.host, modpack).await?.server;
    if let Some(server) = server.filter(|_| ctx.host.shows_launcher()) {
        ctx.out.note(format!(
            "This includes {}. --without-server leaves it out.",
            in_words(&server)
        ));
    }
    Ok(())
}

/// Shows the address that comes with a modpack.
pub fn note_received(ctx: &Ctx, server: Option<&PackServer>) {
    if let Some(server) = server.filter(|_| ctx.host.shows_launcher()) {
        ctx.out.note(format!(
            "This modpack is for {}. It goes into the game's list of servers, and nothing joins it by itself.",
            in_words(server)
        ));
    }
}

/// The address of the server of the modpack that the instance has.
#[cfg(feature = "launcher")]
pub async fn to_join(ctx: &Ctx, instance: &InstanceInfo) -> Result<String> {
    let missing = || {
        anyhow::anyhow!(
            "its modpack is for no server; `quadrantmc modpack server NAME --set ADDRESS` names one"
        )
    };
    let modpack = instance.modpack.as_deref().ok_or_else(missing)?;
    let server = find_modpack(&ctx.host, modpack).await?.server;
    Ok(server.ok_or_else(missing)?.address().to_string())
}

#[cfg(all(test, feature = "launcher", unix))]
mod tests {
    use quadrant_core::models::ModLoader;

    use super::*;
    use crate::{Cli, dispatch};

    #[tokio::test]
    async fn a_modpack_gets_a_server_keeps_its_name_and_loses_it() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let host = &ctx.host;
        host.create_modpack("Isles".to_string(), "1.21.1".to_string(), ModLoader::Fabric)
            .await
            .unwrap();
        let run = async |words: &str| {
            let words = format!("quadrantmc modpack {words}");
            let words = words.split_whitespace();
            let command = <Cli as clap::Parser>::try_parse_from(words)?.command;
            dispatch(command, &ctx).await
        };
        let server = async || {
            let server = find_modpack(host, "Isles").await.unwrap().server?;
            Some((server.name().to_string(), server.address().to_string()))
        };
        run("server Isles").await.unwrap();
        run("server Isles --set 10.0.0.7 --name Ours")
            .await
            .unwrap();
        run("server Isles --set play.example.net").await.unwrap();
        let ours = ("Ours".to_string(), "play.example.net".to_string());
        assert_eq!(server().await, Some(ours.clone()));
        for wrong in [
            "server Isles --set a/b",
            "server Isles --name Theirs",
            "server Isles --set a.example --remove",
            "server Nothing --set a.example",
        ] {
            assert!(run(wrong).await.is_err(), "{wrong}");
        }
        assert_eq!(server().await, Some(ours));
        run("server Isles --remove").await.unwrap();
        assert_eq!(server().await, None);
    }
}
