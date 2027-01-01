//! Where the instances are, and moving them.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Result, bail};
use clap::Args;
use quadrant_core::{launcher::instance::MovePlan, models::Transfer};
use serde_json::json;

use crate::{
    Ctx,
    output::{Report, confirm},
};

#[derive(Debug, Args)]
pub struct FolderArgs {
    /// Move all instances here, or into `instances` in it if it isn't empty.
    path: Option<PathBuf>,
    /// Move them back to where they are by default.
    #[arg(long, conflicts_with = "path")]
    reset: bool,
    /// Don't ask for confirmation.
    #[arg(long, short)]
    yes: bool,
}

pub async fn run(args: FolderArgs, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    let picked = match (args.path, args.reset) {
        (Some(path), _) => std::path::absolute(path)?,
        (None, true) => launcher.default_instances_folder().to_path_buf(),
        (None, false) => return placed(&launcher.instances_folder()?),
    };
    if picked == launcher.instances_folder()? {
        return placed(&picked);
    }
    let plan = launcher.plan_move(picked.clone()).await?;
    if !plan.fits() {
        bail!(
            "there isn't enough room in {} for {}",
            plan.to.display(),
            size(plan.bytes)
        );
    }
    confirm(&question(&plan), args.yes)?;

    let goes_on = Arc::new(AtomicBool::new(true));
    let asked = goes_on.clone();
    let report = move |_: Transfer| asked.load(Ordering::Relaxed);
    let moving = launcher.move_instances(picked, report);
    tokio::pin!(moving);
    let moved = tokio::select! {
        moved = &mut moving => moved?,
        interrupted = crate::output::interrupted() => {
            interrupted?;
            ctx.out.note("Stopping. The instances stay where they are.");
            goes_on.store(false, Ordering::Relaxed);
            moving.await?
        }
    };
    let Some(moved) = moved else {
        bail!("nothing was moved");
    };
    Report::new(&json!({"folder": moved.to, "old": moved.old}), |_| {
        let to = format!("The instances are in {} now.", moved.to.display());
        match &moved.old {
            Some(old) => format!(
                "{to} The old ones are in {}, which can be deleted.",
                old.display()
            ),
            None => to,
        }
    })
}

fn placed(folder: &Path) -> Result<Report> {
    Report::new(&json!({"folder": folder}), |_| folder.display().to_string())
}

fn question(plan: &MovePlan) -> String {
    let how = match plan.is_same_drive {
        true => "Move",
        false => "Copy",
    };
    let (from, to) = (plan.from.display(), plan.to.display());
    format!(
        "{how} all instances ({}) from {from} to {to}?",
        size(plan.bytes)
    )
}

fn size(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}
