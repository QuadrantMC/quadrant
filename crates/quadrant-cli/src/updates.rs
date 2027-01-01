//! `modpack updates` and `mod update`.

use anyhow::{Result, anyhow, bail};
use futures::future::join_all;
use quadrant_core::{
    models::{InstalledMod, LocalModpack, ModSource, UniversalModFile},
    modpacks::items::PackItem,
    providers::{Project, ProjectFile, ReleaseType},
    settings,
};
use quadrant_host::{CheckedMod, UpdateOffer};
use serde::Serialize;

use crate::{
    Ctx,
    content::note_absent,
    i18n,
    look::{Paint, table},
    modpack::{file_name, project_of},
    mods::explain_installed,
    output::Report,
};

/// A mod and the file it can be updated to.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Update {
    #[serde(flatten)]
    project: Project,
    new_version: Option<UniversalModFile>,
    /// What the provider says about that file.
    listed: Option<ProjectFile>,
    /// Whether updates of it are turned off.
    locked: bool,
}

/// Lists the updates of those of the pack's mods that are `items`, or of all,
/// and installs them if asked to. Mods that are up to date, locked or barred
/// are listed when they were named, or as the settings say.
pub async fn updates(
    ctx: &Ctx,
    modpack: &LocalModpack,
    items: Option<&[PackItem]>,
    apply: bool,
) -> Result<Report> {
    let host = &ctx.host;
    if let Some(PackItem::File(name)) = items
        .unwrap_or_default()
        .iter()
        .find(|item| matches!(item, PackItem::File(_)))
    {
        bail!(
            "{} doesn't track {name}, so nobody knows its updates",
            modpack.name
        );
    }
    let show_all = items.is_some() || host.setting(&settings::SHOW_UNUPGRADEABLE_MODS)?;
    let checked = host.check_mods(modpack, items).await?;

    let mut failed = Vec::new();
    let mut shown = Vec::new();
    let newer: Vec<_> = checked.iter().filter_map(CheckedMod::update).collect();
    for CheckedMod { entry, offer } in checked {
        match offer {
            Ok(offer @ (UpdateOffer::Available(_) | UpdateOffer::Unknowable)) => {
                shown.push((entry, offer));
            }
            Ok(offer) if show_all => shown.push((entry, offer)),
            Ok(_) => {}
            Err(error) => {
                let label = format!("{} ({})", entry.display_name(), entry.id);
                ctx.out.warn(format!(
                    "Couldn't check {label} for updates: {}",
                    i18n::describe(error)
                ));
                failed.push(label);
            }
        }
    }

    let details = join_all(shown.iter().map(|(entry, _)| async move {
        // The entry says enough when its provider stops answering.
        project_of(entry).await.unwrap_or_else(|_| entry.into())
    }));
    let details = details.await;
    let mut failure = (!failed.is_empty()).then(|| anyhow!("couldn't check {}", failed.join(", ")));

    let mut left_out = Vec::new();
    if apply && !newer.is_empty() {
        let _progress = ctx.out.track_progress(host);
        let plan = host.install_with_needed(&modpack.name, &newer).await?;
        failure = failure.or(explain_installed(ctx, &plan));
        note_absent(ctx, &modpack.name).await;
        left_out.extend(plan.failed.into_iter().map(|update| update.id));
    }

    let rows: Vec<_> = shown
        .iter()
        .zip(&details)
        .map(|((entry, offer), project)| {
            [
                project.name.clone(),
                file_name(&entry.download_url),
                offer_text(entry, offer, apply && !left_out.contains(&entry.id)),
            ]
        })
        .collect();
    let updates: Vec<_> = shown
        .into_iter()
        .zip(details)
        .map(|((_, offer), project)| {
            let locked = offer == UpdateOffer::Locked;
            let (new_version, listed) = match offer {
                UpdateOffer::Available(release) => (Some(release.file), Some(release.listed)),
                _ => (None, None),
            };
            Update {
                project,
                new_version,
                listed,
                locked,
            }
        })
        .collect();
    let some_failed = !failed.is_empty();
    let report = Report::new(&updates, |_| {
        if !rows.is_empty() {
            table(["Name", "Installed", "Update"], &rows)
        } else if some_failed {
            "No updates for the mods that could be checked.".to_string()
        } else {
            "Everything is up to date.".to_string()
        }
    })?;
    Ok(report.failing_with(failure))
}

fn offer_text(entry: &InstalledMod, offer: &UpdateOffer, applied: bool) -> String {
    match offer {
        UpdateOffer::Available(release) => {
            let file = &release.file.file_name;
            let mark = release_mark(release.listed.release_type);
            let text = if applied {
                format!("updated to {file}{mark}")
            } else {
                format!("-> {file}{mark}")
            };
            Paint::Good.on(&text)
        }
        UpdateOffer::UpToDate => "up to date".to_string(),
        UpdateOffer::Barred => "its author bars other apps".to_string(),
        UpdateOffer::Locked => "locked".to_string(),
        UpdateOffer::Unknowable if entry.source == ModSource::Quadrant => {
            "an uploaded file".to_string()
        }
        UpdateOffer::Unknowable => "a link".to_string(),
    }
}

/// What follows the name of a file that is no release.
pub fn release_mark(kind: ReleaseType) -> &'static str {
    match kind {
        ReleaseType::Release => "",
        ReleaseType::Beta => " (beta)",
        ReleaseType::Alpha => " (alpha)",
    }
}
