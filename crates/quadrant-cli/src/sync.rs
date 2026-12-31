use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use quadrant_core::{
    account::quadrant_sync::{Modpack, SyncedModpack, pair_modpacks},
    error::is_cloud_sync_conflict,
    links::share_link,
    modpacks::listing_order,
};
use serde::Serialize;

use crate::{
    Ctx,
    content::note_kept_out,
    modpack::{confirm_replace, confirm_unverifiable_files, find_modpack, valid_name},
    output::{Report, confirm, date, table},
};

#[derive(Debug, Subcommand)]
pub enum SyncCommand {
    /// List your Quadrant Sync modpacks and the local copy of each.
    List,
    /// Upload a local modpack to Quadrant Sync.
    Push {
        modpack: String,
        /// Overwrite the cloud copy even when it is newer.
        #[arg(long)]
        force: bool,
    },
    /// Install the cloud copy of a synced modpack, replacing the local one.
    Pull {
        modpack_id: String,
        /// Install under this name [default: the linked local modpack's, or
        /// the cloud name]
        #[arg(long)]
        name: Option<String>,
        /// Replace the local modpack with that name without asking.
        #[arg(long, short)]
        yes: bool,
    },
    /// List who can see and edit a synced modpack.
    Members { modpack_id: String },
    /// Invite someone to a synced modpack.
    Invite {
        modpack_id: String,
        username: String,
        /// Let them manage members too.
        #[arg(long)]
        admin: bool,
    },
    /// Remove someone from a synced modpack.
    Kick {
        modpack_id: String,
        username: String,
    },
    /// Delete a modpack from Quadrant Sync (the local copy stays).
    Delete {
        modpack_id: String,
        /// Don't ask for confirmation.
        #[arg(long, short)]
        yes: bool,
    },
    /// Share the cloud copy of a synced modpack through Quadrant Share.
    Share { modpack_id: String },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    #[serde(flatten)]
    synced: SyncedModpack,
    local_name: Option<String>,
}

pub async fn run(command: SyncCommand, ctx: &Ctx) -> Result<Report> {
    ctx.require_account_build()?;
    let host = &ctx.host;
    match command {
        SyncCommand::List => {
            let mut locals = host.get_modpacks(true).await?;
            locals.sort_by(listing_order);
            let synced = host.account().get_synced_modpacks(true, None).await?;
            let listed: Vec<Listed> = pair_modpacks(locals, synced)
                .into_iter()
                .filter_map(|pack| match pack {
                    Modpack::Local(_) => None,
                    Modpack::Cloud(synced) => Some(Listed {
                        synced,
                        local_name: None,
                    }),
                    Modpack::Both(local, synced) => Some(Listed {
                        synced,
                        local_name: Some(local.name),
                    }),
                })
                .collect();
            Report::new(&listed, |listed| {
                let rows: Vec<[String; 5]> = listed
                    .iter()
                    .map(|entry| {
                        [
                            entry.synced.name.clone(),
                            entry.synced.modpack_id.clone(),
                            format!(
                                "{} {}",
                                entry.synced.minecraft_version, entry.synced.mod_loader
                            ),
                            date(entry.synced.synced_at()),
                            match &entry.local_name {
                                Some(name) => format!("local: {name}"),
                                None => "cloud only".to_string(),
                            },
                        ]
                    })
                    .collect();
                table(&rows)
            })
        }
        SyncCommand::Push { modpack, force } => {
            let local = find_modpack(host, &modpack).await?;
            match host.sync_modpack(local, force).await {
                Err(error) if !force && is_cloud_sync_conflict(&error) => bail!(
                    "The cloud copy of {modpack} is newer. Pull it with `quadrantmc sync pull`, or pass --force to overwrite it."
                ),
                result => result?,
            }
            Ok(Report::message(format!("Pushed {modpack}.")))
        }
        SyncCommand::Pull {
            modpack_id,
            name,
            yes,
        } => {
            let synced = synced_modpack(ctx, &modpack_id, false).await?;
            let name = match name {
                Some(name) => valid_name(&name)?,
                None => {
                    let locals = host.get_modpacks(true).await?;
                    pair_modpacks(locals, [&synced])
                        .into_iter()
                        .find_map(|pack| match pack {
                            Modpack::Both(local, _) => Some(local.name),
                            Modpack::Local(_) | Modpack::Cloud(_) => None,
                        })
                        .unwrap_or_else(|| synced.name.clone())
                }
            };
            let modpack = synced.to_installed(&name)?;
            confirm_unverifiable_files(ctx, &modpack.mods, yes)?;
            confirm_replace(host, &name, yes)?;
            let _progress = ctx.out.track_progress(host);
            host.install_synced_modpack(modpack, &synced.link()).await?;
            note_kept_out(ctx, &name).await;
            Ok(Report::message(format!("Pulled {name}.")))
        }
        SyncCommand::Members { modpack_id } => {
            let synced = synced_modpack(ctx, &modpack_id, true).await?;
            Report::new(&synced.owners, |owners| {
                let rows: Vec<[String; 2]> = owners
                    .iter()
                    .map(|owner| {
                        [
                            owner.username.clone(),
                            if owner.admin { "admin" } else { "member" }.to_string(),
                        ]
                    })
                    .collect();
                table(&rows)
            })
        }
        SyncCommand::Invite {
            modpack_id,
            username,
            admin,
        } => {
            host.account()
                .invite_member(&modpack_id, &username, admin)
                .await?;
            Ok(Report::message(format!("Invited {username}.")))
        }
        SyncCommand::Kick {
            modpack_id,
            username,
        } => {
            host.account().kick_member(&modpack_id, &username).await?;
            Ok(Report::message(format!("Removed {username}.")))
        }
        SyncCommand::Delete { modpack_id, yes } => {
            confirm(
                &format!("Delete {modpack_id} from Quadrant Sync for every member?"),
                yes,
            )?;
            host.delete_synced_modpack(modpack_id.clone()).await?;
            Ok(Report::message(format!("Deleted {modpack_id}.")))
        }
        SyncCommand::Share { modpack_id } => {
            ctx.require_api_key()?;
            let synced = synced_modpack(ctx, &modpack_id, false).await?;
            let modpack = synced.to_installed(&synced.name)?;
            let response = host.share_modpack_raw(modpack).await?;
            let url = share_link(response.code);
            Report::new(&url, |url| {
                format!("{url}\n{} uses left", response.uses_left)
            })
        }
    }
}

async fn synced_modpack(ctx: &Ctx, modpack_id: &str, show_owners: bool) -> Result<SyncedModpack> {
    ctx.host
        .account()
        .get_synced_modpacks(show_owners, Some(modpack_id))
        .await?
        .into_iter()
        .find(|synced| synced.modpack_id == modpack_id)
        .ok_or_else(|| {
            anyhow!("no synced modpack {modpack_id}; `quadrantmc sync list` shows yours")
        })
}
