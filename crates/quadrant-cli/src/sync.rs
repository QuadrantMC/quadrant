use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use quadrant_core::{
    account::quadrant_sync::{Modpack, SyncedModpack, pair_modpacks},
    error::is_cloud_sync_conflict,
    links::share_link,
    modpacks::listing_order,
    settings::{SYNC_LIBRARY, WhyOff},
};
use quadrant_host::{ErrorCode, LibraryState};
use serde::Serialize;

use crate::{
    Ctx,
    content::note_absent,
    look::table,
    modpack::{confirm_replace, confirm_unverifiable_files, find_modpack, valid_name},
    output::{Report, confirm, date},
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
    /// Sync favorites, notes and tags with your Quadrant ID now.
    Library {
        /// Delete all of them from your Quadrant ID instead and stop syncing
        /// them. Every computer keeps its own.
        #[arg(long)]
        delete: bool,
        /// Don't ask for confirmation.
        #[arg(long, short, requires = "delete")]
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
                table(["Name", "ID", "Made for", "Synced", "Here"], &rows)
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
            note_absent(ctx, &name).await;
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
                table(["Member", "Role"], &rows)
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
        SyncCommand::Library { delete: true, yes } => {
            confirm(
                "Delete all favorites, notes and tags from your Quadrant ID?",
                yes,
            )?;
            host.clear_library().await?;
            Ok(Report::message(
                "Deleted them from your Quadrant ID. This computer keeps its own.",
            ))
        }
        SyncCommand::Library { .. } => {
            let on = format!("quadrantmc settings set {} true", SYNC_LIBRARY.key);
            if !host.setting(&SYNC_LIBRARY)? {
                bail!(match host.library_state().why_off {
                    None => format!("Syncing them is off; turn it on with `{on}`."),
                    Some(why) => why_off(why, &on),
                });
            }
            host.sync_library().await?;
            let LibraryState {
                is_there,
                unsent,
                why_off: turned_off,
            } = host.library_state();
            if is_there == Some(false) {
                return Err(ErrorCode::LibraryUnavailable.into());
            }
            if unsent.is_full {
                let full = "Your Quadrant ID is full, so some are only on this computer.";
                ctx.out.warn(full.to_string());
            }
            if unsent.too_long > 0 {
                ctx.out.warn(format!(
                    "Too long for your Quadrant ID and only on this computer: {} of your notes.",
                    unsent.too_long
                ));
            }
            match turned_off {
                Some(why) => bail!(why_off(why, &on)),
                None => Ok(Report::message("Synced your favorites, notes and tags.")),
            }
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

/// `on` is the command that turns it on.
fn why_off(why: WhyOff, on: &str) -> String {
    match why {
        WhyOff::OtherAccount => format!(
            "Syncing them is off, because another Quadrant ID was synced on this computer. To \
             give what is here to the one that is signed in now too, use `{on}`."
        ),
        WhyOff::Cleared => format!(
            "Syncing them is off, because they were deleted from your Quadrant ID. To put what \
             is here there again, use `{on}`."
        ),
    }
}

#[cfg(test)]
mod tests {
    use clap::Parser as _;

    use super::*;
    use crate::{Cli, dispatch};

    #[tokio::test]
    async fn the_library_is_only_synced_when_it_can_be() {
        let parsed = |words: &str| {
            let command = ["quadrantmc", "sync", "library"].into_iter();
            Cli::try_parse_from(command.chain(words.split_whitespace()))
        };
        assert!(parsed("").is_ok() && parsed("--delete -y").is_ok());
        assert!(parsed("-y").is_err());

        let dir = tempfile::tempdir().unwrap();
        let host = Ctx::in_dir(dir.path()).host;
        let mut options = host.options().clone();
        (options.oauth_client_id, options.oauth_client_secret) = ("id".into(), "secret".into());
        let ctx = Ctx {
            host: quadrant_host::QuadrantHost::new(options).unwrap(),
            out: crate::output::Output {
                json: false,
                quiet: true,
                remarks: None,
            },
        };
        let error = dispatch(parsed("").unwrap().command, &ctx).await;
        assert!(quadrant_core::error::is_signed_out(&error.err().unwrap()));
        let off = |values: &mut _| SYNC_LIBRARY.write(values, false);
        ctx.host.change_settings(off).unwrap();
        let error = dispatch(parsed("").unwrap().command, &ctx).await;
        assert!(error.err().unwrap().to_string().contains("syncLibrary"));
    }
}
