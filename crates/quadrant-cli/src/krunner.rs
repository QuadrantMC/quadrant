//! `krunner`, the D-Bus service behind Quadrant's results in KDE's KRunner and
//! application launcher. The packages install a KRunner plugin file that names
//! it and a D-Bus service file that starts it, so it runs while someone
//! searches and quits once nobody has for a while.
//!
//! It finds the modpacks on this computer, and after "mod" the mods on
//! Modrinth and CurseForge ([`query`] has the rules). A match's id is the link
//! that shows it in the app. The app is started through the systemd user
//! manager, since the D-Bus service's own processes end with it.

use std::{
    process::Command,
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use anyhow::{Context as _, Result, bail};
use clap::Args;
use futures::future::join_all;
use quadrant_core::{
    links::Link,
    models::ModType,
    providers::{Project, SearchQuery, SortBy},
    search::merge_results,
    settings,
};
use quadrant_host::QuadrantHost;
use tokio::{runtime::Handle, time::timeout};
use zbus::{interface, zvariant::Value};

use crate::{Ctx, i18n::Language, output::Report};

mod query;

use query::{APPLY, RemoteMatch, match_mods, match_packs, mod_search};

/// Under the app's identifier, the only names a Flatpak may own. The files in
/// `packaging/linux/krunner` name it too.
const BUS_NAME: &str = "dev.mrquantumoff.mcmodpackmanager.krunner";
const OBJECT_PATH: &str = "/krunner";
/// The packages' desktop file and icon.
const DESKTOP_ID: &str = "quadrant_next";
/// How long to wait for the next search before quitting.
const IDLE: Duration = Duration::from_secs(60);
/// KRunner asks at every key press. The providers are asked once no other
/// press has come for this long.
const TYPING_PAUSE: Duration = Duration::from_millis(300);
/// When to give up on a slow provider.
const SEARCH_LIMIT: Duration = Duration::from_secs(8);

#[derive(Debug, Args)]
pub struct KRunnerArgs {
    /// The command that starts the desktop app; the link to open is added.
    #[arg(required = true, trailing_var_arg = true, allow_hyphen_values = true)]
    app: Vec<String>,
}

/// Answers KRunner until it has been quiet for [`IDLE`].
pub async fn serve(args: KRunnerArgs, ctx: &Ctx) -> Result<Report> {
    let runner = Runner {
        host: ctx.host.clone(),
        app: args.app,
        runtime: Handle::current(),
        searches: AtomicU64::new(0),
        activation_token: Mutex::new(None),
        last_asked: Mutex::new(Instant::now()),
    };
    let connection = zbus::connection::Builder::session()?
        .serve_at(OBJECT_PATH, runner)?
        .name(BUS_NAME)?
        .build()
        .await
        .context("couldn't offer the KRunner service on the session bus")?;
    let runner = connection
        .object_server()
        .interface::<_, Runner>(OBJECT_PATH)
        .await?;
    loop {
        let quiet = lock(&runner.get().await.last_asked).elapsed();
        let Some(left) = IDLE.checked_sub(quiet).filter(|left| !left.is_zero()) else {
            return Ok(Report::streamed());
        };
        tokio::time::sleep(left).await;
    }
}

struct Runner {
    host: QuadrantHost,
    app: Vec<String>,
    /// D-Bus calls arrive on zbus's own thread, and the providers need tokio.
    runtime: Handle,
    /// Counts the searches, so one that waits can tell it is outdated.
    searches: AtomicU64,
    /// Lets the app's window take the focus; good for one launch.
    activation_token: Mutex<Option<String>>,
    last_asked: Mutex<Instant>,
}

/// Every method takes `&self`, so a search under way holds up no other call.
#[interface(name = "org.kde.krunner1")]
impl Runner {
    fn actions(&self) -> Vec<(&'static str, &'static str, &'static str)> {
        self.asked();
        vec![(APPLY, self.language().text("apply"), "dialog-ok-apply")]
    }

    #[zbus(name = "Match")]
    async fn find(&self, query: &str) -> Vec<RemoteMatch> {
        self.asked();
        let search = self.searches.fetch_add(1, Ordering::Relaxed) + 1;
        let packs = self.host.summarize_modpacks().unwrap_or_else(|error| {
            log::warn!("Couldn't list the modpacks: {error:#}");
            Vec::new()
        });
        let applies = self.applies();
        let mut matches = match_packs(packs, query, applies, self.language());
        if let Some(text) = mod_search(query) {
            matches.extend(match_mods(self.search_mods(text, search).await));
        }
        matches
    }

    fn set_activation_token(&self, token: String) {
        *lock(&self.activation_token) = Some(token).filter(|token| !token.is_empty());
    }

    /// Opens what the match `id` links to, or does `action` to it. KRunner has
    /// closed by now and shows no errors, so a notification says how it went.
    async fn run(&self, id: &str, action: &str, #[zbus(connection)] connection: &zbus::Connection) {
        self.asked();
        let token = lock(&self.activation_token).take();
        let language = self.language();
        // Any program can call this, so nothing but a link of ours goes on.
        let (title, done) = match (Link::parse(id), action) {
            (Ok(Link::LocalModpack(name)), APPLY) => {
                let done = self.host.frontend_apply_modpack(name.clone());
                (name, done.map(|()| Some("setModpackSuccess")))
            }
            (Ok(Link::LocalModpack(_) | Link::Mod(_)), "") => {
                let done = self.open(id, token.as_deref());
                ("Quadrant".to_string(), done.map(|()| None))
            }
            _ => return,
        };
        let text = match done {
            Ok(None) => return,
            Ok(Some(key)) => language.text(key).to_string(),
            Err(error) => {
                log::warn!("Couldn't run {action:?} on a match: {error:#}");
                language.describe(error)
            }
        };
        if let Err(error) = notify(connection, &title, &text).await {
            log::warn!("Couldn't show a notification: {error}");
        }
    }
}

impl Runner {
    fn asked(&self) {
        *lock(&self.last_asked) = Instant::now();
    }

    /// Whether there is a launcher to apply a modpack to.
    fn applies(&self) -> bool {
        self.host
            .other_launchers()
            .is_ok_and(|others| others.minecraft)
    }

    /// The app's language, read anew as it can change between searches.
    fn language(&self) -> Language {
        let locale = self.host.setting(&settings::LOCALE).ok().flatten();
        Language::of(locale.as_deref())
    }

    /// What the providers enabled in the settings find for `text`, or nothing
    /// when `search` is no longer the latest once the typing pauses.
    async fn search_mods(&self, text: &str, search: u64) -> Vec<Project> {
        // The timers are made inside the tasks: they need tokio's context.
        let pause = async { tokio::time::sleep(TYPING_PAUSE).await };
        let _ = self.runtime.spawn(pause).await;
        if self.searches.load(Ordering::Relaxed) != search {
            return Vec::new();
        }
        let providers = self.host.enabled_providers().unwrap_or_default();
        let preferred = providers.first().copied();
        let requests = providers.into_iter().map(|provider| {
            let asked = provider.search(SearchQuery {
                text: text.to_string(),
                mod_type: ModType::Mod,
                minecraft_version: None,
                mod_loader: None,
                categories: Vec::new(),
                open_source: false,
                sort: SortBy::Relevance,
                offset: 0,
            });
            self.runtime
                .spawn(async { timeout(SEARCH_LIMIT, asked).await })
        });
        let mut lists = Vec::new();
        for answer in join_all(requests).await {
            match answer.map_err(anyhow::Error::from) {
                Ok(Ok(Ok(list))) => lists.push(list),
                Ok(Ok(Err(error))) | Err(error) => log::warn!("A mod search failed: {error:#}"),
                Ok(Err(_)) => log::warn!("A mod search took too long"),
            }
        }
        merge_results(&lists, SortBy::Relevance, preferred)
            .into_iter()
            .map(|found| found.project)
            .collect()
    }

    fn open(&self, link: &str, activation_token: Option<&str>) -> Result<()> {
        let mut app = self.app.clone();
        app.push(link.to_string());
        match start_unit(&app, activation_token) {
            Ok(()) => return Ok(()),
            Err(error) => log::info!("Starting the app without systemd: {error:#}"),
        }
        // Without systemd nothing ends the app along with this service.
        let mut command = Command::new(&app[0]);
        command.args(&app[1..]);
        if let Some(token) = activation_token {
            command.env("XDG_ACTIVATION_TOKEN", token);
        }
        command
            .spawn()
            .with_context(|| format!("couldn't start {}", app[0]))?;
        Ok(())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `app` as a unit of its own in the user's session, as Plasma does.
fn start_unit(app: &[String], activation_token: Option<&str>) -> Result<()> {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let mut command = Command::new("systemd-run");
    command.args(["--user", "--quiet", "--collect", "--slice=app.slice"]);
    command.arg(format!("--unit=app-{DESKTOP_ID}@{stamp:x}.service"));
    // An update or a crash leaves the unit to a successor the app starts.
    command.arg("--property=ExitType=cgroup");
    if let Some(token) = activation_token {
        command.arg(format!("--setenv=XDG_ACTIVATION_TOKEN={token}"));
    }
    let output = command.arg("--").args(app).output()?;
    if !output.status.success() {
        bail!(
            "systemd-run: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(())
}

async fn notify(connection: &zbus::Connection, title: &str, text: &str) -> zbus::Result<()> {
    let hints = std::collections::HashMap::from([("desktop-entry", Value::from(DESKTOP_ID))]);
    let no_actions: &[&str] = &[];
    // The text is markup to a notification server.
    let text = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let service = zbus::Proxy::new(
        connection,
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
    )
    .await?;
    let notification = (
        "Quadrant", 0u32, DESKTOP_ID, title, text, no_actions, hints, -1i32,
    );
    service.call_noreply("Notify", &notification).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_packaged_files_name_the_service() {
        let plugin = include_str!(
            "../../../packaging/linux/krunner/dev.mrquantumoff.mcmodpackmanager.krunner.desktop"
        );
        let service = include_str!(
            "../../../packaging/linux/krunner/dev.mrquantumoff.mcmodpackmanager.krunner.service"
        );
        assert!(plugin.contains(&format!("X-Plasma-DBusRunner-Service={BUS_NAME}\n")));
        assert!(plugin.contains(&format!("X-Plasma-DBusRunner-Path={OBJECT_PATH}\n")));
        assert!(service.contains(&format!("Name={BUS_NAME}\n")));
        assert!(service.contains("Exec=/usr/bin/quadrantmc krunner quadrant_next\n"));
    }
}
