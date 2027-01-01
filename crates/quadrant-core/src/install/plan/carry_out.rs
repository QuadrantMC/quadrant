//! Doing what a plan says.

use futures::{StreamExt as _, stream};

use super::{
    super::{Download, ProgressOf, count_installed},
    InstallPlan, Wish,
    planner::Held,
    rest::Rest,
};
use crate::{
    Result,
    modpacks::items::switch_mods,
    pack_dir::{PackDir, history::Reason},
    ports::{EventSink, SettingsStore},
};

const DOWNLOADS_AT_ONCE: usize = 6;

/// Installs `wishes` with everything they need, as [`plan_install`] finds it,
/// and returns what it did. Everything is downloaded before the first file goes
/// into the pack, so one that can't be had leaves the pack as it was. Only of
/// several updates the others are installed all the same. Done again after an
/// interruption, it does what is left.
///
/// `may_change` is asked before the downloads and again after them, as they can
/// take long.
///
/// [`plan_install`]: super::plan_install
pub async fn install_with_needed(
    wishes: &[Wish],
    pack: &PackDir,
    settings: &impl SettingsStore,
    events: &impl EventSink,
    may_change: impl Fn(&InstallPlan) -> Result<()>,
) -> Result<InstallPlan> {
    let pack = &pack.as_one(if wishes.iter().all(Wish::is_update) {
        Reason::Updated
    } else {
        Reason::Installed
    });
    let mut rest = Rest::of(wishes, pack)?;
    loop {
        let mut plan = rest.plan(settings).await?;
        may_change(&plan)?;
        // What is here by now comes from the cache the next time.
        if let Some(downloads) = download(&plan, &mut rest, pack, events).await? {
            may_change(&plan)?;
            put(&plan, downloads, pack, settings).await?;
            plan.point = pack.point();
            return Ok(plan);
        }
    }
}

type Downloads<'a, E> = Vec<(Download, ProgressOf<'a, E>)>;

/// Downloads all files of `plan`, or takes the updates that this can't be done
/// for out of `rest` and returns `None`.
async fn download<'a, E: EventSink>(
    plan: &InstallPlan,
    rest: &mut Rest<'_>,
    pack: &PackDir,
    events: &'a E,
) -> Result<Option<Downloads<'a, E>>> {
    let downloads: Vec<_> = plan
        .files
        .iter()
        .map(|file| async move {
            let progress = ProgressOf {
                mod_id: file.progress_id.clone(),
                modpack: Some(pack.name().to_string()),
                events,
            };
            let download = Download::start(&file.chosen, file.mod_type, &progress).await;
            (file, download.map(|download| (download, progress)))
        })
        .collect();
    let mut downloads = stream::iter(downloads).buffered(DOWNLOADS_AT_ONCE);
    let mut done = Vec::new();
    while let Some((file, download)) = downloads.next().await {
        match download {
            Ok(download) => done.push(download),
            Err(error) => {
                let mods = vec![file.details.name.clone()];
                rest.give_up(&plan.files, Held { mods, error })?;
            }
        }
    }
    Ok((done.len() == plan.files.len()).then_some(done))
}

async fn put(
    plan: &InstallPlan,
    downloads: Downloads<'_, impl EventSink>,
    pack: &PackDir,
    settings: &impl SettingsStore,
) -> Result<()> {
    let mut counted = Vec::new();
    for (file, (download, progress)) in plan.files.iter().zip(downloads) {
        download.put_in_pack(pack.clone(), &progress).await?;
        if !file.chosen.is_update {
            counted.push(file.chosen.project.provider);
        }
    }
    count_installed(settings, &counted);
    if !plan.turned_on.is_empty() {
        let items: Vec<_> = plan.turned_on.iter().map(|it| it.item.clone()).collect();
        let pack = pack.clone();
        tokio::task::spawn_blocking(move || switch_mods(&pack, &items, true)).await??;
    }
    Ok(())
}
