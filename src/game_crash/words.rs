//! A crash in words: one line that says the most, and what is under it.

use gpui::SharedString;
use quadrant_core::launcher::{
    crash::{CauseKind, Explanation},
    repair::{Lack, Repair},
};

use super::fix::ModRepair;
use crate::i18n::{t, t_count, t_with};

/// How many causes are named. The rest is counted. Of the mods that nothing
/// repairs no more are named either.
pub const NAMED: usize = 3;

/// What most likely was the reason, or none when nothing says it.
pub fn headline(crash: &Explanation) -> Option<SharedString> {
    if let Some(cause) = crash.causes.first() {
        return Some(cause_headline(crash, &cause.kind));
    }
    if crash.suspects.is_empty() {
        return None;
    }
    let names: Vec<_> = crash.suspects.iter().map(|it| it.name.as_str()).collect();
    // Without a report they are from the log.
    let key = match crash.description {
        Some(_) => "crashReportNames",
        None => "crashLogNames",
    };
    Some(t_with(key, &[("names", &names.join(", "))]))
}

/// A line under the headline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Detail {
    Ours(SharedString),
    /// Word for word what the game printed.
    Quoted(SharedString),
}

/// The lines under [`headline`].
pub fn details(crash: &Explanation) -> Vec<Detail> {
    let Some((first, others)) = crash.causes.split_first() else {
        if !crash.suspects.is_empty() {
            return vec![Detail::Ours(t("crashNamedHint"))];
        }
        // What the game itself says is better than nothing.
        let said = crash.exception.as_ref().or(crash.description.as_ref());
        return vec![said.map_or_else(
            || Detail::Ours(t("crashNoReasonHint")),
            |said| Detail::Quoted(said.into()),
        )];
    };
    let mut lines = vec![cause_detail(crash, &first.kind)];
    let shown = others.iter().take(NAMED - 1);
    lines.extend(shown.map(|cause| cause_headline(crash, &cause.kind)));
    if let Some(more @ 1..) = others.len().checked_sub(NAMED - 1) {
        lines.push(t_count("crashMoreCauses", more, &[]));
    }
    lines.into_iter().map(Detail::Ours).collect()
}

/// Why a mod couldn't be repaired, with what to do instead.
pub fn lack(repair: &ModRepair, lack: Lack) -> SharedString {
    let key = match (lack, &repair.repair) {
        (Lack::Unknown, _) => "crashLackUnknown",
        (Lack::NoneForGame, Repair::Change { .. }) => "crashLackForGame",
        (Lack::NoneFits, Repair::Change { .. }) => "crashLackFits",
        (Lack::Barred, _) => "crashLackBarred",
        (_, Repair::Install { .. }) => "crashLackToInstall",
    };
    let loader = repair.game.loader.map(|loader| loader.to_string());
    let args = [
        ("name", repair.name.as_str()),
        ("minecraft", &repair.game.minecraft),
        ("loader", loader.as_deref().unwrap_or("Minecraft")),
    ];
    t_with(key, &args)
}

fn cause_headline(crash: &Explanation, cause: &CauseKind) -> SharedString {
    match cause {
        CauseKind::WrongJava { needed, used } => {
            let major = |major: &Option<u32>| major.map_or_else(String::new, |it| it.to_string());
            let key = match (needed, used) {
                (Some(_), Some(_)) => "crashWrongJava",
                (Some(_), None) => "crashNeedsJava",
                (None, Some(_)) => "crashJavaTooNew",
                (None, None) => "crashUnfitJava",
            };
            t_with(key, &[("needed", &major(needed)), ("used", &major(used))])
        }
        CauseKind::MissingMod { name, .. } => t_with("crashMissingMod", &[("name", name)]),
        CauseKind::WrongVersion {
            name, installed, ..
        } => t_with(
            "crashWrongVersion",
            &[("name", name), ("version", installed)],
        ),
        CauseKind::IncompatibleMods { name, with, .. } => t_with(
            "crashIncompatible",
            &[("name", name), ("other", crash.name_of(with))],
        ),
        CauseKind::DuplicateMod { name, .. } => t_with("crashDuplicate", &[("name", name)]),
        CauseKind::OutOfMemory => t("crashOutOfMemory"),
        CauseKind::ComputerOutOfMemory => t("crashComputerOutOfMemory"),
        CauseKind::GraphicsDriver { library: Some(_) } => t("crashGraphicsDriver"),
        CauseKind::GraphicsDriver { library: None } => t("crashGraphicsTooOld"),
    }
}

fn cause_detail(crash: &Explanation, cause: &CauseKind) -> SharedString {
    match cause {
        CauseKind::WrongJava { .. } => t("crashJavaHint"),
        CauseKind::MissingMod {
            needed_by, wanted, ..
        }
        | CauseKind::WrongVersion {
            needed_by, wanted, ..
        } => {
            let mods: Vec<_> = needed_by.iter().map(|id| crash.name_of(id)).collect();
            let mods = mods.join(", ");
            match wanted {
                Some(wanted) => t_with("crashWantedBy", &[("mods", &mods), ("version", wanted)]),
                None => t_with("crashNeededBy", &[("mods", &mods)]),
            }
        }
        CauseKind::IncompatibleMods { .. } | CauseKind::DuplicateMod { .. } => t("crashTurnOneOff"),
        CauseKind::OutOfMemory => t("crashOutOfMemoryHint"),
        CauseKind::ComputerOutOfMemory => t("crashComputerOutOfMemoryHint"),
        CauseKind::GraphicsDriver { .. } => t("crashGraphicsHint"),
    }
}
