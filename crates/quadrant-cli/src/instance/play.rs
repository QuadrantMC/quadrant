//! Playing an instance from a terminal.

use std::io::Read as _;

use anyhow::{Result, anyhow, bail};
use clap::Args;
use quadrant_core::{
    account::minecraft::{
        MinecraftError,
        secret::{Password, PasswordRefusal},
    },
    events::{
        GameEnd, HostEvent, InstanceChange, InstanceEvent, NotBackedUp, PlayingAs, RunningGame,
    },
    launcher::java::WrongJava,
    models::QuickPlay,
};
use quadrant_host::{
    launcher::{Launcher, PlayError, PlayOptions, Stop},
    minecraft::PlayAs,
};
use tokio::sync::broadcast::{
    Receiver,
    error::{RecvError, TryRecvError},
};
use uuid::Uuid;

use super::{
    find,
    show::{duration, indented},
};
use crate::{
    Ctx,
    minecraft::find_player,
    output::{Report, for_stderr},
    pack_server::to_join,
    world::find_world,
};

#[derive(Debug, Args)]
pub struct PlayArgs {
    /// The instance. With --modpack it can be left out: the modpack then plays
    /// with the one it is bound to, else the last one that had it, else a new
    /// one.
    #[arg(required_unless_present = "modpack")]
    instance: Option<String>,
    /// Give the instance this modpack first.
    #[arg(long, value_name = "NAME")]
    modpack: Option<String>,
    /// Play the modpack with a new instance.
    #[arg(long, requires = "modpack", conflicts_with = "instance")]
    new: bool,
    #[command(flatten)]
    how: How,
    /// Go straight into this world, by its folder or name. Works since
    /// Minecraft 1.20.
    #[arg(long, value_name = "WORLD", conflicts_with = "server")]
    world: Option<String>,
    /// Join this server straight away.
    #[arg(long, value_name = "ADDRESS")]
    server: Option<String>,
    /// Join the server that the modpack is for straight away.
    #[arg(long, conflicts_with_all = ["world", "server"])]
    join: bool,
    /// Have Java record what the game does with its time and memory, for JDK
    /// Mission Control.
    #[arg(long)]
    record: bool,
    /// Don't back up the worlds that were last played with other mods or another
    /// version first.
    #[arg(long)]
    no_backup: bool,
}

/// How any game is played.
#[derive(Debug, Args)]
pub struct How {
    /// Play the demo, which the game itself limits. It needs no account.
    #[arg(long)]
    demo: bool,
    /// Play as this Minecraft account or offline name once [default: the instance's, or else
    /// the default one]
    #[arg(long, value_name = "ACCOUNT", conflicts_with = "demo")]
    account: Option<String>,
    /// Play without going online, with your own name. It takes one online start
    /// on this computer first.
    #[arg(long, conflicts_with_all = ["demo", "password_stdin"])]
    offline: bool,
    /// Start with the chosen Java although it can't run the Minecraft version.
    #[arg(long)]
    any_java: bool,
    /// Return when the game has started and leave it running. What it prints
    /// and a command after it are lost then.
    #[arg(long)]
    detach: bool,
    /// Read the Minecraft password from stdin, for an account that has one.
    #[arg(long, conflicts_with = "demo")]
    password_stdin: bool,
}

pub async fn run(args: PlayArgs, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    require_account_build(&args.how, ctx)?;
    let id = chosen(&args, launcher).await?;
    let straight_into = match (&args.world, &args.server) {
        _ if args.join => Some(QuickPlay::Server {
            address: to_join(ctx, &launcher.get(&id)?).await?,
        }),
        (Some(world), _) => Some(QuickPlay::World {
            folder: find_world(launcher, &id, world).await?,
        }),
        (None, Some(address)) => Some(QuickPlay::Server {
            address: address.clone(),
        }),
        (None, None) => None,
    };
    let options = PlayOptions {
        straight_into,
        record: args.record,
        skip_backups: args.no_backup,
        ..Default::default()
    };
    let end = match play(&id, &id, options, args.how, ctx).await? {
        Played::Runs(game) => {
            let log = launcher.game_folder(&id)?.join("logs").join("latest.log");
            let log = log.display();
            return Report::new(&game, |_| format!("{id} runs. Its log is {log}."));
        }
        Played::Ended(end) => end,
    };
    let failure = end.is_crash().then(|| match &end.crash_report {
        Some(report) => anyhow!("the game crashed; its report is {}", report.display()),
        None => anyhow!("the game failed; `quadrantmc instance logs {id}` has what it printed"),
    });
    let report = Report::new(&end, |end| {
        format!("Played for {}.", duration(end.seconds_played))
    })?;
    Ok(report.failing_with(failure))
}

pub(super) fn require_account_build(how: &How, ctx: &Ctx) -> Result<()> {
    match how.demo {
        true => Ok(()),
        false => ctx.require_account_build(),
    }
}

/// What came of a start.
pub(super) enum Played {
    /// It was left running.
    Runs(RunningGame),
    Ended(GameEnd),
}

/// Plays the instance `id`, which the user knows as `named`, until the game ends
/// or is left alone.
pub(super) async fn play(
    id: &str,
    named: &str,
    options: PlayOptions,
    how: How,
    ctx: &Ctx,
) -> Result<Played> {
    let launcher = ctx.host.launcher();
    let account = match &how.account {
        Some(account) => Some(find_player(ctx.host.minecraft(), account).await?),
        None => None,
    };
    if how.password_stdin {
        let mut typed = String::new();
        std::io::stdin().read_to_string(&mut typed)?;
        let typed = typed.trim_end_matches(['\r', '\n']).to_string();
        let password = Password::new(typed).map_err(|refusal| match refusal {
            PasswordRefusal::Empty => anyhow!("the password is empty"),
            PasswordRefusal::TooLong => anyhow!("the password is too long"),
        })?;
        unlock(ctx, id, account, password).await?;
    }
    let options = PlayOptions {
        demo: how.demo,
        any_java: how.any_java,
        player: PlayAs {
            account,
            offline: how.offline,
        },
        ..options
    };
    let events = ctx.host.subscribe_events();
    let of_start = ctx.host.subscribe_events();
    let started = {
        let _progress = ctx.out.track_progress(&ctx.host);
        tokio::select! {
            started = launcher.play(id, options) => started,
            _ = crate::output::interrupted() => Err(PlayError::Cancelled),
        }
    };
    let game = started.map_err(|error| in_words(error, named, how.offline))?;
    warn_of_backups(ctx, of_start);
    let made_up = ctx.host.minecraft().offline_names().unwrap_or_default();
    let is_made_up = made_up
        .iter()
        .any(|player| matches!(&game.player, PlayingAs::Offline { name } if *name == player.name));
    ctx.out.note(describe(&game, how.offline || is_made_up));
    if how.detach {
        return Ok(Played::Runs(game));
    }
    let end = tokio::select! {
        end = follow(ctx, id, events) => end,
        end = interrupted(ctx, id) => end?,
    };
    // Without an end nobody can say how it went.
    let end = end.ok_or_else(|| anyhow!("lost track of the game"))?;
    Ok(Played::Ended(end))
}

/// The id of the instance to play, which has its modpack already.
pub(super) async fn chosen(args: &PlayArgs, launcher: &Launcher) -> Result<String> {
    let id = match (&args.instance, &args.modpack) {
        (Some(instance), _) => find(launcher, instance)?,
        (None, Some(modpack)) if args.new => launcher.new_for_modpack(modpack)?.id().to_string(),
        (None, Some(modpack)) => launcher.for_modpack(modpack)?.id().to_string(),
        (None, None) => bail!("name an instance or a modpack"),
    };
    if let Some(modpack) = &args.modpack {
        launcher.place_modpack(&id, modpack, false).await?;
    }
    Ok(id)
}

/// Unlocks whoever is about to play, or for an offline name an account that can
/// prove that the user owns the game. Playing itself says what is wrong when
/// that account isn't connected.
async fn unlock(ctx: &Ctx, id: &str, account: Option<Uuid>, password: Password) -> Result<()> {
    let minecraft = ctx.host.minecraft();
    let account = account.or(ctx.host.launcher().get(id)?.instance.account);
    let status = minecraft.status().await?;
    let mut connections = status.accounts.iter().map(|account| &account.connection);
    let is_made_up = |uuid| {
        let names = minecraft.offline_names().unwrap_or_default();
        names.iter().any(|player| player.uuid == uuid)
    };
    let connection = match account {
        Some(uuid) if is_made_up(uuid) => {
            let locked = status
                .accounts
                .iter()
                .find(|account| account.password_needed);
            locked.map(|account| &account.connection)
        }
        Some(uuid) => connections.find(|connection| connection.uuid == Some(uuid)),
        None => connections.next(),
    };
    if let Some(connection) = connection {
        minecraft.unlock(connection.id, password).await?;
    }
    Ok(())
}

pub(super) fn in_words(error: PlayError, id: &str, chose_offline: bool) -> anyhow::Error {
    let nobody = match error {
        PlayError::Account(nobody) => nobody,
        PlayError::WrongJava(WrongJava {
            minecraft_version,
            needed,
            chosen,
        }) => {
            // What was made for 8 breaks on every later one.
            let later = if needed > 8 { " or later" } else { "" };
            return anyhow!(
                "Minecraft {minecraft_version} needs Java {needed}{later}, and Java {chosen} was chosen for it; `quadrantmc instance set {id} --java auto` has Quadrant choose, and --any-java tries it all the same"
            );
        }
        error => return error.into(),
    };
    match nobody.error {
        MinecraftError::AccountGone => anyhow!(
            "the Minecraft account that was chosen isn't connected; name another with --account, or let the default one play with `quadrantmc instance set {id} --account default`"
        ),
        MinecraftError::NameGone => anyhow!(
            "the offline name that was chosen was removed; add it again with `quadrantmc minecraft offline-name add NAME`, or let the default account play with `quadrantmc instance set {id} --account default`"
        ),
        MinecraftError::NeverOnline => anyhow!(
            "this account hasn't played on this computer yet; play once without --offline first"
        ),
        MinecraftError::NotConnected => anyhow!(
            "no Minecraft account is connected; connect one in the Quadrant app, or add --demo to try the game's demo"
        ),
        MinecraftError::PasswordRequired if chose_offline => anyhow!(
            "this account was last checked over 30 days ago, and checking it again takes its Minecraft password; play once without --offline and with --password-stdin first"
        ),
        MinecraftError::PasswordRequired => anyhow!(
            "the Minecraft password is needed on this computer; unlock the account in the Quadrant app, or pass the password with --password-stdin"
        ),
        error => error.into(),
    }
}

/// Says which backups failed, which the game started without.
fn warn_of_backups(ctx: &Ctx, mut events: Receiver<HostEvent>) {
    loop {
        match events.try_recv() {
            Ok(HostEvent::Instance(InstanceEvent {
                change: InstanceChange::NotBackedUp(failed),
                ..
            })) => ctx.out.warn(not_backed_up(&failed)),
            Ok(_) | Err(TryRecvError::Lagged(_)) => {}
            Err(_) => return,
        }
    }
}

fn not_backed_up(failed: &NotBackedUp) -> String {
    let worlds = failed.worlds.join(", ");
    match failed.no_room {
        true => format!("There is no room on the drive to back up {worlds}."),
        false => format!("{worlds} couldn't be backed up; the game's log says why."),
    }
}

fn describe(game: &RunningGame, chose_offline: bool) -> String {
    let who = match &game.player {
        PlayingAs::Player { name } => format!("as {name}"),
        PlayingAs::Offline { name } if chose_offline => format!("as {name}, offline"),
        PlayingAs::Offline { name } => {
            format!("as {name}, offline, since Minecraft's servers can't be reached")
        }
        PlayingAs::Demo => "as a demo".to_string(),
    };
    let loader = match &game.loader {
        None => String::new(),
        Some(loader) if loader.is_fallback => format!(
            " with the installed {} {}, since the newest couldn't be fetched",
            loader.kind, loader.version
        ),
        Some(loader) => format!(" with {} {}", loader.kind, loader.version),
    };
    let version = &game.minecraft_version;
    format!(
        "Minecraft {version}{loader} started {who}, on Java {}.",
        game.java
    )
}

/// Prints the game's log on stderr until it ends.
async fn follow(ctx: &Ctx, id: &str, mut events: Receiver<HostEvent>) -> Option<GameEnd> {
    // Asked first, so that an end that nobody hears of isn't waited for.
    let over = ctx.host.launcher().over(id);
    tokio::pin!(over);
    let mut end = None;
    loop {
        let event = tokio::select! {
            biased;
            event = events.recv() => event,
            // Its event comes right after, if it wasn't dropped.
            known = &mut over, if end.is_none() => {
                end = Some(known);
                continue;
            }
            () = std::future::ready(()), if end.is_some() => return end.flatten(),
        };
        match event {
            Ok(HostEvent::Instance(event)) if event.instance == id => match event.change {
                InstanceChange::Printed(lines) => {
                    for line in lines.iter().filter(|_| !ctx.out.quiet) {
                        eprintln!("{}", for_stderr(&indented(line)));
                    }
                }
                InstanceChange::Ended(ended) => return Some(ended),
                _ => {}
            },
            Ok(_) => {}
            Err(RecvError::Lagged(_)) => {
                ctx.out
                    .note("(some lines are only in `quadrantmc instance logs`)");
            }
            Err(RecvError::Closed) => return None,
        }
    }
}

/// The first Ctrl+C asks the game to end, and the next one doesn't ask.
async fn interrupted(ctx: &Ctx, id: &str) -> Result<Option<GameEnd>> {
    crate::output::interrupted().await?;
    ctx.out
        .note("Stopping the game. Ctrl+C again ends it without saving.");
    let launcher = ctx.host.launcher();
    let politely = async {
        let (stopped, end) = tokio::join!(launcher.stop(id, Stop::Politely), launcher.over(id));
        stopped.map(|()| end)
    };
    let by_force = async {
        crate::output::interrupted().await?;
        let (stopped, end) = tokio::join!(launcher.stop(id, Stop::ByForce), launcher.over(id));
        stopped.map(|()| end)
    };
    let end = tokio::select! {
        end = politely => end?,
        end = by_force => end?,
    };
    if end.is_none() {
        bail!("the game has ended already");
    }
    Ok(end)
}
