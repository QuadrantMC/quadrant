//! Taking a modpack to another version of Minecraft or to another mod loader.
//!
//! [`plan_move`] says for everything in it whether there is a file for the
//! target, and [`move_modpack`] makes a copy with those files. The pack itself
//! never changes. What has no file for the target is off in the copy or not in
//! it, as the user likes.

use serde::Serialize;

use super::{
    ProjectRef,
    patience::Patience,
    plan::{Answers, Clash, LOOKUPS_AT_ONCE, PlannedFile, Unavailable, plan_around},
};
use crate::{
    Result,
    error::ErrorCode,
    missing_files,
    models::{InstalledMod, ModLoader, ModType, stated_version},
    modpacks::{items::PackItem, jars::unlisted, needs::RelatedMod},
    on_off::entry_file,
    pack_dir::{PackDir, files::pack_files},
    ports::SettingsStore,
    providers::{FileTarget, Provider, ReleaseType},
    settings,
    twins::enabled_providers,
};
use find::Search;
use futures::{StreamExt as _, stream};

mod as_planned;
mod carry_out;
mod find;
#[cfg(test)]
mod tests;

use as_planned::AsPlanned;
pub use carry_out::{FileFailed, Moved, WithoutFile, move_modpack};

/// What a modpack is to be for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveTarget {
    pub minecraft: String,
    pub loader: ModLoader,
}

impl MoveTarget {
    /// The loaders whose files run there, the best first. Quilt runs Fabric's
    /// mods too, and few are listed for it. NeoForge only went its own way after
    /// its first version.
    fn loaders(&self) -> Vec<ModLoader> {
        match self.loader {
            ModLoader::Quilt => vec![ModLoader::Quilt, ModLoader::Fabric],
            ModLoader::NeoForge if self.minecraft == "1.20.1" => {
                vec![ModLoader::NeoForge, ModLoader::Forge]
            }
            loader => vec![loader],
        }
    }

    fn check(&self) -> Result<()> {
        // It goes into addresses and a manifest.
        let is_one = stated_version(&self.minecraft).is_some()
            && self.minecraft.len() <= 64
            && self.minecraft.trim() == self.minecraft
            && !self.minecraft.contains(char::is_control);
        if is_one {
            Ok(())
        } else {
            Err(ErrorCode::InvalidRequest.into())
        }
    }
}

/// What there is of a modpack for another version or loader.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovePlan {
    pub target: MoveTarget,
    /// Everything in the pack, by name.
    pub mods: Vec<PlannedMove>,
    /// What the new files need and the pack doesn't have. It comes along.
    pub needed: Vec<PlannedFile>,
    /// How many more they need than can come along.
    pub beyond: usize,
    /// What they need that the copy doesn't get, and why.
    pub missing: Vec<Unavailable>,
    /// What they need and the pack has turned off, which it stays.
    pub needed_off: Vec<RelatedMod>,
    pub clashes: Vec<Clash>,
    /// The names of those whose needs nobody could be asked for.
    pub unchecked: Vec<String>,
    /// How many files the pack still misses since it was imported. The copy
    /// forgets about them.
    pub not_there_yet: usize,
    /// The pack as it was then.
    #[serde(skip)]
    of: AsPlanned,
    #[serde(skip)]
    answers: Answers,
}

/// Something in the pack, and what there is of it for the target.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedMove {
    pub item: PackItem,
    pub name: String,
    pub mod_type: ModType,
    pub icon_url: String,
    /// Whether it is off in the pack, and so in the copy.
    pub is_off: bool,
    /// Whether the pack only lists it, without its file.
    pub is_absent: bool,
    #[serde(flatten)]
    pub fate: Fate,
    #[serde(skip)]
    file: Option<PlannedFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Fate {
    Ready {
        version: String,
    },
    /// There is no release yet.
    Prerelease {
        version: String,
        release_type: ReleaseType,
    },
    /// Only the other provider has a file.
    Elsewhere {
        provider: Provider,
        /// What it is called there.
        name: String,
        version: String,
        release_type: ReleaseType,
    },
    /// Every provider it can be from says that there is none.
    NotYet,
    Unknown {
        why: Why,
    },
}

/// Why nobody can tell whether there is a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Why {
    /// It is from a link.
    Link,
    /// Somebody uploaded it to Quadrant.
    Upload,
    /// It is a file that no list names.
    File,
    /// There is one, but its author bars other apps from downloading it.
    Barred,
    /// It is from CurseForge, which this build can't ask.
    NoCurseForge,
    /// Its own provider doesn't know it any more, and without a name it can't be
    /// looked for at the other one.
    Nameless,
    /// A provider didn't answer.
    Failed,
}

impl Fate {
    const FAILED: Self = Self::Unknown { why: Why::Failed };

    /// Whether the copy gets a file for the target.
    pub fn has_file(&self) -> bool {
        !matches!(self, Self::NotYet | Self::Unknown { .. })
    }
}

impl MovePlan {
    /// Those that the copy gets no file of.
    pub fn without_file(&self) -> impl Iterator<Item = &PlannedMove> {
        self.mods.iter().filter(|it| !it.fate.has_file())
    }

    /// Whether asking again may say more.
    pub fn is_incomplete(&self) -> bool {
        !self.unchecked.is_empty() || self.mods.iter().any(|it| it.fate == Fate::FAILED)
    }

    /// How many files have to be there before the copy is made.
    pub fn downloads(&self) -> usize {
        self.mods.iter().filter(|it| it.fate.has_file()).count() + self.needed.len()
    }
}

/// Finds out what there is for `target` of everything in `pack`. Changes
/// nothing. What a plan from `before` says for the same target isn't asked
/// again, only what nobody answered then.
pub async fn plan_move(
    pack: &PackDir,
    target: &MoveTarget,
    before: Option<&MovePlan>,
    settings: &impl SettingsStore,
) -> Result<MovePlan> {
    target.check()?;
    let values = settings.entries()?;
    let manifest = pack.manifest()?.ok_or(ErrorCode::ModpackMissing)?;
    log::info!("What is there of \"{}\" for {target:?}?", pack.name());
    let of = AsPlanned::read(pack, &manifest)?;
    let before = before.filter(|it| it.target == *target);
    let known = |entry: &InstalledMod| {
        let before = before?;
        let item = PackItem::of(entry);
        let is_same = of.entry(&item).is_some() && of.entry(&item) == before.of.entry(&item);
        let mut mods = before.mods.iter().filter(|_| is_same);
        mods.find(|it| it.item == item && it.fate != Fate::FAILED)
    };
    let patience = Patience::new();
    let search = Search::start(
        target,
        manifest.mods.iter().filter(|it| known(it).is_none()),
        pack.rules(),
        settings::MOD_PRERELEASES.read(&values),
        enabled_providers(&values),
        patience.clone(),
    )
    .await;
    let lookups: Vec<_> = manifest
        .mods
        .iter()
        .map(|entry| async {
            let (folder, item) = (pack.path(), PackItem::of(entry));
            let there = entry_file(&folder, entry);
            let is_off = there.as_ref().is_some_and(|file| !file.is_on);
            let (fate, file) = match known(entry) {
                Some(known) => (known.fate.clone(), known.file.clone()),
                None => {
                    let (fate, file) = search.find(entry).await;
                    let asked = |(details, chosen)| PlannedFile::asked(details, chosen, is_off);
                    (fate, file.map(asked))
                }
            };
            PlannedMove {
                item,
                name: entry.display_name().to_string(),
                mod_type: entry.content_type(),
                icon_url: entry.mod_icon_url.clone(),
                is_off,
                is_absent: there.is_none(),
                fate,
                file,
            }
        })
        .collect();
    let mut mods: Vec<PlannedMove> = stream::iter(lookups)
        .buffered(LOOKUPS_AT_ONCE)
        .collect()
        .await;

    let files: Vec<_> = mods.iter().filter_map(|it| it.file.clone()).collect();
    let (first, also) = match target.loaders()[..] {
        [first, also, ..] => (first, Some(also)),
        _ => (target.loader, None),
    };
    let needs = FileTarget {
        minecraft: Some(target.minecraft.clone()),
        loader: first,
        mod_type: ModType::Mod,
        prereleases: false,
    };
    let answers = before.map(|it| it.answers.clone()).unwrap_or_default();
    let around = plan_around(files, pack, needs, also, settings, &patience, answers).await?;

    mods.extend(files_of_nobody(pack, &manifest.mods)?);
    mods.sort_by_key(|it| it.name.to_lowercase());
    Ok(MovePlan {
        target: target.clone(),
        mods,
        needed: around.needed,
        beyond: around.beyond,
        missing: around.missing,
        needed_off: around.off,
        clashes: around.clashes,
        unchecked: around.unchecked,
        not_there_yet: missing_files::count(pack.mc_folder(), pack.name())?,
        of,
        answers: around.answers,
    })
}

/// The files of the pack that its manifest doesn't name.
fn files_of_nobody(pack: &PackDir, mods: &[InstalledMod]) -> Result<Vec<PlannedMove>> {
    let folder = pack.path();
    let files = unlisted(&folder, pack_files(&folder)?, mods).into_iter();
    Ok(files
        .map(|there| {
            let name = there.file.to_string();
            PlannedMove {
                item: PackItem::File(name.clone()),
                name,
                mod_type: there.file.mod_type(),
                icon_url: String::new(),
                is_off: !there.is_on,
                is_absent: false,
                fate: Fate::Unknown { why: Why::File },
                file: None,
            }
        })
        .collect())
}

/// What a copy of the pack `name`, which is for `from`, can be called once it is
/// for `to`: the version or the loader in the name becomes the new one, or
/// comes after it.
pub fn suggested_name(name: &str, from: &MoveTarget, to: &MoveTarget) -> String {
    let (old, new) = (from.loader.to_string(), to.loader.to_string());
    let with_loader = match from.loader != to.loader && from.loader != ModLoader::Unknown {
        true => with_word_replaced(name, &old, &new),
        false => None,
    };
    let renamed = with_loader.as_deref().unwrap_or(name);
    if from.minecraft != to.minecraft {
        with_word_replaced(renamed, &from.minecraft, &to.minecraft)
            .unwrap_or_else(|| format!("{renamed} {}", to.minecraft))
    } else if with_loader.is_none() && from.loader != to.loader {
        format!("{name} {new}")
    } else {
        renamed.to_string()
    }
}

/// `text` with its first `word` replaced, unless it is part of a longer one, as
/// "1.20" is of "1.20.1".
fn with_word_replaced(text: &str, word: &str, by: &str) -> Option<String> {
    let goes_on = |rest: &str| {
        let mut rest = rest.chars();
        match rest.next() {
            Some('.') => rest.next().is_some_and(char::is_alphanumeric),
            next => next.is_some_and(char::is_alphanumeric),
        }
    };
    let begins_before = |before: &str| {
        let last = before.chars().next_back();
        last.is_some_and(|last| last == '.' || last.is_alphanumeric())
    };
    if word.is_empty() {
        return None;
    }
    let mut places = text.match_indices(word);
    let (at, _) = places
        .find(|(at, _)| !goes_on(&text[at + word.len()..]) && !begins_before(&text[..*at]))?;
    Some(format!("{}{by}{}", &text[..at], &text[at + word.len()..]))
}
