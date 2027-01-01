//! The Minecraft accounts connected to the Quadrant ID. Connecting one is left
//! to the app.

mod skin;

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use quadrant_core::{
    account::minecraft::{
        Connection, MinecraftError, Protection, offline_name::OfflineName, xbox::Profile,
    },
    error::is_unreachable,
};
use quadrant_host::minecraft::{ConnectedAccount, Minecraft, MinecraftStatus};
use uuid::Uuid;

use crate::{
    Ctx,
    look::facts,
    output::{Report, confirm, date},
};

#[derive(Debug, Subcommand)]
pub enum MinecraftCommand {
    /// Show the connected Minecraft accounts.
    Status,
    /// Play as this account wherever no other one is chosen, on every computer.
    Default {
        /// Its name or an id that `status` shows.
        account: String,
    },
    /// Disconnect an account for every computer and delete its saved sign-in.
    Disconnect {
        /// Its name or an id that `status` shows. It can be left out when there
        /// is only one.
        account: Option<String>,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Names of your own to play offline with on this computer. They need a
    /// connected account that owns the game.
    #[command(subcommand)]
    OfflineName(OfflineNameCommand),
    /// Keep skins on this computer or on all of them, and change what your
    /// players wear.
    #[command(subcommand)]
    Skin(skin::SkinCommand),
}

#[derive(Debug, Subcommand)]
pub enum OfflineNameCommand {
    /// Show the names.
    List,
    /// Add a name, which `instance play --account` and `instance set --account`
    /// then take.
    Add {
        /// 3 to 16 letters (A to Z), digits or underscores.
        name: String,
    },
    /// Remove a name. Your worlds keep what that player has in them.
    Remove { name: String },
}

async fn offline_name(command: OfflineNameCommand, minecraft: &Minecraft) -> Result<Report> {
    match command {
        OfflineNameCommand::List => {
            let names = minecraft.offline_names()?.into_iter();
            let names: Vec<_> = names.map(|player| player.name).collect();
            Report::new(&names, |names| match names.is_empty() {
                true => "There are no offline names.".to_string(),
                false => names.join("\n"),
            })
        }
        OfflineNameCommand::Add { name } => {
            let Some(offline) = OfflineName::new(&name) else {
                bail!("a name has 3 to 16 letters (A to Z), digits or underscores");
            };
            minecraft.add_offline_name(offline).await?;
            Ok(Report::message(format!(
                "Added {name}. Play with `quadrantmc instance play ID --account {name}`."
            )))
        }
        OfflineNameCommand::Remove { name } => {
            let names = minecraft.offline_names()?;
            let player = called_so(names, &name)
                .ok_or_else(|| anyhow!("there is no offline name {name:?}"))?;
            minecraft.remove_offline_name(player.uuid)?;
            Ok(Report::message(format!("Removed {}.", player.name)))
        }
    }
}

fn called_so(players: Vec<Profile>, name: &str) -> Option<Profile> {
    let mut players = players.into_iter();
    players.find(|player| player.name.eq_ignore_ascii_case(name))
}

/// Everybody who can play offline here, under a name of an account or not.
pub fn known_offline(minecraft: &Minecraft) -> Vec<Profile> {
    let mut players = minecraft.offline_players();
    // A keyring that can't be read has no accounts either.
    players.extend(minecraft.offline_names().unwrap_or_default());
    players
}

pub async fn run(command: MinecraftCommand, ctx: &Ctx) -> Result<Report> {
    let minecraft = ctx.host.minecraft();
    match command {
        MinecraftCommand::Skin(command) => return skin::run(command, ctx).await,
        _ => ctx.require_account_build()?,
    }
    if let MinecraftCommand::OfflineName(command) = command {
        return offline_name(command, minecraft).await;
    }
    let status = minecraft.status().await?;
    match command {
        MinecraftCommand::Skin(_) | MinecraftCommand::OfflineName(_) | MinecraftCommand::Status => {
            Report::new(&status, describe)
        }
        MinecraftCommand::Default { account } => {
            let connection = named(&status, &account)?;
            minecraft.make_default(connection.id).await?;
            let name = called(connection);
            Ok(Report::message(format!("{name} is the default now.")))
        }
        MinecraftCommand::Disconnect { account, yes } => {
            let connection = match &account {
                Some(account) => named(&status, account)?,
                None => only(&status)?,
            };
            let name = called(connection);
            confirm(
                &format!(
                    "Disconnect {name}? None of your computers can start a new Minecraft session with it until you connect it again."
                ),
                yes,
            )?;
            minecraft.disconnect(connection.id).await?;
            Ok(Report::message(format!("Disconnected {name}.")))
        }
    }
}

fn called(connection: &Connection) -> String {
    match &connection.name {
        Some(name) => name.clone(),
        None => format!("the account {}", connection.id),
    }
}

/// The connection of the account with this name, or with this id of either
/// kind. A name that isn't known yet leaves the id.
fn named<'a>(status: &'a MinecraftStatus, account: &str) -> Result<&'a Connection> {
    let is_it = |connection: &&Connection| {
        connection
            .name
            .as_ref()
            .is_some_and(|name| name.eq_ignore_ascii_case(account))
            || account
                .parse()
                .is_ok_and(|id: Uuid| connection.id.0 == id || connection.uuid == Some(id))
    };
    let mut connections = status.accounts.iter().map(|account| &account.connection);
    connections.find(is_it).ok_or_else(|| {
        anyhow!(
            "no Minecraft account {account:?} is connected; `quadrantmc minecraft status` shows them"
        )
    })
}

fn only(status: &MinecraftStatus) -> Result<&Connection> {
    match &status.accounts[..] {
        [] => Err(MinecraftError::NotConnected.into()),
        [account] => Ok(&account.connection),
        _ => bail!("name the account; `quadrantmc minecraft status` shows them"),
    }
}

/// The connection an option names, or the default one.
async fn chosen(minecraft: &Minecraft, account: Option<&str>) -> Result<Connection> {
    let status = minecraft.status().await?;
    match (account, status.accounts.first()) {
        (Some(account), _) => named(&status, account).cloned(),
        (None, Some(default)) => Ok(default.connection.clone()),
        (None, None) => Err(MinecraftError::NotConnected.into()),
    }
}

/// The id of the Minecraft account or the offline name called `account`. Those who can play
/// offline are known here, so that takes no network.
pub async fn find_player(minecraft: &Minecraft, account: &str) -> Result<Uuid> {
    if let Ok(uuid) = account.parse() {
        return Ok(uuid);
    }
    if let Some(player) = called_so(known_offline(minecraft), account) {
        return Ok(player.uuid);
    }
    let status = match minecraft.status().await {
        Err(MinecraftError::Failed(error)) if is_unreachable(&error) => {
            bail!("{account} hasn't played on this computer yet, and the server can't be reached")
        }
        status => status?,
    };
    let connection = named(&status, account)?;
    connection.uuid.ok_or_else(|| {
        anyhow!("that account has no name yet; play with it once, or check it in the Quadrant app")
    })
}

fn describe(status: &MinecraftStatus) -> String {
    if status.accounts.is_empty() {
        return if status.enabled {
            "No Minecraft account is connected. Connect one in the Quadrant app."
        } else {
            "Minecraft accounts are not available on this server."
        }
        .to_string();
    }
    let mut text: Vec<_> = status.accounts.iter().map(describe_one).collect();
    if !status.enabled {
        text.push("Minecraft accounts are turned off on this server at the moment.".to_string());
    }
    text.join("\n\n")
}

fn describe_one(account: &ConnectedAccount) -> String {
    let connection = &account.connection;
    let password = match connection.protection {
        Protection::Server => "off",
        Protection::Password if account.password_needed => "on, needed on this computer",
        Protection::Password => "on",
    };
    let name = connection.name.as_deref().unwrap_or("not known yet");
    let uuid = connection.uuid.map(|uuid| uuid.to_string());
    let mut rows = vec![
        ["name", name],
        ["uuid", uuid.as_deref().unwrap_or("not known yet")],
        ["connection", &connection.id.to_string()],
        ["password", password],
        ["connected", &date(connection.connected_at)],
    ]
    .into_iter()
    .map(|row| row.map(str::to_string))
    .collect::<Vec<_>>();
    if connection.is_default {
        rows.insert(1, ["default", "yes"].map(str::to_string));
    }
    let mut text = facts(&rows);
    if connection.needs_reconnect {
        text.push_str(
            "\nMicrosoft no longer accepts the saved sign-in. Connect it again in the Quadrant app.",
        );
    }
    text
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use quadrant_core::account::minecraft::ConnectionId;

    use super::*;

    fn connection(id: u128, name: Option<&str>) -> Connection {
        Connection {
            id: ConnectionId(Uuid::from_u128(id)),
            is_default: id == 1,
            protection: Protection::Password,
            revision: 1,
            needs_reconnect: false,
            uuid: name.map(|_| Uuid::from_u128(id + 100)),
            name: name.map(str::to_string),
            connected_at: DateTime::UNIX_EPOCH,
        }
    }

    fn status(connections: Vec<Connection>) -> MinecraftStatus {
        let accounts = connections.into_iter().map(|connection| ConnectedAccount {
            connection,
            password_needed: false,
        });
        MinecraftStatus {
            enabled: true,
            accounts: accounts.collect(),
        }
    }

    #[test]
    fn the_status_says_what_the_user_has_to_do() {
        assert!(describe(&status(Vec::new())).contains("Connect one"));
        let unavailable = MinecraftStatus {
            enabled: false,
            ..status(Vec::new())
        };
        assert!(describe(&unavailable).contains("not available"));

        let mut both = status(vec![
            connection(1, Some("Notch")),
            connection(2, Some("jeb_")),
        ]);
        let text = describe(&both);
        assert!(text.contains("Notch") && text.contains("jeb_"), "{text}");
        assert_eq!(text.matches("default").count(), 1, "{text}");
        assert!(!text.contains("needed"), "{text}");

        both.accounts[1].password_needed = true;
        assert!(describe(&both).contains("needed on this computer"));
        both.accounts[1].connection.needs_reconnect = true;
        assert!(describe(&both).contains("Connect it again"));
    }

    #[test]
    fn an_account_goes_by_its_name_and_both_ids() {
        let both = status(vec![connection(1, Some("Notch")), connection(2, None)]);
        let found = |account: &str| named(&both, account).ok().map(|found| found.id.0.as_u128());
        assert_eq!(found("notch"), Some(1));
        assert_eq!(found(&Uuid::from_u128(101).to_string()), Some(1));
        assert_eq!(found(&Uuid::from_u128(2).to_string()), Some(2));
        assert_eq!(found("jeb_"), None);

        assert!(only(&both).is_err(), "it has to be named");
        let one = status(vec![connection(1, None)]);
        assert_eq!(only(&one).unwrap().id.0.as_u128(), 1);
        assert!(only(&status(Vec::new())).is_err());
    }
}
