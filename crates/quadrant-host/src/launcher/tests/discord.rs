//! What Discord is told, by a Discord that isn't one.

use quadrant_core::settings::DISCORD;
use serde_json::Value;
use tokio::{
    io::AsyncReadExt as _,
    net::{UnixListener, UnixStream},
};

use super::{super::discord::Discord, *};

/// The Discord of these tests.
struct Fake {
    listener: UnixListener,
}

impl Fake {
    /// In the folder of a package, and not at the first socket. A socket's path
    /// can't be long on macOS.
    fn starts(folders: &Folders) -> Self {
        let socket = runtime(folders).join("package/discord-ipc-1");
        fs::create_dir_all(socket.parent().unwrap()).unwrap();
        let _ = fs::remove_file(&socket);
        let listener = UnixListener::bind(socket).unwrap();
        Self { listener }
    }

    async fn greeted(&self) -> Client {
        let client = self.met().await;
        client.says(1, &json!({"cmd": "DISPATCH", "evt": "READY"}).to_string());
        client
    }

    /// Without an answer so far.
    async fn met(&self) -> Client {
        let (stream, _) = self.listener.accept().await.unwrap();
        let mut client = Client { stream };
        let (op, hello) = client.hears().await.unwrap();
        assert_eq!((op, hello), (0, json!({"v": 1, "client_id": "42"})));
        client
    }

    async fn is_left_alone(&self) -> bool {
        let wait = tokio::time::timeout(Duration::from_millis(300), self.listener.accept());
        wait.await.is_err()
    }
}

struct Client {
    stream: UnixStream,
}

impl Client {
    async fn hears(&mut self) -> Option<(u32, Value)> {
        let op = self.stream.read_u32_le().await.ok()?;
        let length = self.stream.read_u32_le().await.unwrap();
        let mut message = vec![0; length as usize];
        self.stream.read_exact(&mut message).await.unwrap();
        Some((op, serde_json::from_slice(&message).unwrap()))
    }

    fn says(&self, op: u32, message: &str) {
        let mut frame = op.to_le_bytes().to_vec();
        frame.extend((message.len() as u32).to_le_bytes());
        frame.extend(message.as_bytes());
        assert_eq!(self.stream.try_write(&frame).unwrap(), frame.len());
    }

    async fn is_shown(&mut self) -> Value {
        let (op, mut command) = self.hears().await.unwrap();
        assert_eq!((op, &command["cmd"]), (1, &json!("SET_ACTIVITY")));
        command["args"]["activity"].take()
    }
}

fn runtime(folders: &Folders) -> PathBuf {
    folders.path().join("run")
}

impl Games {
    fn with_discord(application: Option<&str>) -> Self {
        let mut games = Self::new();
        games.launcher = games.another_with_discord(application);
        games
    }

    fn another_with_discord(&self, application: Option<&str>) -> Launcher {
        let runtime = runtime(&self.folders);
        let package = runtime.join("package");
        Launcher::new(
            self.launcher.inner.instances.clone(),
            self.launcher.shared().clone(),
            self.folders.config.clone(),
            self.launcher.inner.events.clone(),
            self.minecraft.clone(),
            self.launcher.inner.features.clone(),
            Discord::in_folders(application.map(str::to_string), vec![runtime, package]),
        )
    }

    fn wants_discord(&self, wanted: bool) {
        self.folders.set(&DISCORD, wanted);
        self.launcher.settings_changed().unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn discord_shows_the_game_while_it_runs_and_nothing_else_of_it() {
    let mut games = Games::with_discord(Some("42"));
    let discord = Fake::starts(&games.folders);
    games.wants_discord(true);
    games.does("wait");
    let game = games.demo().await.unwrap();
    let mut client = discord.greeted().await;
    let shown = json!({
        "details": "“a”",
        "state": "Minecraft 1.21.1",
        "timestamps": {"start": game.started.timestamp_millis()},
    });
    assert_eq!(client.is_shown().await, shown);

    client.says(3, "{\"still\": 1}");
    assert_eq!(client.hears().await, Some((4, json!({"still": 1}))));

    games.until_printed("ready").await;
    games.launcher.stop("a", Stop::Politely).await.unwrap();
    games.end().await;
    assert_eq!(client.hears().await, None);
    assert!(discord.is_left_alone().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn discord_hears_nothing_unless_it_is_wanted() {
    let without = Games::with_discord(None);
    let discord = Fake::starts(&without.folders);
    without.wants_discord(true);
    without.demo().await.unwrap();
    assert!(discord.is_left_alone().await);

    let games = Games::with_discord(Some("42"));
    let discord = Fake::starts(&games.folders);
    games.does("wait");
    games.demo().await.unwrap();
    assert!(discord.is_left_alone().await, "it is off at first");

    games.wants_discord(true);
    let mut client = discord.greeted().await;
    client.is_shown().await;
    games.wants_discord(false);
    assert_eq!(client.hears().await, None);
    games.launcher.stop("a", Stop::ByForce).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_discord_that_answers_too_late_hears_nothing() {
    let mut games = Games::with_discord(Some("42"));
    let discord = Fake::starts(&games.folders);
    games.wants_discord(true);
    games.does("wait");
    games.demo().await.unwrap();
    let mut client = discord.met().await;
    games.wants_discord(false);
    assert_eq!(client.hears().await, None);

    // Nor does one that never answers keep anything waiting.
    games.wants_discord(true);
    let mut client = discord.met().await;
    games.launcher.stop("a", Stop::ByForce).await.unwrap();
    games.end().await;
    let gone = tokio::time::timeout(Duration::from_secs(1), client.hears());
    assert_eq!(gone.await, Ok(None));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_discord_that_is_gone_is_looked_for_when_something_changes() {
    let games = Games::with_discord(Some("42"));
    games.wants_discord(true);
    games.does("wait");
    games.demo().await.unwrap();

    let discord = Fake::starts(&games.folders);
    games.wants_discord(true);
    let mut client = discord.greeted().await;
    client.is_shown().await;
    client.says(2, "{}");
    drop(client);
    assert!(discord.is_left_alone().await, "not at once");

    games.wants_discord(true);
    discord.greeted().await.is_shown().await;
    games.launcher.stop("a", Stop::ByForce).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn discord_shows_the_game_that_another_quadrant_started() {
    let games = Games::with_discord(None);
    let discord = Fake::starts(&games.folders);
    games.wants_discord(true);
    games.does("wait");
    let app = games.another_with_discord(Some("42"));
    games.demo().await.unwrap();
    assert!(matches!(app.state("a"), Ok(InstanceState::Running { .. })));
    let mut client = discord.greeted().await;
    client.is_shown().await;
    games.launcher.stop("a", Stop::ByForce).await.unwrap();
    assert_eq!(client.hears().await, None);
}
