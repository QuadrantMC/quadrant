//! A recording of what a game does with its time and memory, which Java's own
//! Flight Recorder makes and JDK Mission Control opens.
//!
//! People pass recordings on, and by itself Java writes its command line into
//! one, with the player's access token in it, and the whole environment. So
//! the settings for it leave those events out, and [`Recording::hide`] blanks
//! the token wherever else it may have got to.

use std::{
    fs::File,
    io::{ErrorKind, Read as _, Seek as _, SeekFrom, Write as _},
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::anyhow;
use regex::Regex;

use super::java::Java;
use crate::{Result, error::ErrorCode, fs::write_file_atomically};

/// What says who uses this computer and how: the command line, the
/// environment and the other programs that run.
const PRIVATE: [&str; 5] = [
    "jdk.JVMInformation",
    "jdk.InitialEnvironmentVariable",
    "jdk.InitialSystemProperty",
    "jdk.SystemProcess",
    "jdk.ProcessStart",
];

const FOLDER: &str = "recordings";
/// From the game's folder, where Java starts, to the one the recordings are
/// in. A complete path could have a comma in it, which Java takes for the end.
const FROM_THE_GAME: &str = "../run";
/// Beyond this the oldest part goes.
const MAX_SIZE: &str = "1g";

/// A recording that a start of the game makes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recording {
    pub path: PathBuf,
}

/// One that is there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recorded {
    pub path: PathBuf,
    pub made: SystemTime,
    pub bytes: u64,
}

impl Recording {
    /// Gets a recording with `java` ready, called `name`, in the instance's
    /// folder `run`. Fails with `RecordingUnavailable` for a Java that makes
    /// none.
    pub fn prepare(java: &Java, run_folder: &Path, name: &str) -> Result<Self> {
        let unavailable = |why: &str| {
            anyhow!("{} {why}", java.program.display()).context(ErrorCode::RecordingUnavailable)
        };
        let is_free = java.major >= 11 || java.major == 8 && update_of(&java.version) >= 262;
        if !is_free {
            return Err(unavailable("is too old"));
        }
        let profile = profile_of(&java.program).ok_or_else(|| unavailable("has no recorder"))?;
        let folder = run_folder.join(FOLDER);
        std::fs::create_dir_all(&folder)?;
        let settings = without_private(&std::fs::read_to_string(profile)?)?;
        write_file_atomically(folder.join("settings.jfc"), settings)?;
        Ok(Self {
            path: folder.join(format!("{name}.jfr")),
        })
    }

    /// What Java has to be started with.
    pub fn argument(&self) -> String {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let folder = format!("{FROM_THE_GAME}/{FOLDER}");
        format!(
            "-XX:StartFlightRecording=filename={folder}/{name},settings={folder}/settings.jfc,\
             dumponexit=true,maxsize={MAX_SIZE}"
        )
    }

    /// Blanks `token` in the finished recording. Returns whether there is one:
    /// a game that is ended by force leaves none.
    pub fn hide(&self, token: Option<&str>) -> Result<bool> {
        let mut file = match File::options().read(true).write(true).open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        if let Some(token) = token.filter(|token| !token.is_empty()) {
            blank(&mut file, token.as_bytes(), 1 << 20)?;
        }
        Ok(true)
    }
}

/// The recordings in an instance's folder `run`, the newest first.
pub fn recordings(run_folder: &Path) -> Vec<Recorded> {
    let entries = std::fs::read_dir(run_folder.join(FOLDER));
    let mut found: Vec<_> = entries
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.path().extension().is_some_and(|kind| kind == "jfr"))
        .filter_map(|entry| {
            let file = entry.metadata().ok()?;
            Some(Recorded {
                path: entry.path(),
                made: file.modified().ok()?,
                bytes: file.len(),
            })
        })
        // While the game runs it is there already, and empty.
        .filter(|recorded| recorded.bytes > 0)
        .collect();
    found.sort_by_key(|recorded| std::cmp::Reverse(recorded.made));
    found
}

/// Deletes a recording of those in an instance's folder `run`. One that is
/// gone already is no failure.
pub fn delete_recording(run_folder: &Path, recording: &Path) -> Result<()> {
    let is_one = recording.extension().is_some_and(|kind| kind == "jfr");
    if !is_one || recording.parent() != Some(&run_folder.join(FOLDER)) {
        return Err(ErrorCode::InvalidRequest.into());
    }
    match std::fs::remove_file(recording) {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// The 442 of `1.8.0_442`.
fn update_of(version: &str) -> u32 {
    let update = version.split_once('_').map_or("", |(_, update)| update);
    let end = update.find(|c: char| !c.is_ascii_digit());
    update[..end.unwrap_or(update.len())].parse().unwrap_or(0)
}

/// The settings that come with a Java for finding out what is slow. OpenJ9,
/// which is in IBM's, has none.
fn profile_of(program: &Path) -> Option<PathBuf> {
    // Distributions have only a link to it on the path.
    let program = program.canonicalize().ok()?;
    let home = program.parent()?.parent()?;
    [home.join("lib"), home.join("jre").join("lib")]
        .into_iter()
        .map(|lib| lib.join("jfr").join("profile.jfc"))
        .find(|profile| profile.is_file())
}

/// `settings` with the [`PRIVATE`] events off. Fails when that can't be made
/// sure of.
fn without_private(settings: &str) -> Result<String> {
    let end = settings
        .rfind("</configuration>")
        .ok_or_else(|| anyhow!("unknown settings").context(ErrorCode::RecordingUnavailable))?;
    let names = PRIVATE.map(regex::escape).join("|");
    let event = Regex::new(&format!(
        r#"(?s)<event\s+name="(?:{names})"\s*(?:/>|>.*?</event>)"#
    ))?;
    let mut kept = event.replace_all(&settings[..end], "").into_owned();
    // One that isn't named may be on by itself.
    for name in PRIVATE {
        kept.push_str(&format!(
            "  <event name=\"{name}\"><setting name=\"enabled\">false</setting></event>\n"
        ));
    }
    Ok(kept + &settings[end..])
}

/// Overwrites every `secret` in `file` with as many stars. A recording has text
/// as plain bytes, and where each part begins, so nothing may move.
fn blank(file: &mut File, secret: &[u8], step: usize) -> std::io::Result<()> {
    let stars = vec![b'*'; secret.len()];
    let mut window = Vec::new();
    // Where `window` begins in the file.
    let mut at = 0;
    loop {
        file.seek(SeekFrom::Start(at + window.len() as u64))?;
        let read = (&*file).take(step as u64).read_to_end(&mut window)?;
        if read == 0 {
            return file.sync_all();
        }
        let mut from = 0;
        while let Some(found) = find(&window[from..], secret) {
            file.seek(SeekFrom::Start(at + (from + found) as u64))?;
            file.write_all(&stars)?;
            from += found + secret.len();
        }
        // The next one can begin at the end of this part.
        let done = window.len().saturating_sub(secret.len() - 1).max(from);
        window.drain(..done);
        at += done as u64;
    }
}

fn find(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    let first = *wanted.first()?;
    let mut from = 0;
    while let Some(at) = bytes[from..].iter().position(|byte| *byte == first) {
        let at = from + at;
        if bytes[at..].starts_with(wanted) {
            return Some(at);
        }
        from = at + 1;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = r#"<?xml version="1.0"?>
<configuration version="2.0">
    <event name="jdk.JVMInformation">
      <setting name="enabled">true</setting>
    </event>
    <event name="jdk.GarbageCollection">
      <setting name="enabled" control="gc">true</setting>
    </event>
    <event name="jdk.ProcessStart"/>
    <control><selection name="gc"/></control>
</configuration>
"#;

    fn java(dir: &Path, version: &str, major: u32) -> Java {
        let program = dir.join("bin").join("java");
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::write(&program, "").unwrap();
        Java {
            program,
            major,
            version: version.to_string(),
            vendor: None,
            arch: None,
            managed: true,
        }
    }

    #[test]
    fn a_recording_leaves_out_what_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let java = java(&dir.path().join("java"), "21.0.5", 21);
        let run = dir.path().join("a, b/run");
        let refused = Recording::prepare(&java, &run, "x").unwrap_err();
        assert_eq!(
            crate::error::user_facing(refused).to_string(),
            "errorRecordingUnavailable"
        );

        let jfr = dir.path().join("java/lib/jfr");
        std::fs::create_dir_all(&jfr).unwrap();
        std::fs::write(jfr.join("profile.jfc"), PROFILE).unwrap();
        let recording = Recording::prepare(&java, &run, "x").unwrap();
        assert_eq!(recording.path, run.join("recordings/x.jfr"));
        assert_eq!(
            recording.argument(),
            "-XX:StartFlightRecording=filename=../run/recordings/x.jfr,\
             settings=../run/recordings/settings.jfc,dumponexit=true,maxsize=1g"
        );
        let settings = std::fs::read_to_string(run.join("recordings/settings.jfc")).unwrap();
        for name in PRIVATE {
            let off = format!("name=\"{name}\"><setting name=\"enabled\">false</setting>");
            assert_eq!(settings.matches(name).count(), 1, "{settings}");
            assert!(settings.contains(&off), "{settings}");
        }
        assert!(settings.contains("control=\"gc\">true"));
        assert!(settings.ends_with("</configuration>\n"));
    }

    #[test]
    fn a_java_that_would_refuse_is_not_asked() {
        let dir = tempfile::tempdir().unwrap();
        let jfr = dir.path().join("lib/jfr");
        std::fs::create_dir_all(&jfr).unwrap();
        std::fs::write(jfr.join("profile.jfc"), PROFILE).unwrap();
        for (version, major, works) in [
            ("1.8.0_202", 8, false),
            ("1.8.0_442-b06", 8, true),
            ("1.8.0", 8, false),
            ("10.0.2", 10, false),
            ("11.0.2", 11, true),
        ] {
            let java = java(dir.path(), version, major);
            let made = Recording::prepare(&java, dir.path(), "x");
            assert_eq!(made.is_ok(), works, "{version}");
        }
    }

    #[test]
    fn the_token_goes_wherever_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x");
        let secret = b"secret";
        for text in [
            &b"secret"[..],
            b"a secret and another secretsecret.",
            b"sesecret secre",
            b"nothing",
        ] {
            for step in 1..=text.len() {
                std::fs::write(&path, text).unwrap();
                let mut file = File::options().read(true).write(true).open(&path).unwrap();
                blank(&mut file, secret, step).unwrap();
                let expected = String::from_utf8_lossy(text).replace("secret", "******");
                assert_eq!(std::fs::read_to_string(&path).unwrap(), expected, "{step}");
            }
        }
        let recording = Recording { path };
        assert!(recording.hide(Some("nothing")).unwrap());
        assert_eq!(std::fs::read(&recording.path).unwrap(), b"*******");
        std::fs::remove_file(&recording.path).unwrap();
        assert!(!recording.hide(Some("nothing")).unwrap());
    }

    #[test]
    fn the_newest_recording_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        assert!(recordings(dir.path()).is_empty());
        let folder = dir.path().join(FOLDER);
        std::fs::create_dir_all(&folder).unwrap();
        for (name, text, age) in [
            ("old.jfr", "12", 60),
            ("new.jfr", "123", 1),
            ("running.jfr", "", 0),
            ("settings.jfc", "1", 0),
        ] {
            std::fs::write(folder.join(name), text).unwrap();
            let file = File::options().write(true).open(folder.join(name)).unwrap();
            let made = SystemTime::now() - std::time::Duration::from_secs(age);
            file.set_modified(made).unwrap();
        }
        let found = recordings(dir.path());
        let names: Vec<_> = found
            .iter()
            .map(|recorded| (recorded.path.file_name().unwrap().to_str(), recorded.bytes))
            .collect();
        assert_eq!(names, [(Some("new.jfr"), 3), (Some("old.jfr"), 2)]);
    }
}
