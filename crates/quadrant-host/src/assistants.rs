//! The AI assistants on this computer that can use Quadrant, through the MCP
//! server that `quadrantmc mcp serve` is.
//!
//! Each of them has a file with the servers it starts. Quadrant's is one entry
//! there, [`NAME`], and that entry is the whole setting: nothing is kept in
//! Quadrant's own config. The rest of the file stays as the user wrote it, with
//! its comments, and a file that can't be read is left alone.

use std::{
    fs,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, anyhow, bail};
use jsonc_parser::{
    ParseOptions,
    cst::{CstInputValue, CstObject, CstRootNode},
    json,
};
use quadrant_core::fs::rewrite_file;
use toml_edit::{Array, DocumentMut, Item, Table, TableLike, value};

/// What the server is called in every assistant.
pub const NAME: &str = "quadrant";

/// What makes `quadrantmc` the server.
const SERVE: [&str; 2] = ["mcp", "serve"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assistant {
    Claude,
    Codex,
    OpenCode,
}

/// Whether an assistant can use Quadrant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    /// It was never used on this computer.
    NotFound,
    Off,
    /// With the program it starts and its arguments.
    On(Vec<String>),
}

impl Assistant {
    pub const ALL: [Self; 3] = [Self::Claude, Self::Codex, Self::OpenCode];

    /// Its own name, in every language.
    pub fn title(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code",
            Self::Codex => "Codex",
            Self::OpenCode => "opencode",
        }
    }

    /// What it is called where it is typed.
    pub fn id(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::OpenCode => "opencode",
        }
    }
}

/// Where the assistants keep their files, and how they start the server.
#[derive(Clone, Debug)]
pub struct Assistants {
    /// Has Claude's file, and a folder of its own beside it.
    claude: PathBuf,
    /// Whether `claude` is that folder itself.
    claude_was_moved: bool,
    codex: PathBuf,
    opencode: PathBuf,
    /// `quadrantmc` and its arguments.
    server: Vec<String>,
}

impl Assistants {
    /// Those of the user. The server gets `options` of `quadrantmc` too.
    pub fn of_user(options: &[String]) -> Result<Self> {
        let home = dirs::home_dir().context("no home folder on this system")?;
        let mut found = Self::in_home(&home, server(options)?);
        let chosen = |name| {
            let folder = std::env::var_os(name).map(PathBuf::from);
            folder.filter(|folder| folder.is_absolute())
        };
        if let Some(folder) = chosen("CLAUDE_CONFIG_DIR") {
            found.claude = folder;
            found.claude_was_moved = true;
        }
        if let Some(folder) = chosen("CODEX_HOME") {
            found.codex = folder;
        }
        // A Flatpak has a folder of its own under the usual name.
        let config = match flatpak() {
            Some(_) => "HOST_XDG_CONFIG_HOME",
            None => "XDG_CONFIG_HOME",
        };
        if let Some(folder) = chosen(config) {
            found.opencode = folder.join("opencode");
        }
        Ok(found)
    }

    /// Those with their files where they are by default in `home`, which start
    /// `server`.
    pub fn in_home(home: &Path, server: Vec<String>) -> Self {
        Self {
            claude: home.to_path_buf(),
            claude_was_moved: false,
            codex: home.join(".codex"),
            // On Windows and macOS too.
            opencode: home.join(".config").join("opencode"),
            server,
        }
    }

    /// The file with the servers of `assistant`, which need not exist.
    pub fn file(&self, assistant: Assistant) -> PathBuf {
        match assistant {
            Assistant::Claude => self.claude.join(".claude.json"),
            Assistant::Codex => self.codex.join("config.toml"),
            Assistant::OpenCode => {
                let with_comments = self.opencode.join("opencode.jsonc");
                match with_comments.is_file() {
                    true => with_comments,
                    false => self.opencode.join("opencode.json"),
                }
            }
        }
    }

    fn is_found(&self, assistant: Assistant) -> bool {
        match assistant {
            Assistant::Claude if self.claude_was_moved => self.claude.is_dir(),
            Assistant::Claude => {
                self.file(assistant).is_file() || self.claude.join(".claude").is_dir()
            }
            Assistant::Codex => self.codex.is_dir(),
            Assistant::OpenCode => self.opencode.is_dir(),
        }
    }

    pub fn access(&self, assistant: Assistant) -> Result<Access> {
        if !self.is_found(assistant) {
            return Ok(Access::NotFound);
        }
        let file = self.file(assistant);
        let text = read(&file)?;
        let started = match assistant {
            Assistant::Codex => started_by_toml(&text),
            Assistant::Claude | Assistant::OpenCode => started_by_json(assistant, &text),
        };
        let started = started.with_context(|| unreadable(&file))?;
        Ok(started.map_or(Access::Off, Access::On))
    }

    /// Lets `assistant` use Quadrant or no longer. Either is fine when it is so
    /// already.
    pub fn set(&self, assistant: Assistant, on: bool) -> Result<()> {
        if !self.is_found(assistant) {
            bail!("{} wasn't found on this computer", assistant.title());
        }
        let file = self.file(assistant);
        let text = read(&file)?;
        let server = on.then_some(self.server.as_slice());
        let changed = match assistant {
            Assistant::Codex => change_toml(&text, server),
            Assistant::Claude | Assistant::OpenCode => change_json(assistant, &text, server),
        };
        let changed = changed.with_context(|| unreadable(&file))?;
        if changed == text {
            return Ok(());
        }
        // People link these files to where they keep their settings, and the one
        // of Claude isn't for others to read.
        Ok(rewrite_file(&file, changed)?)
    }

    /// Has the assistants that start a Quadrant that is gone start this one: an
    /// AppImage was moved, or another package was installed.
    pub fn repair(&self) {
        for assistant in Assistant::ALL {
            let is_gone = match self.access(assistant) {
                Ok(Access::On(started)) => is_gone(&started),
                Ok(Access::Off | Access::NotFound) => false,
                Err(error) => {
                    log::debug!("Couldn't look at {}: {error:#}", assistant.title());
                    false
                }
            };
            if is_gone && let Err(error) = self.set(assistant, true) {
                log::warn!("Couldn't repair {}: {error:#}", assistant.title());
            }
        }
    }
}

fn is_gone(started: &[String]) -> bool {
    let Some((program, arguments)) = started.split_first() else {
        return false;
    };
    let program = Path::new(program);
    let is_ours = arguments.windows(SERVE.len()).any(|words| words == SERVE);
    is_ours && program.is_absolute() && !program.exists()
}

fn read(file: &Path) -> Result<String> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| unreadable(file)),
    }
}

fn unreadable(file: &Path) -> String {
    format!("couldn't understand {}", file.display())
}

/// The Flatpak's id, if this is it.
fn flatpak() -> Option<String> {
    let id = std::env::var("FLATPAK_ID").ok();
    id.filter(|id| !id.is_empty())
}

/// How a program outside of Quadrant starts the server of this install.
fn server(options: &[String]) -> Result<Vec<String>> {
    let program = if let Some(id) = flatpak() {
        vec![
            "flatpak".to_string(),
            "run".to_string(),
            "--command=quadrantmc".to_string(),
            id,
        ]
    } else if let Some(image) = std::env::var_os("APPIMAGE") {
        // The app in it passes this on to the command beside it.
        vec![in_text(Path::new(&image))?]
    } else {
        vec![in_text(&command_beside(&std::env::current_exe()?)?)?]
    };
    let words = SERVE.map(str::to_string);
    Ok(program
        .into_iter()
        .chain(words)
        .chain(options.iter().cloned())
        .collect())
}

/// The `quadrantmc` that came with the program `exe`, which may be it.
pub fn command_beside(exe: &Path) -> Result<PathBuf> {
    let name = format!("quadrantmc{}", std::env::consts::EXE_SUFFIX);
    // Windows lets nobody start the Store's version by its path.
    if exe.iter().any(|part| part == "WindowsApps") {
        let local = dirs::data_local_dir().context("no folder for local data")?;
        return Ok(local.join("Microsoft").join("WindowsApps").join(name));
    }
    let command = exe.with_file_name(name);
    match command.is_file() {
        true => Ok(command),
        false => bail!("{} is missing", command.display()),
    }
}

fn in_text(path: &Path) -> Result<String> {
    let text = path.to_str().map(str::to_string);
    text.ok_or_else(|| anyhow!("{} can't be written down", path.display()))
}

/// JSON with the comments and trailing commas that Claude and opencode take.
fn parse_json(text: &str) -> Result<CstRootNode> {
    Ok(CstRootNode::parse(text, &ParseOptions::default())?)
}

/// The object that has the servers by their names. opencode has had two places
/// for it. Its second version reads the first one as well, so the second is only
/// used where it is there already.
fn servers_in(assistant: Assistant, root: &CstObject) -> Option<CstObject> {
    match assistant {
        Assistant::OpenCode => {
            let all = root.object_value("mcp")?;
            let newer = all.object_value("servers");
            // A server that somebody called that has a type.
            Some(newer.filter(|it| it.get("type").is_none()).unwrap_or(all))
        }
        Assistant::Claude | Assistant::Codex => root.object_value("mcpServers"),
    }
}

/// The objects that can have Quadrant's entry.
fn places_in(assistant: Assistant, root: &CstObject) -> Vec<CstObject> {
    let newest = servers_in(assistant, root);
    let all = match assistant {
        Assistant::OpenCode => root.object_value("mcp"),
        Assistant::Claude | Assistant::Codex => None,
    };
    newest.into_iter().chain(all).collect()
}

fn started_by_json(assistant: Assistant, text: &str) -> Result<Option<Vec<String>>> {
    let parsed = parse_json(text)?;
    let Some(root) = parsed.object_value() else {
        return Ok(None);
    };
    let mut places = places_in(assistant, &root).into_iter();
    let Some(entry) = places.find_map(|servers| servers.object_value(NAME)) else {
        return Ok(None);
    };
    let entry = entry.to_serde_value().unwrap_or_default();
    if entry["enabled"] == false || entry["disabled"] == true {
        return Ok(None);
    }
    let words = |value: &serde_json::Value| -> Vec<String> {
        match value {
            serde_json::Value::String(word) => vec![word.clone()],
            serde_json::Value::Array(words) => {
                let words = words.iter().filter_map(|word| word.as_str());
                words.map(str::to_string).collect()
            }
            _ => Vec::new(),
        }
    };
    Ok(Some(
        [words(&entry["command"]), words(&entry["args"])].concat(),
    ))
}

fn change_json(assistant: Assistant, text: &str, server: Option<&[String]>) -> Result<String> {
    let parsed = parse_json(text)?;
    // Only in an empty file is there nothing yet.
    let is_object = parsed
        .value()
        .is_none_or(|value| value.as_object().is_some());
    if !is_object {
        bail!("it isn't an object");
    }
    let Some(server) = server else {
        let root = parsed.object_value();
        for servers in root.iter().flat_map(|root| places_in(assistant, root)) {
            if let Some(entry) = servers.get(NAME) {
                entry.remove();
            }
        }
        return Ok(parsed.to_string());
    };
    let root = parsed.object_value_or_set();
    let (key, entry) = match assistant {
        Assistant::OpenCode => (
            "mcp",
            json!({ "type": "local", "command": (words(server)) }),
        ),
        Assistant::Claude | Assistant::Codex => {
            let (program, arguments) = server.split_first().context("no server to start")?;
            let program = program.clone();
            let arguments = words(arguments);
            let entry = json!({ "type": "stdio", "command": program, "args": arguments });
            ("mcpServers", entry)
        }
    };
    let servers = match servers_in(assistant, &root) {
        Some(servers) => servers,
        None => root
            .object_value_or_create(key)
            .with_context(|| format!("{key} isn't an object"))?,
    };
    for place in places_in(assistant, &root) {
        if let Some(entry) = place.get(NAME) {
            entry.remove();
        }
    }
    servers.append(NAME, entry);
    Ok(parsed.to_string())
}

fn words(words: &[String]) -> CstInputValue {
    CstInputValue::Array(words.iter().cloned().map(CstInputValue::String).collect())
}

const SERVERS: &str = "mcp_servers";

fn started_by_toml(text: &str) -> Result<Option<Vec<String>>> {
    let parsed: DocumentMut = text.parse()?;
    let servers = parsed.get(SERVERS).and_then(Item::as_table_like);
    let entry = servers.and_then(|servers| servers.get(NAME)?.as_table_like());
    let is_on = |entry: &&dyn TableLike| {
        let enabled = entry.get("enabled").and_then(Item::as_bool);
        enabled.unwrap_or(true)
    };
    let Some(entry) = entry.filter(is_on) else {
        return Ok(None);
    };
    let program = entry.get("command").and_then(Item::as_str);
    let arguments = entry.get("args").and_then(Item::as_array);
    let arguments = arguments
        .into_iter()
        .flatten()
        .filter_map(|word| word.as_str());
    Ok(Some(
        program
            .into_iter()
            .chain(arguments)
            .map(str::to_string)
            .collect(),
    ))
}

fn change_toml(text: &str, server: Option<&[String]>) -> Result<String> {
    let mut parsed: DocumentMut = text.parse()?;
    let Some(server) = server else {
        let servers = parsed.get_mut(SERVERS).and_then(Item::as_table_like_mut);
        if let Some(servers) = servers {
            servers.remove(NAME);
        }
        return Ok(parsed.to_string());
    };
    let (program, arguments) = server.split_first().context("no server to start")?;
    let servers = parsed.entry(SERVERS).or_insert_with(|| {
        let mut servers = Table::new();
        // Without a line of its own.
        servers.set_implicit(true);
        servers.into()
    });
    let servers = servers
        .as_table_like_mut()
        .with_context(|| format!("{SERVERS} isn't a table"))?;
    let mut entry = Table::new();
    entry.insert("command", value(program));
    entry.insert("args", value(arguments.iter().collect::<Array>()));
    servers.insert(NAME, entry.into());
    Ok(parsed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn in_home(home: &Path) -> Assistants {
        Assistants::in_home(
            home,
            ["/opt/quadrantmc", "mcp", "serve"]
                .map(str::to_string)
                .into(),
        )
    }

    /// A home where all three were used.
    fn home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        for folder in [".claude", ".codex", ".config/opencode"] {
            fs::create_dir_all(home.path().join(folder)).unwrap();
        }
        home
    }

    #[test]
    fn each_is_turned_on_and_off_again() {
        let home = home();
        let assistants = in_home(home.path());
        for assistant in Assistant::ALL {
            assert_eq!(assistants.access(assistant).unwrap(), Access::Off);
            for _ in 0..2 {
                assistants.set(assistant, true).unwrap();
                let on = Access::On(assistants.server.clone());
                assert_eq!(assistants.access(assistant).unwrap(), on, "{assistant:?}");
            }
            assistants.set(assistant, false).unwrap();
            assistants.set(assistant, false).unwrap();
            assert_eq!(assistants.access(assistant).unwrap(), Access::Off);
        }
    }

    #[test]
    fn one_that_was_never_used_gets_no_file() {
        let home = tempfile::tempdir().unwrap();
        let assistants = in_home(home.path());
        for assistant in Assistant::ALL {
            assert_eq!(assistants.access(assistant).unwrap(), Access::NotFound);
            assert!(assistants.set(assistant, true).is_err());
            assistants.repair();
        }
        assert_eq!(fs::read_dir(home.path()).unwrap().count(), 0);
    }

    #[test]
    fn the_rest_of_a_file_stays_as_it_is() {
        let home = home();
        let assistants = in_home(home.path());
        let codex = "# mine\nmodel = \"x\"\n\n[mcp_servers.other] # keep\ncommand = 'a'\n";
        let claude = "{\n  \"b\": 1,\n  \"a\": 12345678901234567890123,\n  \"mcpServers\": {\n    \"other\": { \"command\": \"a\" }\n  }\n}\n";
        let opencode = "{\n  // mine\n  \"mcp\": {\n    \"other\": { \"type\": \"local\", \"command\": [\"a\"] },\n  },\n}\n";
        fs::write(
            home.path().join(".config/opencode/opencode.jsonc"),
            opencode,
        )
        .unwrap();
        fs::write(assistants.file(Assistant::Codex), codex).unwrap();
        fs::write(assistants.file(Assistant::Claude), claude).unwrap();
        for (assistant, before) in Assistant::ALL.into_iter().zip([claude, codex, opencode]) {
            let now = || fs::read_to_string(assistants.file(assistant)).unwrap();
            assistants.set(assistant, true).unwrap();
            for line in before
                .lines()
                .filter(|line| line.contains(['#', '/', '1', 'm']))
            {
                assert!(
                    now().contains(line.trim_end_matches(',')),
                    "{line} in {}",
                    now()
                );
            }
            assistants.set(assistant, false).unwrap();
            let without_commas = |text: &str| text.replace([',', ' ', '\n'], "");
            assert_eq!(without_commas(&now()), without_commas(before));
        }
    }

    #[test]
    fn opencode_keeps_to_the_form_its_file_has() {
        let server = ["/opt/quadrantmc".to_string()];
        let change = |text: &str| {
            let changed = change_json(Assistant::OpenCode, text, Some(&server)).unwrap();
            serde_json::from_str::<serde_json::Value>(&changed).unwrap()
        };
        let newer = change(r#"{"mcp": {"servers": {}, "quadrant": {"type": "local"}}}"#);
        assert_eq!(newer["mcp"]["servers"]["quadrant"]["command"][0], server[0]);
        assert!(newer["mcp"]["quadrant"].is_null());
        let called_that = change(r#"{"mcp": {"servers": {"type": "remote"}}}"#);
        assert_eq!(called_that["mcp"]["quadrant"]["command"][0], server[0]);
        assert_eq!(change("")["mcp"]["quadrant"]["type"], "local");
    }

    #[test]
    fn one_the_user_turned_off_is_off() {
        for text in [
            r#"{"mcp": {"quadrant": {"command": ["a"], "enabled": false}}}"#,
            r#"{"mcp": {"servers": {"quadrant": {"command": ["a"], "disabled": true}}}}"#,
        ] {
            assert_eq!(started_by_json(Assistant::OpenCode, text).unwrap(), None);
        }
        let codex = "[mcp_servers.quadrant]\ncommand = 'a'\nenabled = false\n";
        assert_eq!(started_by_toml(codex).unwrap(), None);
    }

    #[test]
    fn a_file_that_makes_no_sense_is_left_alone() {
        let home = home();
        let assistants = in_home(home.path());
        for (assistant, text) in [
            (Assistant::Claude, "{ \"mcpServers\": "),
            (Assistant::Claude, "[]"),
            (Assistant::Claude, "{\"mcpServers\": 1}"),
            (Assistant::Codex, "mcp_servers = 1"),
            (Assistant::Codex, "= ="),
            (Assistant::OpenCode, "{\"mcp\": []}"),
        ] {
            let file = assistants.file(assistant);
            fs::write(&file, text).unwrap();
            assert!(assistants.set(assistant, true).is_err(), "{text}");
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_stays_a_link_and_private() {
        use std::os::unix::fs::{PermissionsExt as _, symlink};
        let home = home();
        let assistants = in_home(home.path());
        let kept = home.path().join("dotfiles.json");
        fs::write(&kept, "{}").unwrap();
        fs::set_permissions(&kept, fs::Permissions::from_mode(0o600)).unwrap();
        let file = assistants.file(Assistant::Claude);
        symlink(&kept, &file).unwrap();
        assistants.set(Assistant::Claude, true).unwrap();
        assert!(fs::symlink_metadata(&file).unwrap().is_symlink());
        assert!(fs::read_to_string(&kept).unwrap().contains(NAME));
        assert_eq!(
            fs::metadata(&kept).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn only_an_entry_of_a_quadrant_that_is_gone_is_repaired() {
        let home = home();
        let there = home.path().join("other-quadrantmc");
        fs::write(&there, "").unwrap();
        let there = there.to_str().unwrap();
        for (program, arguments, is_repaired) in [
            ("/gone/quadrantmc", "mcp serve", true),
            (there, "mcp serve", false),
            ("quadrantmc", "mcp serve", false),
            ("/gone/else", "start", false),
        ] {
            let words = std::iter::once(program).chain(arguments.split(' '));
            let old: Vec<_> = words.map(str::to_string).collect();
            let before = Assistants::in_home(home.path(), old.clone());
            before.set(Assistant::Codex, true).unwrap();
            let assistants = in_home(home.path());
            assistants.repair();
            let now = if is_repaired {
                assistants.server.clone()
            } else {
                old
            };
            assert_eq!(
                assistants.access(Assistant::Codex).unwrap(),
                Access::On(now)
            );
        }
    }
}
