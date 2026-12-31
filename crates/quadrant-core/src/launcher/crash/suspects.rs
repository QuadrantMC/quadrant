//! The mods that a crash names.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;

use super::{
    jars::Jar,
    trace::{Frame, Trace},
};

/// Where a mod is named, from the most telling to the least.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Evidence {
    /// Its change to the game couldn't be made.
    FailedChange,
    /// The loader's or a mod's own guess in the report.
    SuspectedByLoader,
    /// Its code ran when the game crashed.
    StackTrace,
}

/// A mod that a crash names. That is no proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suspect {
    pub id: String,
    pub name: String,
    /// Its jar in the mods folder, which can be turned off. `None` when no jar
    /// there is this mod.
    pub file: Option<String>,
    pub evidence: Evidence,
    /// The line that names it.
    pub quote: String,
}

/// `Iris Shaders (iris), Version: 1.8`, in what the loader suspects.
static LISTED: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"([^,;()]+?)\s*\(([a-z][a-z0-9_-]{1,63})\)"));
/// What Mixin says when a mod's change to the game fails.
static FAILED_CHANGE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:for|from) mod ([a-z][a-z0-9_-]{1,63})\b"));
/// The id that Mixin puts into the name of what a mod adds to the game:
/// `handler$zza000$iris$onRender`.
static ADDED_METHOD: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[a-zA-Z]+\$[a-z]{3}\d{3}\$([a-z][a-z0-9_-]{1,63})\$"));

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// Not mods, or in every crash.
const NOT_SUSPECT: [&str; 12] = [
    "minecraft",
    "java",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "forge",
    "neoforge",
    "fml",
    "mixinextras",
    "fabric",
    "fabric-api",
    "quilted_fabric_api",
];

/// Everybody a crash names, the likeliest first.
pub(super) fn find(trace: &Trace, jars: &[Jar]) -> Vec<Suspect> {
    let mut found: Vec<Suspect> = Vec::new();
    let mut add = |named: Mod<'_>, evidence: Evidence, quote: &str| {
        let Mod { id, name, jar } = named;
        let jar = jar.or_else(|| jars.iter().find(|jar| jar.is_mod(id)));
        // One jar is one mod to the user, whatever else is in it.
        let is_known = |suspect: &Suspect| {
            suspect.id == id || jar.is_some_and(|jar| suspect.file.as_ref() == Some(&jar.file))
        };
        if NOT_SUSPECT.contains(&id) || found.iter().any(is_known) {
            return;
        }
        let name = jar.and_then(|jar| jar.name_of(id)).or(name).unwrap_or(id);
        found.push(Suspect {
            id: id.to_string(),
            name: name.trim().to_string(),
            file: jar.map(|jar| jar.file.clone()),
            evidence,
            quote: quote.to_string(),
        });
    };
    for message in &trace.messages {
        for failed in FAILED_CHANGE.captures_iter(message) {
            add(Mod::called(&failed[1]), Evidence::FailedChange, message);
        }
    }
    for line in &trace.suspected {
        for listed in LISTED.captures_iter(line) {
            let named = Mod {
                name: Some(&listed[1]),
                ..Mod::called(&listed[2])
            };
            add(named, Evidence::SuspectedByLoader, line);
        }
    }
    for frame in &trace.frames {
        for named in mods_of(frame, jars) {
            add(named, Evidence::StackTrace, &frame.line);
        }
    }
    found
}

struct Mod<'a> {
    id: &'a str,
    name: Option<&'a str>,
    jar: Option<&'a Jar>,
}

impl<'a> Mod<'a> {
    fn called(id: &'a str) -> Self {
        Self {
            id,
            name: None,
            jar: None,
        }
    }

    /// A jar that doesn't say what mod it is goes by its own name.
    fn of(jar: &'a Jar) -> Self {
        let own = jar.mods.first();
        Self {
            id: own.map_or(&jar.file, |own| &own.id),
            name: None,
            jar: Some(jar),
        }
    }
}

/// The mods whose code a frame is: by the class, which only one jar should
/// have, and else by what the loader says of it.
fn mods_of<'a>(frame: &'a Frame, jars: &'a [Jar]) -> Vec<Mod<'a>> {
    let mut mods = Vec::new();
    if let Some(id) = ADDED_METHOD
        .captures(&frame.method)
        .and_then(|added| added.get(1))
    {
        mods.push(Mod::called(id.as_str()));
    }
    let class = frame.file();
    let has_class = |jar: &&Jar| class.as_ref().is_some_and(|class| jar.has_class(class));
    // `create-0.5.1.jar%23200!/:0.5.1`
    let named = frame.jar.split_once(".jar").map(|(name, _)| name);
    let is_named = |jar: &&Jar| {
        let stem = jar.file.get(..jar.file.len() - ".jar".len());
        named.is_some() && stem == named
    };
    let jar = jars.iter().find(has_class);
    mods.extend(jar.or_else(|| jars.iter().find(is_named)).map(Mod::of));
    // `TRANSFORMER/create@0.5.1`
    if let Some((module, _)) = frame.module.split_once('@') {
        let id = module.rsplit('/').next().unwrap_or(module);
        if jars.iter().any(|jar| jar.is_mod(id)) {
            mods.push(Mod::called(id));
        }
    }
    mods
}
