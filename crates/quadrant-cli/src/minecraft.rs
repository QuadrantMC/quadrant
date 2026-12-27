//! The Minecraft account connected to the Quadrant ID. Connecting one is left
//! to the app.

use anyhow::Result;
use clap::Subcommand;
use quadrant_core::account::minecraft::Protection;
use quadrant_host::minecraft::MinecraftStatus;

use crate::{
    Ctx,
    output::{Report, confirm, date, table},
};

#[derive(Debug, Subcommand)]
pub enum MinecraftCommand {
    /// Show the connected Minecraft account.
    Status,
    /// Disconnect it for every computer and delete the saved sign-in.
    Disconnect {
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
}

pub async fn run(command: MinecraftCommand, ctx: &Ctx) -> Result<Report> {
    ctx.require_account_build()?;
    let minecraft = ctx.host.minecraft();
    match command {
        MinecraftCommand::Status => Report::new(&minecraft.status().await?, describe),
        MinecraftCommand::Disconnect { yes } => {
            confirm(
                "Disconnect the Minecraft account? None of your computers can start a new Minecraft session with it until you connect it again.",
                yes,
            )?;
            minecraft.disconnect().await?;
            Ok(Report::message("Disconnected the Minecraft account."))
        }
    }
}

fn describe(status: &MinecraftStatus) -> String {
    let Some(connection) = &status.connection else {
        return if status.enabled {
            "No Minecraft account is connected. Connect one in the Quadrant app."
        } else {
            "Minecraft accounts are not available on this server."
        }
        .to_string();
    };
    let password = match connection.protection {
        Protection::Server => "off",
        Protection::Password if status.password_needed => "on, needed on this computer",
        Protection::Password => "on",
    };
    let mut rows = vec![
        [
            "name",
            connection.name.as_deref().unwrap_or("not known yet"),
        ],
        [
            "uuid",
            connection.uuid.as_deref().unwrap_or("not known yet"),
        ],
        ["password", password],
    ]
    .into_iter()
    .map(|row| row.map(str::to_string))
    .collect::<Vec<_>>();
    rows.push(["connected".to_string(), date(connection.connected_at)]);
    let mut text = table(&rows);
    if connection.needs_reconnect {
        text.push_str(
            "\n\nMicrosoft no longer accepts the saved sign-in. Connect it again in the Quadrant app.",
        );
    }
    if !status.enabled {
        text.push_str("\n\nMinecraft accounts are turned off on this server at the moment.");
    }
    text
}

#[cfg(test)]
mod tests {
    use chrono::DateTime;
    use quadrant_core::account::minecraft::Connection;

    use super::*;

    fn status(connection: Option<Connection>) -> MinecraftStatus {
        MinecraftStatus {
            enabled: true,
            connection,
            password_needed: false,
        }
    }

    #[test]
    fn the_status_says_what_the_user_has_to_do() {
        assert!(describe(&status(None)).contains("Connect one"));
        let unavailable = MinecraftStatus {
            enabled: false,
            ..status(None)
        };
        assert!(describe(&unavailable).contains("not available"));

        let connection = Connection {
            protection: Protection::Password,
            revision: 1,
            needs_reconnect: false,
            uuid: None,
            name: Some("Notch".to_string()),
            connected_at: DateTime::UNIX_EPOCH,
        };
        let connected = status(Some(connection.clone()));
        let text = describe(&connected);
        assert!(text.contains("Notch"), "{text}");
        assert!(!text.contains("needed"), "{text}");

        let locked = MinecraftStatus {
            password_needed: true,
            ..connected
        };
        assert!(describe(&locked).contains("needed on this computer"));
        let refused = Connection {
            needs_reconnect: true,
            ..connection
        };
        assert!(describe(&status(Some(refused))).contains("Connect it again"));
    }
}
