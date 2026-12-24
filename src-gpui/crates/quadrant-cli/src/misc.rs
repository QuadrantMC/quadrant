use anyhow::Result;
use clap::Subcommand;

use crate::{
    Ctx,
    output::{Report, table},
};

pub async fn versions() -> Result<Report> {
    let versions = quadrant_core::providers::get_versions().await?;
    Report::new(&versions, |versions| {
        versions
            .iter()
            .map(|version| version.version.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

pub async fn news() -> Result<Report> {
    let articles = quadrant_core::rss::get_news().await?;
    Report::new(&articles, |articles| {
        articles
            .iter()
            .map(|article| {
                let marker = if article.new { " (new)" } else { "" };
                format!(
                    "{}{marker}\n{}  {}\n{}",
                    article.title,
                    article.date.format("%Y-%m-%d"),
                    article.link,
                    article.plain_summary()
                )
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    })
}

#[derive(Debug, Subcommand)]
pub enum TelemetryCommand {
    /// Show the telemetry payload this installation would send.
    Info,
    /// Send telemetry now, if `collectUserData` is on.
    Send,
    /// Ask the server to delete this installation's telemetry.
    Remove,
}

pub async fn telemetry(command: TelemetryCommand, ctx: &Ctx) -> Result<Report> {
    match command {
        TelemetryCommand::Info => {
            let info = ctx.host.get_telemetry_info().await?;
            let hardware_id = info.hardware_id.clone();
            Report::new(&info, |info| {
                table(&[
                    ["version".to_string(), info.version.clone()],
                    ["os".to_string(), info.os.clone()],
                    ["country".to_string(), info.country.clone()],
                    ["modrinthUsage".to_string(), info.modrinth_usage.to_string()],
                    [
                        "curseforgeUsage".to_string(),
                        info.curseforge_usage.to_string(),
                    ],
                    ["hardwareId".to_string(), hardware_id.clone()],
                    [
                        "dashboard".to_string(),
                        format!("https://usequadrant.dev/usage/{hardware_id}"),
                    ],
                ])
            })
        }
        TelemetryCommand::Send => {
            ctx.require_api_key()?;
            ctx.host.send_telemetry().await?;
            Ok(Report::message("Telemetry sent."))
        }
        TelemetryCommand::Remove => {
            ctx.require_api_key()?;
            ctx.host.remove_telemetry().await?;
            Ok(Report::message("Telemetry removed."))
        }
    }
}
