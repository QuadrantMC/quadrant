//! Shortcuts that start the app and have it play one instance: a desktop file
//! on Linux, a link on Windows and a small app on macOS.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, anyhow};
use quadrant_core::{
    Result,
    error::ErrorCode,
    fs::{is_portable_file_name, is_refused_in_names},
};

use super::Launcher;
use crate::QuadrantHost;

/// The argument of the app that a shortcut has, before the instance's id.
pub const PLAY: &str = "--play";
/// The argument after it, before the modpack that is to be played with it.
pub const MODPACK: &str = "--modpack";

/// The folder of the app and `quadrantmc` when they aren't told of another.
const DATA_FOLDER: &str = "dev.mrquantumoff.mcmodpackmanager";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Desktop,
    /// Where the system lists programs.
    Menu,
}

/// How the app is started on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStart {
    pub program: PathBuf,
    pub arguments: Vec<OsString>,
}

impl AppStart {
    /// Starts `program`, the app, on the data folder that `host` uses.
    pub fn new(program: PathBuf, host: &QuadrantHost) -> Result<Self> {
        let data_dir = &host.options().data_dir;
        let usual = dirs::data_dir().map(|folder| folder.join(DATA_FOLDER));
        let arguments = match usual.as_ref() == Some(data_dir) {
            true => Vec::new(),
            false => vec!["--data-dir".into(), std::path::absolute(data_dir)?.into()],
        };
        Ok(Self { program, arguments })
    }
}

impl Launcher {
    /// Makes a shortcut that has `app` play the instance, and returns where it
    /// is. One that is there already is taken for it. With a `modpack` it plays
    /// that and is called after it, since others can share the instance.
    pub fn make_shortcut(
        &self,
        id: &str,
        modpack: Option<&str>,
        place: Place,
        app: AppStart,
    ) -> Result<PathBuf> {
        let instance = self.inner.instances.get(id)?;
        // Windows starts the Store's version only by its own entry.
        if app.program.iter().any(|part| part == "WindowsApps") {
            return Err(ErrorCode::ShortcutUnavailable.into());
        }
        let folder = folder(place)
            .ok_or_else(|| anyhow!("no folder for it").context(ErrorCode::ShortcutUnavailable))?;
        make(
            &folder,
            modpack.unwrap_or(&instance.name),
            id,
            modpack,
            &app,
        )
    }
}

fn make(
    folder: &Path,
    name: &str,
    id: &str,
    modpack: Option<&str>,
    app: &AppStart,
) -> Result<PathBuf> {
    std::fs::create_dir_all(folder)?;
    let file_name = file_name(name);
    let mut arguments = app.arguments.clone();
    arguments.extend([PLAY.into(), id.into()]);
    if let Some(modpack) = modpack {
        arguments.extend([MODPACK.into(), modpack.into()]);
    }
    let shortcut = system::Shortcut::new(name, &app.program, &arguments)?;
    for number in 1.. {
        let numbered = match number {
            1 => file_name.clone(),
            number => format!("{file_name} {number}"),
        };
        let path = folder.join(format!("{numbered}.{}", system::KIND));
        if path.symlink_metadata().is_err() {
            shortcut
                .write(&path)
                .with_context(|| format!("couldn't write {}", path.display()))?;
            return Ok(path);
        }
        if shortcut.is_at(&path) {
            return Ok(path);
        }
    }
    unreachable!("the numbers don't end")
}

/// The name as far as a file can have it.
fn file_name(name: &str) -> String {
    let kept = name.replace(is_refused_in_names, " ");
    let kept = kept.trim_matches(|c: char| c.is_whitespace() || c == '.');
    if is_portable_file_name(kept) {
        kept.to_string()
    } else {
        "Minecraft".to_string()
    }
}

/// The Flatpak's id, if this is it. Only the host's `flatpak` can start it.
#[cfg(not(any(windows, target_os = "macos")))]
fn flatpak() -> Option<String> {
    std::env::var("FLATPAK_ID").ok().filter(|id| !id.is_empty())
}

fn folder(place: Place) -> Option<PathBuf> {
    match place {
        // A Flatpak isn't always told where it is.
        Place::Desktop => dirs::desktop_dir().or_else(|| {
            let desktop = dirs::home_dir()?.join("Desktop");
            desktop.is_dir().then_some(desktop)
        }),
        #[cfg(windows)]
        Place::Menu => Some(dirs::data_dir()?.join(r"Microsoft\Windows\Start Menu\Programs")),
        #[cfg(target_os = "macos")]
        Place::Menu => Some(dirs::home_dir()?.join("Applications")),
        // A Flatpak has a data folder of its own, which no menu looks into.
        #[cfg(not(any(windows, target_os = "macos")))]
        Place::Menu => match flatpak() {
            Some(_) => {
                let data = std::env::var_os("HOST_XDG_DATA_HOME").map(PathBuf::from);
                let data = data.or_else(|| Some(dirs::home_dir()?.join(".local/share")));
                Some(data?.join("applications"))
            }
            None => Some(dirs::data_dir()?.join("applications")),
        },
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use std::{ffi::OsString, os::unix::fs::OpenOptionsExt as _, path::Path};

    use quadrant_core::Result;

    pub const KIND: &str = "desktop";
    /// The icon that the packages install, under the app's name.
    const ICON: &str = "quadrant_next";

    pub struct Shortcut(String);

    impl Shortcut {
        pub fn new(name: &str, program: &Path, arguments: &[OsString]) -> Result<Self> {
            let flatpak = super::flatpak();
            let (icon, start) = match &flatpak {
                Some(id) => (id.as_str(), vec!["flatpak".into(), "run".into(), id.into()]),
                None => (ICON, vec![program.as_os_str().to_owned()]),
            };
            Ok(Self(entry(name, icon, start.iter().chain(arguments))))
        }

        /// Desktops only start a file from the desktop that may be run.
        pub fn write(&self, path: &Path) -> Result<()> {
            let mut file = std::fs::File::options()
                .create_new(true)
                .write(true)
                .mode(0o755)
                .open(path)?;
            std::io::Write::write_all(&mut file, self.0.as_bytes())?;
            Ok(())
        }

        pub fn is_at(&self, path: &Path) -> bool {
            std::fs::read_to_string(path).is_ok_and(|text| text == self.0)
        }
    }

    pub(super) fn entry<'a>(
        name: &str,
        icon: &str,
        start: impl Iterator<Item = &'a OsString>,
    ) -> String {
        let start: Vec<_> = start.map(|word| quoted(&word.to_string_lossy())).collect();
        format!(
            "[Desktop Entry]\nType=Application\nName={}\nIcon={}\nExec={}\nTerminal=false\n\
             Categories=Game;\n",
            text(name),
            text(icon),
            text(&start.join(" ")),
        )
    }

    /// A word of `Exec`, in the quotes the specification has for it. `%` would
    /// begin a field code.
    fn quoted(word: &str) -> String {
        let mut quoted = String::from('"');
        for character in word.chars() {
            match character {
                '"' | '`' | '$' | '\\' => quoted.extend(['\\', character]),
                '%' => quoted.push_str("%%"),
                character => quoted.push(character),
            }
        }
        quoted + "\""
    }

    /// Any value of a desktop file, on one line.
    fn text(value: &str) -> String {
        value
            .replace('\\', r"\\")
            .replace('\n', r"\n")
            .replace('\r', r"\r")
            .replace('\t', r"\t")
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::{
        ffi::OsString,
        fs::Permissions,
        os::unix::fs::PermissionsExt as _,
        path::{Path, PathBuf},
    };

    use quadrant_core::Result;

    pub const KIND: &str = "app";

    pub struct Shortcut {
        name: String,
        script: String,
    }

    impl Shortcut {
        pub fn new(name: &str, program: &Path, arguments: &[OsString]) -> Result<Self> {
            let words = std::iter::once(program.as_os_str()).chain(arguments.iter().map(|a| &**a));
            let words: Vec<_> = words
                .map(|word| format!("'{}'", word.to_string_lossy().replace('\'', r"'\''")))
                .collect();
            Ok(Self {
                name: name.to_string(),
                script: format!("#!/bin/sh\nexec {}\n", words.join(" ")),
            })
        }

        fn script_in(path: &Path) -> PathBuf {
            path.join("Contents/MacOS/play")
        }

        pub fn write(&self, path: &Path) -> Result<()> {
            let script = Self::script_in(path);
            std::fs::create_dir_all(script.parent().unwrap_or(path))?;
            std::fs::write(&script, &self.script)?;
            std::fs::set_permissions(&script, Permissions::from_mode(0o755))?;
            let name = self
                .name
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let about = format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\n\
                 <key>CFBundleExecutable</key><string>play</string>\n\
                 <key>CFBundleName</key><string>{name}</string>\n\
                 <key>CFBundlePackageType</key><string>APPL</string>\n\
                 <key>LSUIElement</key><true/>\n</dict></plist>\n"
            );
            std::fs::write(path.join("Contents/Info.plist"), about)?;
            Ok(())
        }

        pub fn is_at(&self, path: &Path) -> bool {
            std::fs::read_to_string(Self::script_in(path)).is_ok_and(|text| text == self.script)
        }
    }
}

#[cfg(windows)]
#[path = "shortcut/windows.rs"]
mod system;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_becomes_one_a_file_can_have() {
        for (name, expected) in [
            ("Острови & Isles", "Острови & Isles"),
            ("../../.bashrc", "bashrc"),
            ("a/b\\c:d\n", "a b c d"),
            ("con", "Minecraft"),
            ("???", "Minecraft"),
        ] {
            assert_eq!(file_name(name), expected);
        }
    }

    #[test]
    fn making_it_again_finds_it_and_another_one_gets_a_number() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppStart {
            program: std::env::current_exe().unwrap(),
            arguments: Vec::new(),
        };
        let make = |id| make(dir.path(), "Isles", id, None, &app).unwrap();
        let first = make("isles");
        assert!(first.exists());
        assert_eq!(make("isles"), first);
        let second = make("isles-2");
        assert_ne!(second, first);
        assert_eq!(make("isles-2"), second);
    }

    #[test]
    fn modpacks_that_share_an_instance_have_shortcuts_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let app = AppStart {
            program: std::env::current_exe().unwrap(),
            arguments: Vec::new(),
        };
        let make = |pack| make(dir.path(), "Isles", "isles", pack, &app).unwrap();
        let (alpha, beta) = (make(Some("Alpha")), make(Some("Beta")));
        assert_ne!(alpha, beta);
        assert_ne!(make(None), alpha);
        assert_eq!(make(Some("Beta")), beta);
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    #[test]
    fn nothing_in_a_name_or_a_folder_becomes_a_command() {
        let start = ["/my \"games\"/$HOME/100%/q", PLAY, "isles"].map(OsString::from);
        let entry = system::entry("Isles\nExec=evil", "icon", start.iter());
        let line = |key: &str| {
            let lines: Vec<_> = entry.lines().filter(|line| line.starts_with(key)).collect();
            assert_eq!(lines.len(), 1, "{entry}");
            lines[0].to_string()
        };
        assert_eq!(line("Name="), r"Name=Isles\nExec=evil");
        let expected = r#"Exec="/my \\"games\\"/\\$HOME/100%%/q" "--play" "isles""#;
        assert_eq!(line("Exec="), expected);
    }
}
