//! Every cause of a crash, with what to do about it.

use super::{
    causes::{Cause, CauseKind, NextStep},
    jars::Jar,
    signs,
};

/// More than these is a modpack to look over, and no list to work through.
const MAX_CAUSES: usize = 12;

/// Every cause that `lines` tell of and the mods folder shows, those first that
/// explain the most. A mod that is there twice is only one of them once
/// something crashed, since most loaders take the newer one.
pub(super) fn causes<'a>(
    lines: impl Iterator<Item = &'a str>,
    jars: &[Jar],
    is_crash: bool,
) -> Vec<Cause> {
    let said = signs::read(lines).into_iter();
    let said = said.map(|(kind, quote)| (java_or(kind), Some(quote)));
    let mut found: Vec<_> = said.collect();
    if is_crash || !found.is_empty() {
        found.extend(duplicates(jars).into_iter().map(|kind| (kind, None)));
    }
    found.sort_by_key(|(kind, _)| kind.rank());
    // Loader and Java each say it in their own way.
    let is_java = |kind: &CauseKind| matches!(kind, CauseKind::WrongJava { .. });
    found.dedup_by(|(next, _), (first, _)| is_java(next) && is_java(first));
    found.truncate(MAX_CAUSES);
    let causes = found.into_iter().map(|(kind, quote)| Cause {
        next_step: next_step(&kind, jars),
        kind,
        quote,
    });
    causes.collect()
}

/// The mods that are in the folder more than once.
fn duplicates(jars: &[Jar]) -> Vec<CauseKind> {
    let mut found = Vec::new();
    for (at, jar) in jars.iter().enumerate() {
        let Some(own) = jar.mods.first() else {
            continue;
        };
        let is_same = |jar: &&Jar| jar.mods.first().is_some_and(|other| other.id == own.id);
        let files: Vec<_> = jars
            .iter()
            .filter(is_same)
            .map(|jar| jar.file.clone())
            .collect();
        let is_first = !jars[..at].iter().any(|jar| is_same(&jar));
        if files.len() > 1 && is_first {
            found.push(CauseKind::DuplicateMod {
                id: own.id.clone(),
                name: own.name.clone(),
                files,
            });
        }
    }
    found
}

/// The loaders count Java among the mods that others need.
fn java_or(kind: CauseKind) -> CauseKind {
    match kind {
        CauseKind::WrongVersion {
            id,
            wanted,
            installed,
            ..
        } if id == "java" => CauseKind::WrongJava {
            needed: wanted.as_deref().and_then(number_in),
            used: number_in(&installed),
        },
        kind => kind,
    }
}

/// The first whole number in `version 21 or later` or `[17,)`.
fn number_in(text: &str) -> Option<u32> {
    let mut numbers = text.split(|c: char| !c.is_ascii_digit());
    numbers.find(|digits| !digits.is_empty())?.parse().ok()
}

fn next_step(kind: &CauseKind, jars: &[Jar]) -> NextStep {
    let file_of = |id: &str| {
        let jar = jars.iter().find(|jar| jar.is_mod(id))?;
        Some(jar.file.clone())
    };
    let another = |id: &str| NextStep::ChangeModVersion {
        id: id.to_string(),
        file: file_of(id),
    };
    match kind {
        CauseKind::WrongJava { needed, .. } => NextStep::ChangeJava { major: *needed },
        CauseKind::MissingMod { id, .. } | CauseKind::WrongVersion { id, .. } if is_loader(id) => {
            NextStep::ChangeLoaderVersion
        }
        CauseKind::MissingMod { id, .. } => NextStep::InstallMod { id: id.clone() },
        CauseKind::WrongVersion {
            id,
            needed_by,
            wanted,
            ..
        } => match id.as_str() {
            "java" => NextStep::ChangeJava {
                major: wanted.as_deref().and_then(number_in),
            },
            // The game stays, so the mod has to be one for it.
            "minecraft" => another(needed_by.first().map_or("", String::as_str)),
            id => another(id),
        },
        CauseKind::IncompatibleMods { id, with, .. } => NextStep::TurnOffOne {
            files: [id, with]
                .into_iter()
                .filter_map(|id| file_of(id))
                .collect(),
        },
        CauseKind::DuplicateMod { files, .. } => NextStep::TurnOffOne {
            files: files.clone(),
        },
        CauseKind::OutOfMemory => NextStep::MoreMemory,
        CauseKind::ComputerOutOfMemory => NextStep::LessMemory,
        CauseKind::GraphicsDriver { .. } => NextStep::UpdateGraphicsDriver,
    }
}

fn is_loader(id: &str) -> bool {
    const LOADERS: [&str; 5] = [
        "fabricloader",
        "fabric-loader",
        "quilt_loader",
        "forge",
        "neoforge",
    ];
    LOADERS.contains(&id)
}
