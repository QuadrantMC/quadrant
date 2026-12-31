//! Where the crash happened: the stack trace that tells of it.

use std::sync::LazyLock;

use regex::Regex;

use super::quoted;

/// More than any trace has. A stack overflow repeats itself.
const MAX_FRAMES: usize = 256;

/// `at net.minecraft.A.b(A.java:1) ~[iris-1.8.jar:?] {re:mixin}`, and what
/// Forge puts before the class: `TRANSFORMER/create@0.5.1/`.
static FRAME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^\s*at (?:([^\s(]*)/)?([\w$.-]+)\.([\w$<>-]+)\(([^)]*)\)(?: ~?\[([^\]]*)\])?")
});
/// A method in Java's own report: `j  net.a.B.c(I)V+12` or `J 12 c2 net.a.B.c(…`.
static JAVA_FRAME: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^[jJ]\s+(?:\d+\s+(?:%\s+)?(?:c1|c2|jvmci)\s+)?([\w$.]+)\.([\w$<>]+)\(")
});
static EXCEPTION: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"^(?:Exception in thread .*? )?(?:Caused by: )?((?:[\w$]+\.)+[\w$]*(?:Exception|Error|Throwable|Crash)\b.*)$",
    )
});

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// How the game starts its report, also in its log.
const REPORT: &str = "---- Minecraft Crash Report ----";
/// What the report says after the trace: the same again, piece by piece.
const DETAILS: &str = "A detailed walkthrough of the error";
/// What says in a log that it ends with a crash.
const CRASHED: [&str; 8] = [
    "Minecraft has crashed!",
    "Failed to start Minecraft",
    "Crash report saved to",
    "Incompatible mod",
    "uplicate mods",
    "Exception in thread \"main\"",
    "Preparing crash report",
    "Missing or unsupported mandatory dependencies",
];

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Frame {
    /// What stands before the class, and says which mod it is of.
    pub module: String,
    pub class: String,
    pub method: String,
    /// The jar the class came from, where a loader says it.
    pub jar: String,
    pub line: String,
}

impl Frame {
    fn read(line: &str) -> Option<Self> {
        let part = |found: Option<regex::Match<'_>>| found.map_or("", |part| part.as_str()).into();
        let quoted = || quoted(line);
        if let Some(frame) = FRAME.captures(line) {
            return Some(Self {
                module: part(frame.get(1)),
                class: part(frame.get(2)),
                method: part(frame.get(3)),
                jar: part(frame.get(5)),
                line: quoted(),
            });
        }
        let frame = JAVA_FRAME.captures(line)?;
        Some(Self {
            class: part(frame.get(1)),
            method: part(frame.get(2)),
            line: quoted(),
            ..Self::default()
        })
    }

    /// The class as a file in a jar. `None` for those of the game, its loader
    /// and Java, which are in every trace.
    pub fn file(&self) -> Option<String> {
        const NOBODYS: [&str; 17] = [
            "net.minecraft.",
            "com.mojang.",
            "java.",
            "javax.",
            "jdk.",
            "sun.",
            "com.sun.",
            "org.lwjgl.",
            "org.apache.",
            "io.netty.",
            "it.unimi.",
            "net.fabricmc.loader.",
            "org.quiltmc.loader.",
            "cpw.mods.",
            "net.minecraftforge.",
            "net.neoforged.",
            "org.spongepowered.",
        ];
        let is_nobodys = NOBODYS.iter().any(|start| self.class.starts_with(start));
        (!is_nobodys && self.class.contains('.'))
            .then(|| format!("{}.class", self.class.replace('.', "/")))
    }
}

/// The part of a crash that says where it happened.
#[derive(Debug, Default)]
pub(super) struct Trace {
    /// Whether there is a report, or the log tells of a crash.
    pub is_crash: bool,
    pub description: Option<String>,
    pub exception: Option<String>,
    /// From the innermost cause outwards.
    pub frames: Vec<Frame>,
    /// What the loader itself suspects, in the lines of the report.
    pub suspected: Vec<String>,
    /// The messages of the exceptions, which can name a mod.
    pub messages: Vec<String>,
}

impl Trace {
    /// Out of the report, else out of the log if that tells of a crash.
    pub fn find(report: Option<&[&str]>, log: &[&str]) -> Self {
        if let Some(report) = report {
            return Self::read(report);
        }
        if let Some(at) = log.iter().rposition(|line| line.contains(REPORT)) {
            return Self::read(&log[at..]);
        }
        let is_crash = |line: &&str| CRASHED.iter().any(|sign| line.contains(sign));
        match log.iter().position(is_crash) {
            // The first one: what fails while the game ends came of it.
            Some(at) => Self::read(&log[at.saturating_sub(1)..]),
            None => Self::default(),
        }
    }

    fn read(lines: &[&str]) -> Self {
        let mut trace = Self {
            is_crash: true,
            ..Self::default()
        };
        let end = lines.iter().position(|line| line.contains(DETAILS));
        let details = &lines[end.unwrap_or(lines.len())..];
        let mut sections: Vec<Vec<Frame>> = vec![Vec::new()];
        let mut count = 0;
        for line in &lines[..end.unwrap_or(lines.len())] {
            if let Some(description) = line.strip_prefix("Description: ") {
                trace.description = Some(quoted(description));
            } else if let Some(exception) = EXCEPTION.captures(line) {
                // The one in the log after this crash is another one's.
                let is_cause = line.starts_with("Caused by: ");
                if !is_cause && count > 0 {
                    break;
                }
                let message = quoted(&exception[1]);
                // The innermost says what went wrong.
                trace.exception = Some(message.clone());
                trace.messages.push(message);
                sections.push(Vec::new());
            } else if let Some(frame) = Frame::read(line)
                && count < MAX_FRAMES
            {
                count += 1;
                if let Some(section) = sections.last_mut() {
                    section.push(frame);
                }
            }
        }
        trace.frames = sections.into_iter().rev().flatten().collect();
        trace.suspected = suspected(lines);
        // Fabric doesn't repeat a trace, but Forge's has the mods there.
        if trace.frames.is_empty() {
            let frames = details.iter().filter_map(|line| Frame::read(line));
            trace.frames = frames.take(MAX_FRAMES).collect();
        }
        trace
    }
}

/// The lines after `Suspected Mods:`, which is what NeoForge, Forge and some
/// mods write: on the same line, or indented below it.
fn suspected(lines: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    let starts = |line: &&str| {
        let line = line.trim_start();
        line.starts_with("Suspected Mod")
    };
    let Some(at) = lines.iter().position(starts) else {
        return found;
    };
    let indent = |line: &str| line.len() - line.trim_start().len();
    let first = lines[at];
    if let Some((_, rest)) = first.split_once(':') {
        found.push(quoted(rest));
    }
    let below = lines[at + 1..].iter();
    found.extend(
        below
            .take_while(|line| !line.trim().is_empty() && indent(line) > indent(first))
            .take(64)
            .map(|line| quoted(line)),
    );
    found.retain(|line| !line.is_empty());
    found
}
