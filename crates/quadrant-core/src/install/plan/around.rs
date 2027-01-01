//! What a whole set of files needs besides itself, as when a modpack moves to
//! another version: none of the jars it has now say anything about that.

use super::{
    Clash, PlannedFile, Unavailable,
    planner::{Answers, Held, Planner},
};
use crate::{
    Result,
    install::patience::Patience,
    models::{InstalledMod, ModLoader, ModSource},
    modpacks::needs::RelatedMod,
    pack_dir::PackDir,
    ports::SettingsStore,
    providers::{FileTarget, Project},
};

/// What files need that isn't among them.
#[derive(Default)]
pub(in crate::install) struct Around {
    pub needed: Vec<PlannedFile>,
    /// How many more there are.
    pub beyond: usize,
    pub missing: Vec<Unavailable>,
    /// What is among them, and off.
    pub off: Vec<RelatedMod>,
    pub clashes: Vec<Clash>,
    /// The names of the files whose needs couldn't all be asked for.
    pub unchecked: Vec<String>,
    /// For the next time.
    pub answers: Answers,
}

/// Finds out what `files` need, all for `target` or, where there is nothing for
/// its loader, for `also`. What a provider doesn't answer for holds nothing else
/// back. Nobody is asked for what is in `answers`.
pub(in crate::install) async fn plan_around(
    files: Vec<PlannedFile>,
    pack: &PackDir,
    target: FileTarget,
    also: Option<ModLoader>,
    settings: &impl SettingsStore,
    patience: &Patience,
    answers: Answers,
) -> Result<Around> {
    let mods = files.iter().map(|file| entry_of(&file.details)).collect();
    let mut planner = Planner::new(pack, mods, target, files, settings)?;
    planner.also = also;
    planner.patience = patience.clone();
    planner.goes_on = true;
    planner.answers = answers;
    if let Err(Held { error, .. }) = planner.follow_all(settings).await {
        return Err(error);
    }
    let mut unchecked: Vec<String> = Vec::new();
    for Held { mods, error } in std::mem::take(&mut planner.held) {
        let roots = roots_of(mods, planner.files());
        log::warn!("Can't tell what {roots:?} need: {error:#}");
        for name in roots {
            if !unchecked.contains(&name) {
                unchecked.push(name);
            }
        }
    }
    let beyond = planner.beyond;
    let answers = planner.answers.clone();
    let plan = planner.finish();
    let needed = plan.files.into_iter();
    Ok(Around {
        needed: needed.filter(|file| !file.needed_by.is_empty()).collect(),
        beyond,
        missing: plan.missing,
        off: plan.turned_on,
        clashes: plan.clashes,
        unchecked,
        answers,
    })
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
