//! The screenshots of an instance.

use anyhow::Result;
use clap::Subcommand;
use quadrant_core::launcher::screenshots::ScreenshotDay;

use crate::{
    Ctx,
    content::format_size,
    deleted::report_deleted,
    instance::find,
    look::table,
    output::{Report, confirm},
};

#[derive(Debug, Subcommand)]
pub enum ScreenshotCommand {
    /// List the screenshots of an instance by day, the newest first.
    List { instance: String },
    /// Delete screenshots. They can be put back for 30 days.
    Delete {
        instance: String,
        #[arg(required = true)]
        files: Vec<String>,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
}

pub async fn run(command: ScreenshotCommand, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    match command {
        ScreenshotCommand::List { instance } => {
            let id = find(launcher, &instance)?;
            let days = launcher.screenshots(&id).await?;
            Report::new(&days, |days| list(days))
        }
        ScreenshotCommand::Delete {
            instance,
            files,
            yes,
        } => {
            let id = find(launcher, &instance)?;
            confirm(&format!("Delete {} of {id}?", files.join(", ")), yes)?;
            let done = launcher.delete_screenshots(&id, files).await?;
            report_deleted(done, ["screenshot", "screenshots"], <[_]>::to_vec, ctx)
        }
    }
}

fn list(days: &[ScreenshotDay]) -> String {
    if days.is_empty() {
        return "No screenshots yet.".to_string();
    }
    let days = days.iter().map(|day| {
        let rows: Vec<_> = day
            .screenshots
            .iter()
            .map(|shot| {
                let size = shot.dimensions;
                [
                    format!("  {}", shot.file_name),
                    size.map_or("?".to_string(), |(wide, high)| format!("{wide}x{high}")),
                    format_size(shot.size),
                ]
            })
            .collect();
        format!(
            "{}\n{}",
            day.day,
            table(["File", "Size in pixels", "Size"], &rows)
        )
    });
    days.collect::<Vec<_>>().join("\n")
}
