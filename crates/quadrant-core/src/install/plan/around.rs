//! What a whole set of files needs besides itself, as when a modpack moves to
//! another version: none of the jars it has now say anything about that.

use super::{
    Clash, PlannedFile, Unavailable,
    planner::{Held, Planner},
};
use crate::{
    Result,
    models::{InstalledMod, ModLoader, ModSource},
    pack_dir::PackDir,
    ports::SettingsStore,
    providers::{FileTarget, Project},
};

/// What files need that isn't among them.
#[derive(Default)]
pub(in crate::install) struct Around {
    pub needed: Vec<PlannedFile>,
    pub missing: Vec<Unavailable>,
    pub clashes: Vec<Clash>,
    /// The names of the files whose needs couldn't be asked for.
    pub unchecked: Vec<String>,
}

/// Finds out what `files` need, all for `target` or, where there is nothing for
/// its loader, for `also`. What a provider doesn't answer for holds nothing else
/// back.
pub(in crate::install) async fn plan_around(
    files: &[PlannedFile],
    pack: &PackDir,
    target: &FileTarget,
    also: Option<ModLoader>,
    settings: &impl SettingsStore,
) -> Result<Around> {
    let mut unchecked: Vec<String> = Vec::new();
    let mods: Vec<_> = files.iter().map(|file| entry_of(&file.details)).collect();
    loop {
        let mut asked = files.to_vec();
        for file in &mut asked {
            if unchecked.contains(&file.details.name) {
                file.chosen.dependencies.clear();
            }
        }
        let mut planner = Planner::new(pack, mods.clone(), target.clone(), asked, settings)?;
        planner.also = also;
        let Err(held) = planner.follow_all(settings).await else {
            let plan = planner.finish();
            let needed = plan.files.into_iter();
            return Ok(Around {
                needed: needed.filter(|file| !file.needed_by.is_empty()).collect(),
                missing: plan.missing,
                clashes: plan.clashes,
                unchecked,
            });
        };
        let Held { mods, error } = held;
        let mut roots = roots_of(mods, planner.files());
        roots.retain(|name| !unchecked.contains(name));
        if roots.is_empty() {
            return Err(error);
        }
        log::warn!("Can't tell what {roots:?} need: {error:#}");
        unchecked.extend(roots);
    }
}

/// The files that were asked for because of which those called `names` are
/// there.
fn roots_of(mut names: Vec<String>, files: &[PlannedFile]) -> Vec<String> {
    let mut roots = Vec::new();
    let mut next = 0;
    while let Some(name) = names.get(next).cloned() {
        next += 1;
        for file in files.iter().filter(|file| file.details.name == name) {
            if file.needed_by.is_empty() && !roots.contains(&name) {
                roots.push(name.clone());
            }
            for name in &file.needed_by {
                if !names.contains(name) {
                    names.push(name.clone());
                }
            }
        }
    }
    roots
}

/// Enough of an entry to find the project among others.
fn entry_of(details: &Project) -> InstalledMod {
    let source: ModSource = details.source.clone();
    InstalledMod {
        name: details.name.clone(),
        slug: details.slug.clone(),
        mod_type: details.mod_type.into(),
        ..InstalledMod::minimal(details.id.clone(), source, String::new())
    }
}
