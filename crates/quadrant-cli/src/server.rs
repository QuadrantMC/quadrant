//! The servers of an instance.

use anyhow::{Result, anyhow};
use clap::Subcommand;
use futures::{StreamExt as _, stream};
use quadrant_core::launcher::servers::{
    Server, ServerRow,
    ping::{ServerStatus, ping},
};
use quadrant_host::launcher::Launcher;
use serde::Serialize;

use crate::{Ctx, instance::find, look::table, output::Report};

/// How many servers are asked at once.
const AT_ONCE: usize = 8;

#[derive(Debug, Subcommand)]
pub enum ServerCommand {
    /// List the servers of an instance in the order of the game.
    List {
        instance: String,
        /// Ask each how many play there.
        #[arg(long)]
        ping: bool,
    },
    /// Add a server at the end.
    Add {
        instance: String,
        /// A host, with `:port` if it isn't the usual one.
        address: String,
        /// What to call it [default: its address]
        #[arg(long)]
        name: Option<String>,
    },
    /// Change the name or the address of a server.
    #[command(group(clap::ArgGroup::new("change").required(true).multiple(true)))]
    Edit {
        instance: String,
        /// Its number in the list.
        number: usize,
        #[arg(long, group = "change")]
        name: Option<String>,
        #[arg(long, group = "change")]
        address: Option<String>,
    },
    /// Move a server to another place in the list.
    Move {
        instance: String,
        number: usize,
        /// The number it gets.
        to: usize,
    },
    /// Remove a server from the list.
    Remove { instance: String, number: usize },
    /// Ask any server how many play there.
    Ping { address: String },
}

/// A server and how it is, if that was asked.
#[derive(Serialize)]
struct Row {
    #[serde(flatten)]
    server: Server,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<ServerStatus>,
}

pub async fn run(command: ServerCommand, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    match command {
        ServerCommand::List { instance, ping } => {
            let id = find(launcher, &instance)?;
            let servers = launcher.servers(&id).await?.into_iter();
            let rows: Vec<_> = stream::iter(servers.map(|server| describe(server, ping)))
                .buffered(AT_ONCE)
                .collect()
                .await;
            Report::new(&rows, |rows| list(rows, ping))
        }
        ServerCommand::Add {
            instance,
            address,
            name,
        } => {
            let id = find(launcher, &instance)?;
            let name = name.unwrap_or_default();
            launcher.add_server(&id, &name, &address).await?;
            Ok(Report::message(format!("Added {address}.")))
        }
        ServerCommand::Edit {
            instance,
            number,
            name,
            address,
        } => {
            let id = find(launcher, &instance)?;
            let (row, server) = numbered(launcher, &id, number).await?;
            let name = name.unwrap_or(server.name);
            let address = address.unwrap_or(server.address);
            launcher.edit_server(&id, row, &name, &address).await?;
            Ok(Report::message(format!("{number} is {name}, {address}.")))
        }
        ServerCommand::Move {
            instance,
            number,
            to,
        } => {
            let id = find(launcher, &instance)?;
            let (row, server) = numbered(launcher, &id, number).await?;
            let place = to.saturating_sub(1);
            launcher.reorder_server(&id, row, place).await?;
            Ok(Report::message(format!("Moved {}.", server.name)))
        }
        ServerCommand::Remove { instance, number } => {
            let id = find(launcher, &instance)?;
            let (row, server) = numbered(launcher, &id, number).await?;
            launcher.remove_server(&id, row).await?;
            Ok(Report::message(format!(
                "Removed {}, {}.",
                server.name, server.address
            )))
        }
        ServerCommand::Ping { address } => {
            let status = ping(&address).await?;
            Report::new(&status, in_words)
        }
    }
}

async fn describe(server: Server, asks: bool) -> Row {
    let status = match asks {
        true => ping(&server.address).await.ok(),
        false => None,
    };
    Row { server, status }
}

async fn numbered(launcher: &Launcher, id: &str, number: usize) -> Result<(ServerRow, Server)> {
    let servers = launcher.servers(id).await?.into_iter();
    let found = servers.enumerate().find(|(index, _)| index + 1 == number);
    let (index, server) = found
        .ok_or_else(|| anyhow!("{id} has no server {number}; see `quadrantmc server list {id}`"))?;
    let address = server.address.clone();
    Ok((ServerRow { index, address }, server))
}

fn list(rows: &[Row], asked: bool) -> String {
    if rows.is_empty() {
        return "No servers yet.".to_string();
    }
    let rows: Vec<_> = rows
        .iter()
        .enumerate()
        .map(|(index, row)| {
            let status = match &row.status {
                Some(status) => in_words(status),
                None if asked => "no answer".to_string(),
                None => String::new(),
            };
            [
                (index + 1).to_string(),
                row.server.name.clone(),
                row.server.address.clone(),
                status,
            ]
        })
        .collect();
    table(["Number", "Name", "Address", "State"], &rows)
}

fn in_words(status: &ServerStatus) -> String {
    let players = status
        .players
        .map(|(now, most)| format!("{now} of {most} players"));
    let ping = Some(format!("{} ms", status.milliseconds));
    let parts = [players, status.version.clone(), ping];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn servers_go_by_their_numbers() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        crate::world::tests::instance(&ctx, "Isles", "1.20.1");
        let instance = || "Isles".to_string();
        let text = async |command| {
            let report = run(command, &ctx).await?;
            Ok::<_, anyhow::Error>(report.rendered(false)?.unwrap_or_default())
        };
        for address in ["one.example", "two.example"] {
            let add = ServerCommand::Add {
                instance: instance(),
                address: address.to_string(),
                name: None,
            };
            text(add).await.unwrap();
        }
        let shift = ServerCommand::Move {
            instance: instance(),
            number: 2,
            to: 1,
        };
        text(shift).await.unwrap();
        let edit = ServerCommand::Edit {
            instance: instance(),
            number: 1,
            name: Some("Two".to_string()),
            address: None,
        };
        text(edit).await.unwrap();
        let remove = |number| ServerCommand::Remove {
            instance: instance(),
            number,
        };
        text(remove(2)).await.unwrap();
        assert!(text(remove(2)).await.is_err());
        let list = ServerCommand::List {
            instance: instance(),
            ping: false,
        };
        assert_eq!(text(list).await.unwrap(), "1\tTwo\ttwo.example\t");
    }
}
