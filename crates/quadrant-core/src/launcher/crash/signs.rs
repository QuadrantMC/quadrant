//! The lines that say what is wrong, in the words of each loader and Java.

use std::sync::LazyLock;

use regex::{Captures, Regex, RegexSet};

use super::{causes::CauseKind, quoted};

type Read = fn(&Captures<'_>) -> Option<CauseKind>;

/// What to look for in a line, and what it means.
const SIGNS: &[(&str, Read)] = &[
    // A class file's version is 44 more than that of its Java.
    (
        r"class file version (\d+)(?:\.\d+)?\).* up to (\d+)",
        |found| {
            Some(CauseKind::WrongJava {
                needed: java_of(&found[1]),
                used: java_of(&found[2]),
            })
        },
    ),
    (r"Unsupported major\.minor version (\d+)", |found| {
        Some(CauseKind::WrongJava {
            needed: java_of(&found[1]),
            used: None,
        })
    }),
    (r"Unsupported class file major version (\d+)", |found| {
        Some(CauseKind::WrongJava {
            needed: None,
            used: java_of(&found[1]),
        })
    }),
    // What was made for Java 8 can't be started by a later one.
    (
        r"AppClassLoader cannot be cast to (?:class )?java\.net\.URLClassLoader",
        |_| {
            Some(CauseKind::WrongJava {
                needed: Some(8),
                used: None,
            })
        },
    ),
    // Fabric and Quilt.
    (
        r"Mod '[^']+' \(([\w-]+)\) \S+ requires (.+?) of (?:mod )?(?:'([^']+)' \()?([\w-]+)\)?, (?:which is missing|but only the wrong version is present: ([^!\s]+))",
        |found| {
            let [by, wanted] = [1, 2].map(|at| found[at].to_string());
            let id = &found[4];
            let name = found.get(3).map_or(id, |name| name.as_str());
            let installed = found.get(5).map(|installed| installed.as_str());
            let wanted = Some(wanted).filter(|wanted| wanted != "any version");
            Some(needs(id, name, by, wanted, installed))
        },
    ),
    (
        r"Mod '([^']+)' \(([\w-]+)\) \S+ is incompatible with .*?(?:'[^']+' \(([\w-]+)\)|mod ([\w-]+)), but",
        |found| {
            Some(CauseKind::IncompatibleMods {
                id: found[2].to_string(),
                name: found[1].to_string(),
                with: found.get(3).or(found.get(4))?.as_str().to_string(),
            })
        },
    ),
    // Forge and NeoForge, in the log and in the text of their exception.
    (
        r"Mod ID: '([^']+)', Requested by: '([^']+)', Expected range: '([^']*)'(?:, Actual version: '([^']*)')?",
        |found| {
            let [id, by, wanted] = [1, 2, 3].map(|at| found[at].to_string());
            let installed = found.get(4).map(|installed| installed.as_str());
            let installed = installed.filter(|installed| *installed != "[MISSING]");
            let wanted = Some(wanted).filter(|wanted| !wanted.is_empty());
            Some(needs(&id, &id, by, wanted, installed))
        },
    ),
    (
        r"Mod (\S+) requires (\S+) (.+?)(?:, and none was|$)",
        |found| {
            let [by, id, wanted] = [1, 2, 3].map(|at| found[at].to_string());
            // The next line says which is there. See `find`.
            let is_id = |id: &str| {
                id.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c))
            };
            (is_id(&by) && is_id(&id)).then(|| needs(&id, &id, by, Some(wanted), Some("")))
        },
    ),
    (
        r"insufficient memory for the Java Runtime|Could not reserve enough space|OutOfMemoryError: unable to create (?:new )?native thread",
        |_| Some(CauseKind::ComputerOutOfMemory),
    ),
    (r"java\.lang\.OutOfMemoryError", |_| {
        Some(CauseKind::OutOfMemory)
    }),
    (
        r"Pixel format not accelerated|driver does not appear to support OpenGL|GLFW error 6554[2-5]",
        |_| Some(CauseKind::GraphicsDriver { library: None }),
    ),
    // Where Java's own report says it crashed.
    (
        r"^# C\s+\[((?i:atio?\d?|ati|amd|nv|ig\d|igx|igd|libnvidia|libGLX_|libGLESv2_nv|libgallium|libvulkan_|AppleIntel|AppleMetalOpenGL|GeForce)[^+\]]*|\w+_dri\.so)",
        |found| {
            Some(CauseKind::GraphicsDriver {
                library: Some(found[1].to_string()),
            })
        },
    ),
];

static PATTERNS: LazyLock<(RegexSet, Vec<Regex>)> = LazyLock::new(|| {
    let patterns = SIGNS.iter().map(|(pattern, _)| *pattern);
    let set = RegexSet::new(patterns.clone()).expect("valid patterns");
    let each = patterns.map(|pattern| Regex::new(pattern).expect("a valid pattern"));
    (set, each.collect())
});
/// Forge's second line about a mod that another one needs.
static CURRENTLY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Currently, ([\w-]+) is (not installed|\S+)").expect("a valid pattern")
});

fn java_of(class_version: &str) -> Option<u32> {
    let version: u32 = class_version.parse().ok()?;
    version.checked_sub(44).filter(|java| *java > 0)
}

fn needs(
    id: &str,
    name: &str,
    by: String,
    wanted: Option<String>,
    installed: Option<&str>,
) -> CauseKind {
    let (id, name, needed_by) = (id.to_string(), quoted(name), vec![by]);
    match installed {
        None => CauseKind::MissingMod {
            id,
            name,
            needed_by,
            wanted,
        },
        Some(installed) => CauseKind::WrongVersion {
            id,
            name,
            needed_by,
            wanted,
            installed: installed.to_string(),
        },
    }
}

/// What `lines` say, in the order they say it, each with its line.
pub(super) fn read<'a>(lines: impl Iterator<Item = &'a str>) -> Vec<(CauseKind, String)> {
    let (set, patterns) = &*PATTERNS;
    let mut found = Vec::new();
    for line in lines {
        let plain;
        let line = if line.contains('§') {
            plain = without_colors(line);
            &plain
        } else {
            line
        };
        if let Some(currently) = CURRENTLY.captures(line) {
            complete(&mut found, &currently[1], &currently[2]);
        }
        let Some(at) = set.matches(line).iter().next() else {
            continue;
        };
        let captures = patterns[at].captures(line);
        if let Some(kind) = captures.and_then(|captures| SIGNS[at].1(&captures)) {
            add(&mut found, kind, quoted(line));
        }
    }
    // Forge names both versions, so what lacks one was something else.
    found.retain(|(kind, _)| {
        !matches!(kind, CauseKind::WrongVersion { installed, .. } if installed.is_empty())
    });
    found
}

/// Adds what isn't known yet, and whoever else needs the same mod.
fn add(found: &mut Vec<(CauseKind, String)>, new: CauseKind, quote: String) {
    use CauseKind::{IncompatibleMods, MissingMod, WrongVersion};
    for (known, _) in found.iter_mut() {
        match (known, &new) {
            (
                MissingMod { id, needed_by, .. },
                MissingMod {
                    id: new_id,
                    needed_by: more,
                    ..
                },
            )
            | (
                WrongVersion { id, needed_by, .. },
                WrongVersion {
                    id: new_id,
                    needed_by: more,
                    ..
                },
            ) => {
                if id == new_id {
                    let more = more.iter().filter(|by| !needed_by.contains(by));
                    let more: Vec<_> = more.cloned().collect();
                    needed_by.extend(more);
                    return;
                }
            }
            (known @ IncompatibleMods { .. }, new) => {
                if known == new {
                    return;
                }
            }
            // The first line about it is the closest to where it happened.
            (known, new) => {
                if std::mem::discriminant(known) == std::mem::discriminant(new) {
                    return;
                }
            }
        }
    }
    found.push((new, quote));
}

/// Takes the version of `id` that is there out of Forge's second line.
fn complete(found: &mut [(CauseKind, String)], id: &str, is: &str) {
    for (kind, _) in found {
        let CauseKind::WrongVersion {
            id: known,
            name,
            needed_by,
            wanted,
            installed,
        } = kind
        else {
            continue;
        };
        if known != id || !installed.is_empty() {
            continue;
        }
        if is == "not installed" {
            *kind = CauseKind::MissingMod {
                id: std::mem::take(known),
                name: std::mem::take(name),
                needed_by: std::mem::take(needed_by),
                wanted: wanted.take(),
            };
        } else {
            *installed = is.to_string();
        }
    }
}

/// The game's own marks for colors: `§e`.
fn without_colors(line: &str) -> String {
    let mut plain = String::with_capacity(line.len());
    let mut characters = line.chars();
    while let Some(character) = characters.next() {
        if character == '§' {
            characters.next();
        } else {
            plain.push(character);
        }
    }
    plain
}
