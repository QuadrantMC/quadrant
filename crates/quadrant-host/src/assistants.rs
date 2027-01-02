//! The AI assistants on this computer that can use Quadrant, through the MCP
//! server that `quadrantmc mcp serve` is.
//!
//! Each of them has a file with the servers it starts. Quadrant's is one entry
//! there, [`NAME`], and that entry is the whole setting: nothing is kept in
//! Quadrant's own config. The rest of the file stays as the user wrote it, with
//! its comments, and a file that can't be read is left alone.

use std::{
    fs,
    io::ErrorKind,
    ops::Range,
    path::{Path, PathBuf},
};

use anyhow::{Context as _, Result, anyhow, bail};
use jsonc_parser::{
    ParseOptions,
    cst::{CstInputValue, CstObject, CstRootNode},
    json,
};
use quadrant_core::fs::replace_file;
use toml_edit::{Array, Document, DocumentMut, Item, Table, TableLike, value};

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
        let (_, text) = without_mark(&text);
        let started = match assistant {
            Assistant::Codex => started_by_toml(text),
            Assistant::Claude | Assistant::OpenCode => started_by_json(assistant, text),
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
        self.change(assistant, on.then_some(self.server.as_slice()))
    }

    fn change(&self, assistant: Assistant, server: Option<&[String]>) -> Result<()> {
        let file = self.file(assistant);
        // The assistant may write it at the same time.
        for _ in 0..5 {
            let text = read(&file)?;
            let changed = changed(assistant, &text, server).with_context(|| unreadable(&file))?;
            if changed == text {
                return Ok(());
            }
            match replace_file(&file, &text, &changed) {
                Err(error) if error.kind() == ErrorKind::ResourceBusy => {}
                done => return done.with_context(|| format!("couldn't write {}", file.display())),
            }
        }
        bail!(
            "{} keeps changing; try again once {} is closed",
            file.display(),
            assistant.title()
        )
    }

    /// Has the assistants that start a Quadrant that is gone start this one: an
    /// AppImage was moved, or another package was installed.
    pub fn repair(&self) {
        for assistant in Assistant::ALL {
            let started = match self.access(assistant) {
                Ok(Access::On(started)) => started,
                Ok(Access::Off | Access::NotFound) => continue,
                Err(error) => {
                    log::debug!("Couldn't look at {}: {error:#}", assistant.title());
                    continue;
                }
            };
            if let Some(server) = self.repaired(&started)
                && let Err(error) = self.change(assistant, Some(&server))
            {
                log::warn!("Couldn't repair {}: {error:#}", assistant.title());
            }
        }
    }

    /// `started` with this Quadrant's program, if its own is gone. The options
    /// stay: they can say that it isn't about the user's own data.
    fn repaired(&self, started: &[String]) -> Option<Vec<String>> {
        let program = Path::new(started.first()?);
        // A Flatpak sees nothing of the system's programs.
        let can_tell = flatpak().is_none() || program.starts_with(dirs::home_dir()?);
        if !can_tell || !program.is_absolute() || program.exists() {
            return None;
        }
        let options = &started[serve_in(started)?..];
        let program = &self.server[..serve_in(&self.server)?];
        Some([program, options].concat())
    }
}

/// Where the words are that make `quadrantmc` the server.
fn serve_in(words: &[String]) -> Option<usize> {
    words.windows(SERVE.len()).position(|words| words == SERVE)
}

fn read(file: &Path) -> Result<String> {
    match fs::read_to_string(file) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(String::new()),
        Err(error) => Err(error).with_context(|| unreadable(file)),
    }
}

fn unreadable(file: &Path) -> String {
    format!("couldn't understand {}", file.display())
}

/// The mark some Windows programs begin a text with, and the text.
fn without_mark(text: &str) -> (&str, &str) {
    const MARK: char = '\u{feff}';
    text.split_at(text.len() - text.trim_start_matches(MARK).len())
}

/// `text` with the entry for `server`, or without one. Neither parser knows the
/// mark, and the one for TOML changes how lines end.
fn changed(assistant: Assistant, text: &str, server: Option<&[String]>) -> Result<String> {
    let (mark, text) = without_mark(text);
    let changed = match assistant {
        Assistant::Codex if text.contains("\r\n") => {
            let plain = text.replace("\r\n", "\n");
            let changed = change_toml(&plain, server)?;
            match changed == plain {
                true => text.to_string(),
                false => changed.replace('\n', "\r\n"),
            }
        }
        Assistant::Codex => change_toml(text, server)?,
        Assistant::Claude | Assistant::OpenCode => change_json(assistant, text, server)?,
    };
    Ok(format!("{mark}{changed}"))
}

/// The Flatpak's id, if this is it.
fn flatpak() -> Option<String> {
    let id = std::env::var("FLATPAK_ID").ok();
    id.filter(|id| !id.is_empty())
}

/// The AppImage that `exe` is in. Whatever an AppImage starts inherits its
/// variables, such as the terminal of an editor.
fn app_image(exe: &Path) -> Option<PathBuf> {
    let image = std::env::var_os("APPIMAGE").map(PathBuf::from)?;
    let folder = std::env::var_os("APPDIR").map(PathBuf::from)?;
    let folder = fs::canonicalize(folder).ok()?;
    let exe = fs::canonicalize(exe).ok()?;
    exe.starts_with(folder).then_some(image)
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
    } else if let Some(image) = app_image(&std::env::current_exe()?) {
        // The app in it passes this on to the command beside it.
        vec![in_text(&image)?]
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
    let (program, arguments) = server.split_first().context("no server to start")?;
    let fields = match assistant {
        Assistant::OpenCode => vec![("type", json!("local")), ("command", words(server))],
        Assistant::Claude | Assistant::Codex => vec![
            ("type", json!("stdio")),
            ("command", CstInputValue::String(program.clone())),
            ("args", words(arguments)),
        ],
    };
    // What else the user wrote into the entry stays.
    let mut places = places_in(assistant, &root).into_iter();
    if let Some(entry) = places.find_map(|servers| servers.object_value(NAME)) {
        for (name, value) in fields {
            match entry.get(name) {
                Some(field) => field.set_value(value),
                None => {
                    entry.append(name, value);
                }
            }
        }
        for off in ["enabled", "disabled"] {
            if let Some(field) = entry.get(off) {
                field.remove();
            }
        }
        return Ok(parsed.to_string());
    }
    let key = match assistant {
        Assistant::OpenCode => "mcp",
        Assistant::Claude | Assistant::Codex => "mcpServers",
    };
    let servers = match servers_in(assistant, &root) {
        Some(servers) => servers,
        None => root
            .object_value_or_create(key)
            .with_context(|| format!("{key} isn't an object"))?,
    };
    // One that is no object.
    if let Some(entry) = servers.get(NAME) {
        entry.remove();
    }
    let fields = fields
        .into_iter()
        .map(|(name, value)| (name.to_string(), value));
    servers.append(NAME, CstInputValue::Object(fields.collect()));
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
    let servers = parsed.get(SERVERS).and_then(Item::as_table_like);
    let is_there = servers.is_some_and(|servers| servers.contains_key(NAME));
    match (server, is_there) {
        (None, false) => return Ok(text.to_string()),
        (None, true) => {
            if let Some(cut) = cut_from_toml(text) {
                return Ok(cut);
            }
            let servers = parsed.get_mut(SERVERS).and_then(Item::as_table_like_mut);
            servers.and_then(|servers| servers.remove(NAME));
        }
        (Some(server), false) => {
            // Behind everything, which leaves every comment where it is.
            let mut added = text.to_string();
            if !text.is_empty() {
                added.push_str(if text.ends_with('\n') { "\n" } else { "\n\n" });
            }
            let mut own = DocumentMut::new();
            write_entry(&mut own, server)?;
            added.push_str(&own.to_string());
            if started_by_toml(&added).is_ok_and(|started| started.as_deref() == Some(server)) {
                return Ok(added);
            }
            // The servers are one value, as in `mcp_servers = {}`.
            write_entry(&mut parsed, server)?;
        }
        (Some(server), true) => write_entry(&mut parsed, server)?,
    }
    Ok(parsed.to_string())
}

/// Writes the entry into `parsed`. What else the user wrote there stays.
fn write_entry(parsed: &mut DocumentMut, server: &[String]) -> Result<()> {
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
    if servers.get(NAME).is_none_or(|entry| !entry.is_table_like()) {
        servers.insert(NAME, Table::new().into());
    }
    let entry = servers.get_mut(NAME).and_then(Item::as_table_like_mut);
    let entry = entry.context("no place for the server")?;
    entry.insert("command", value(program));
    entry.insert("args", value(arguments.iter().collect::<Array>()));
    entry.remove("enabled");
    Ok(())
}

/// `text` without the lines of the entry. The library would take the comments
/// above it along, which are about what comes before as often as not. `None`
/// when it has no lines of its own.
fn cut_from_toml(text: &str) -> Option<String> {
    let parsed = Document::parse(text).ok()?;
    let entry = parsed.get(SERVERS)?.as_table()?.get(NAME)?.as_table()?;
    let mut lines = Vec::new();
    lines_of(entry, text, &mut lines)?;
    lines.sort_by_key(|lines: &Range<usize>| lines.start);
    let mut kept = text.to_string();
    for lines in lines.into_iter().rev() {
        let gap = kept[..lines.start].ends_with("\n\n");
        kept.replace_range(lines.start - usize::from(gap)..lines.end, "");
    }
    let mut expected: DocumentMut = text.parse().ok()?;
    expected.get_mut(SERVERS)?.as_table_mut()?.remove(NAME);
    let is_right = plain(&kept)? == plain(&expected.to_string())?;
    is_right.then_some(kept)
}

/// What `text` says, without how it is written.
fn plain(text: &str) -> Option<Vec<String>> {
    fn of(table: &dyn TableLike, path: &str, found: &mut Vec<String>) {
        for (name, item) in table.iter() {
            let path = format!("{path}.{name:?}");
            match item.as_table_like() {
                Some(table) => of(table, &path, found),
                None => found.push(format!("{path} = {}", item.to_string().trim())),
            }
        }
    }
    let parsed: DocumentMut = text.parse().ok()?;
    let mut found = Vec::new();
    of(parsed.as_table(), "", &mut found);
    found.sort();
    Some(found)
}

/// The lines from the heading of `table` to its last value, and those of the
/// tables in it.
fn lines_of(table: &Table, text: &str, found: &mut Vec<Range<usize>>) -> Option<()> {
    if !table.is_implicit() {
        let heading = table.span()?;
        let mut end = heading.end;
        for (_, item) in table.iter() {
            match item {
                Item::Value(value) => end = end.max(value.span()?.end),
                Item::Table(inner) if !inner.is_dotted() => {}
                _ => return None,
            }
        }
        let start = text[..heading.start].rfind('\n').map_or(0, |at| at + 1);
        if !text[start..].trim_start().starts_with('[') {
            return None;
        }
        let end = text[end..].find('\n').map_or(text.len(), |at| end + at + 1);
        found.push(start..end);
    }
    let mut inner = table.iter().filter_map(|(_, item)| item.as_table());
    inner.try_for_each(|table| lines_of(table, text, found))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where no program is. Windows needs a drive for it to be absolute.
    const GONE: &str = if cfg!(windows) {
        "C:/gone/q"
    } else {
        "/gone/q"
    };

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
        let newer = change(r#"{"mcp": {"servers": {}}}"#);
        assert_eq!(newer["mcp"]["servers"]["quadrant"]["command"][0], server[0]);
        let both = change(r#"{"mcp": {"servers": {}, "quadrant": {"timeout": 1}}}"#);
        assert_eq!(both["mcp"]["quadrant"]["command"][0], server[0]);
        assert_eq!(both["mcp"]["servers"], serde_json::json!({}));
        let called_that = change(r#"{"mcp": {"servers": {"type": "remote"}}}"#);
        assert_eq!(called_that["mcp"]["quadrant"]["command"][0], server[0]);
        assert_eq!(change("")["mcp"]["quadrant"]["type"], "local");
    }

    #[test]
    fn what_the_user_added_to_the_entry_stays() {
        let home = home();
        let assistants = in_home(home.path());
        let codex = "[mcp_servers.quadrant]\ncommand = '/gone/q' # old\nargs = ['mcp', 'serve', '--data-dir', '/box']\ndisabled_tools = ['delete_modpack']\n\n[mcp_servers.quadrant.env]\nA = '1'\n";
        let claude = r#"{"mcpServers": {"quadrant": {"command": "/gone/q", "args": ["mcp", "serve", "--data-dir", "/box"], "env": {"A": "1"}}}}"#;
        for (assistant, text) in [(Assistant::Codex, codex), (Assistant::Claude, claude)] {
            fs::write(assistants.file(assistant), text.replace("/gone/q", GONE)).unwrap();
        }
        assistants.repair();
        let expected = ["/opt/quadrantmc", "mcp", "serve", "--data-dir", "/box"];
        for (assistant, kept) in [
            (Assistant::Codex, ["disabled_tools", "A = '1'"]),
            (Assistant::Claude, ["\"env\"", "\"A\": \"1\""]),
        ] {
            let now = Access::On(expected.map(str::to_string).into());
            assert_eq!(assistants.access(assistant).unwrap(), now);
            let text = fs::read_to_string(assistants.file(assistant)).unwrap();
            assert!(kept.iter().all(|kept| text.contains(kept)), "{text}");
        }
        assistants.set(Assistant::Codex, false).unwrap();
        let text = fs::read_to_string(assistants.file(Assistant::Codex)).unwrap();
        assert_eq!(text.trim(), "");
    }

    #[test]
    fn comments_around_the_entry_of_codex_stay() {
        let server = ["/q", "mcp", "serve"].map(str::to_string);
        let before = "# top\n[mcp_servers.other]\ncommand = 'a'\n# args = ['x']\n# keep me\n";
        let after = "\n# about that\n[profiles.a]\nmodel = 'b'\n# tail\n";
        let all = format!("{before}{after}");
        let on = change_toml(&all, Some(&server)).unwrap();
        assert!(on.starts_with(&all), "{on}");
        assert_eq!(change_toml(&on, None).unwrap(), all);

        let entry = "\n[mcp_servers.quadrant]\ncommand = 'old'\n";
        let within = format!("{before}{entry}{after}");
        let on = change_toml(&within, Some(&server)).unwrap();
        for comment in ["# top", "# args", "# keep me", "# about that", "# tail"] {
            assert!(on.contains(comment), "{on}");
        }
        assert_eq!(change_toml(&within, None).unwrap(), all);
    }

    #[test]
    fn codex_keeps_servers_written_as_one_value() {
        let server = ["/q", "mcp", "serve"].map(str::to_string);
        let text = "mcp_servers = { other = { command = 'a' } }\n";
        let on = change_toml(text, Some(&server)).unwrap();
        assert_eq!(started_by_toml(&on).unwrap().unwrap(), server);
        assert!(on.contains("other = { command = 'a' }"), "{on}");
        let off = change_toml(&on, None).unwrap();
        assert!(off.contains("other") && !off.contains(NAME), "{off}");
    }

    #[test]
    fn a_file_from_windows_stays_one() {
        let server = ["/q", "mcp", "serve"].map(str::to_string);
        for (assistant, text) in [
            (Assistant::Codex, "\u{feff}# mine\r\nmodel = 'a'\r\n"),
            (Assistant::Claude, "\u{feff}{\r\n  \"a\": 1\r\n}\r\n"),
        ] {
            assert_eq!(changed(assistant, text, None).unwrap(), text);
            let on = changed(assistant, text, Some(&server)).unwrap();
            assert!(on.starts_with('\u{feff}') && on.contains(NAME), "{on:?}");
            assert!(!on.replace("\r\n", "").contains('\n'), "{on:?}");
        }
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
            (GONE, "mcp serve", true),
            (there, "mcp serve", false),
            ("quadrantmc", "mcp serve", false),
            (GONE, "start", false),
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
