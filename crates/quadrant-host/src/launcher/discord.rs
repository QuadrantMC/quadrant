//! Shows the game that runs in the Discord on this computer, if the user wants
//! that: the modpack or instance, Minecraft's version, the loader and since
//! when. Never who plays, where, or in which world.
//!
//! Discord listens on a socket, or on Windows a pipe. What is said there are
//! frames: an operation and a length, both `u32` in little endian, and JSON.
//! Discord forgets the game as soon as the connection closes, so there is one
//! only while a game runs, and it is all that has to end.

use std::{
    io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use chrono::{DateTime, Utc};
use quadrant_core::{events::RunningGame, ports::SettingsStore as _, settings::DISCORD};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _},
    sync::Notify,
    time::{sleep, timeout},
};
use uuid::Uuid;

use super::{Launcher, lock};

/// How long Discord is left alone once it wasn't there.
const LOOK_AGAIN: Duration = Duration::from_secs(60);

/// How long it gets for an answer, and all that is looked for together.
const PATIENCE: Duration = Duration::from_secs(10);

/// How long one of several sockets gets for its answer.
const PATIENCE_EACH: Duration = Duration::from_secs(3);

/// What it says is shorter by far.
const LONGEST_FRAME: usize = 64 * 1024;

/// Discord takes the first of these that is free.
const SOCKETS: u32 = 10;

/// How many UTF-16 units of a text Discord shows.
const LONGEST_TEXT: usize = 128;

/// Where the packages of Discord and of the clients that stand in for it have
/// their sockets, in the folder where Discord itself has its own.
#[cfg(unix)]
const PACKAGES: [&str; 8] = [
    "app/com.discordapp.Discord",
    "app/com.discordapp.DiscordCanary",
    "app/dev.vencord.Vesktop",
    ".flatpak/com.discordapp.Discord/xdg-run",
    ".flatpak/com.discordapp.DiscordCanary/xdg-run",
    ".flatpak/dev.vencord.Vesktop/xdg-run",
    "snap.discord",
    "snap.discord-canary",
];

mod op {
    pub const HANDSHAKE: u32 = 0;
    pub const FRAME: u32 = 1;
    pub const CLOSE: u32 = 2;
    pub const PING: u32 = 3;
    pub const PONG: u32 = 4;
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// The way to the Discord on this computer.
pub(crate) struct Discord {
    /// What Quadrant is to Discord. Without it nothing is ever said.
    application: Option<String>,
    folders: Vec<PathBuf>,
    games: Mutex<Games>,
    changed: Arc<Notify>,
}

#[derive(Default)]
struct Games {
    /// The last one started is the last.
    running: Vec<Game>,
    /// Whether somebody sees to it that they are shown.
    is_followed: bool,
}

#[derive(Debug, Clone, PartialEq)]
struct Game {
    instance: String,
    name: String,
    runs: String,
    started: DateTime<Utc>,
}

impl Discord {
    pub(crate) fn new(application: Option<String>) -> Self {
        Self::in_folders(application, folders())
    }

    pub(super) fn in_folders(application: Option<String>, folders: Vec<PathBuf>) -> Self {
        Self {
            application,
            folders,
            games: Mutex::default(),
            changed: Arc::default(),
        }
    }

    /// Has it looked again what is to be shown.
    pub(super) fn look_again(&self) {
        // Without a game nobody waits, and the next one would look twice.
        if lock(&self.games).is_followed {
            self.changed.notify_one();
        }
    }

    pub(super) fn ended(&self, instance: &str) {
        lock(&self.games)
            .running
            .retain(|game| game.instance != instance);
        self.look_again();
    }

    fn newest(&self) -> Option<Game> {
        lock(&self.games).running.last().cloned()
    }

    async fn connect(&self) -> Option<Connection> {
        let application = self.application.as_deref()?;
        for folder in self.folders.iter().filter(|folder| is_there(folder)) {
            for socket in 0..SOCKETS {
                let path = folder.join(format!("discord-ipc-{socket}"));
                let Ok(stream) = open(&path).await else {
                    continue;
                };
                match within(PATIENCE_EACH, Connection::greet(stream, application)).await {
                    Ok(connection) => return Some(connection),
                    Err(error) => {
                        log::debug!("Discord at {} didn't answer: {error}", path.display())
                    }
                }
            }
        }
        None
    }
}

impl Launcher {
    /// Shows a game in Discord until [`Discord::ended`], as long as the user
    /// wants it.
    pub(super) fn show_in_discord(&self, id: &str, game: &RunningGame) {
        let discord = &self.inner.discord;
        if discord.application.is_none() {
            return;
        }
        // A round of the search for a broken mod is no game to show.
        let instance = self.inner.instances.get(id);
        if instance.is_ok_and(|instance| instance.stands_in_for().is_some()) {
            return;
        }
        let Ok(name) = self.modpack_or_name(id) else {
            return;
        };
        let loader = game.loader.as_ref().map(|loader| loader.kind);
        let loader = loader.map(|loader| format!(" · {loader}"));
        let game = Game {
            instance: id.to_string(),
            name,
            runs: format!(
                "Minecraft {}{}",
                game.minecraft_version,
                loader.unwrap_or_default()
            ),
            started: game.started,
        };
        let is_followed = {
            let mut games = lock(&discord.games);
            games.running.retain(|other| other.instance != id);
            games.running.push(game);
            std::mem::replace(&mut games.is_followed, true)
        };
        match is_followed {
            true => discord.changed.notify_one(),
            false => drop(tokio::spawn(self.clone().follow_in_discord())),
        }
    }

    fn modpack_or_name(&self, id: &str) -> quadrant_core::Result<String> {
        let mc_folder = self.inner.config.minecraft_folder()?;
        let modpack = self.game_dir(id)?.applied_pack(&mc_folder);
        Ok(match modpack {
            Some(modpack) => modpack,
            None => self.inner.instances.get(id)?.name,
        })
    }

    fn wanted_in_discord(&self) -> Option<Game> {
        let is_wanted = || self.is_shown() && self.inner.config.get(&DISCORD).unwrap_or_default();
        self.inner.discord.newest().filter(|_| is_wanted())
    }

    /// Runs as long as a game does.
    async fn follow_in_discord(self) {
        let discord = &self.inner.discord;
        let mut connection = None;
        let mut shown = None;
        loop {
            let wanted = self.wanted_in_discord();
            if wanted.is_none() {
                // That is how Discord stops showing it.
                connection = None;
            } else if connection.is_none() {
                let mut has_changed = false;
                let gone = async {
                    while self.wanted_in_discord().is_some() {
                        discord.changed.notified().await;
                        has_changed = true;
                    }
                };
                connection = tokio::select! {
                    () = gone => None,
                    found = timeout(PATIENCE, discord.connect()) => found.ok().flatten(),
                };
                shown = None;
                // It took a while, and the game can be another one now.
                if has_changed || connection.is_some() {
                    continue;
                }
            }
            if let (Some(open), Some(game)) = (&mut connection, &wanted)
                && shown != wanted
            {
                match within(PATIENCE, open.show(game)).await {
                    Ok(()) => shown = wanted,
                    Err(error) => {
                        log::debug!("Discord doesn't show the game: {error}");
                        connection = None;
                    }
                }
            }
            {
                let mut games = lock(&discord.games);
                if games.running.is_empty() {
                    games.is_followed = false;
                    return;
                }
            }
            let closed = async {
                match &mut connection {
                    Some(connection) => connection.closed().await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = discord.changed.notified() => {}
                () = sleep(LOOK_AGAIN) => {}
                () = closed => {
                    connection = None;
                    // It is likely to quit, or to start anew.
                    tokio::select! {
                        () = discord.changed.notified() => {}
                        () = sleep(LOOK_AGAIN) => {}
                    }
                }
            }
        }
    }
}

struct Connection {
    stream: Box<dyn Stream>,
    /// What came of the next frame so far.
    came: Vec<u8>,
}

impl Connection {
    async fn greet(stream: Box<dyn Stream>, application: &str) -> io::Result<Self> {
        let came = Vec::new();
        let mut connection = Self { stream, came };
        let hello = json!({"v": 1, "client_id": application});
        connection.send(op::HANDSHAKE, &hello).await?;
        match connection.next().await? {
            op::FRAME => Ok(connection),
            _ => Err(io::ErrorKind::ConnectionRefused.into()),
        }
    }

    async fn show(&mut self, game: &Game) -> io::Result<()> {
        let activity = json!({
            "details": shown_text(&game.name),
            "state": shown_text(&game.runs),
            "timestamps": {"start": game.started.timestamp_millis()},
        });
        let command = json!({
            "cmd": "SET_ACTIVITY",
            "args": {"pid": std::process::id(), "activity": activity},
            "nonce": Uuid::new_v4().to_string(),
        });
        self.send(op::FRAME, &command).await
    }

    /// Answers what Discord asks until it is gone.
    async fn closed(&mut self) {
        while self.next().await.is_ok() {}
    }

    async fn send(&mut self, op: u32, message: &Value) -> io::Result<()> {
        self.send_raw(op, message.to_string().as_bytes()).await
    }

    async fn send_raw(&mut self, op: u32, message: &[u8]) -> io::Result<()> {
        let mut frame = op.to_le_bytes().to_vec();
        frame.extend((message.len() as u32).to_le_bytes());
        frame.extend(message);
        self.stream.write_all(&frame).await?;
        self.stream.flush().await
    }

    /// Waits for a frame and says what it is. What is in it is of no use here.
    /// Nothing that came is lost if this is dropped.
    async fn next(&mut self) -> io::Result<u32> {
        loop {
            if let Some((op, message)) = self.take()? {
                match op {
                    op::CLOSE => return Err(io::ErrorKind::ConnectionAborted.into()),
                    op::PING => within(PATIENCE, self.send_raw(op::PONG, &message)).await?,
                    op => return Ok(op),
                }
            } else if self.stream.read_buf(&mut self.came).await? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }

    fn take(&mut self) -> io::Result<Option<(u32, Vec<u8>)>> {
        let number = |at: usize| {
            let bytes = self.came.get(at..at + 4)?;
            Some(u32::from_le_bytes(bytes.try_into().ok()?))
        };
        let (Some(op), Some(length)) = (number(0), number(4)) else {
            return Ok(None);
        };
        let end = 8 + length as usize;
        if end > LONGEST_FRAME {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if self.came.len() < end {
            return Ok(None);
        }
        let message = self.came[8..end].to_vec();
        self.came.drain(..end);
        Ok(Some((op, message)))
    }
}

async fn within<T>(patience: Duration, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    let done = timeout(patience, work).await;
    done.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
}

/// Discord takes no text that is shorter than two characters or too long.
fn shown_text(text: &str) -> String {
    let text: String = text.chars().filter(|char| !char.is_control()).collect();
    let text = text.trim();
    let mut length = 0;
    let fits = |char: &char| {
        length += char.len_utf16();
        length <= LONGEST_TEXT
    };
    let fitting: String = text.chars().take_while(fits).collect();
    match fitting.chars().count() {
        0 => "Minecraft".to_string(),
        1 => format!("“{fitting}”"),
        _ => fitting,
    }
}

#[cfg(unix)]
fn folders() -> Vec<PathBuf> {
    let named = ["XDG_RUNTIME_DIR", "TMPDIR", "TMP", "TEMP"];
    let named = named.into_iter().filter_map(std::env::var_os);
    let mut all: Vec<PathBuf> = Vec::new();
    for folder in named.map(PathBuf::from).chain([PathBuf::from("/tmp")]) {
        if folder.is_absolute() && !all.contains(&folder) {
            all.push(folder);
        }
    }
    let packaged = all
        .iter()
        .flat_map(|folder| PACKAGES.map(|package| folder.join(package)));
    let packaged: Vec<_> = packaged.collect();
    all.extend(packaged);
    all
}

#[cfg(windows)]
fn folders() -> Vec<PathBuf> {
    vec![PathBuf::from(r"\\.\pipe")]
}

#[cfg(unix)]
fn is_there(folder: &Path) -> bool {
    folder.is_dir()
}

#[cfg(windows)]
fn is_there(_: &Path) -> bool {
    true
}

#[cfg(unix)]
async fn open(path: &Path) -> io::Result<Box<dyn Stream>> {
    let stream = tokio::net::UnixStream::connect(path).await?;
    // Anybody on this computer can put a socket into `/tmp`.
    if stream.peer_cred()?.uid() != rustix::process::geteuid().as_raw() {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(Box::new(stream))
}

#[cfg(windows)]
async fn open(path: &Path) -> io::Result<Box<dyn Stream>> {
    let pipe = tokio::net::windows::named_pipe::ClientOptions::new().open(path)?;
    Ok(Box::new(pipe))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_as_long_as_discord_takes_it() {
        assert_eq!(shown_text(" Create\n "), "Create");
        assert_eq!(shown_text("A"), "“A”");
        assert_eq!(shown_text("\u{7}"), "Minecraft");
        assert_eq!(shown_text(&"a".repeat(200)).len(), 128);
        assert_eq!(shown_text(&"🦀".repeat(200)).chars().count(), 64);
    }
}
