//! Playing an instance from a terminal.

use std::io::Read as _;

use anyhow::{Result, anyhow, bail};
use clap::Args;
use quadrant_core::{
    account::minecraft::{
        MinecraftError,
        secret::{Password, PasswordRefusal},
    },
    events::{GameEnd, HostEvent, InstanceChange, PlayingAs, RunningGame},
};
use quadrant_host::launcher::{PlayError, PlayOptions, Stop};
use tokio::sync::broadcast::{Receiver, error::RecvError};

use super::{
    find,
    show::{duration, indented},
};
use crate::{
    Ctx,
    output::{Report, plain},
};

#[derive(Debug, Args)]
pub struct PlayArgs {
    instance: String,
    /// Play the demo, which the game itself limits. It needs no account.
    #[arg(long)]
    demo: bool,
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
    let id = find(launcher, &args.instance)?;
    if !args.demo {
        ctx.require_account_build()?;
    }
    if args.password_stdin {
        let mut typed = String::new();
        std::io::stdin().read_to_string(&mut typed)?;
        let typed = typed.trim_end_matches(['\r', '\n']).to_string();
        let password = Password::new(typed).map_err(|refusal| match refusal {
            PasswordRefusal::Empty => anyhow!("the password is empty"),
            PasswordRefusal::TooLong => anyhow!("the password is too long"),
        })?;
        ctx.host.minecraft().unlock(password).await?;
    }
    let options = PlayOptions { demo: args.demo };
    let events = ctx.host.subscribe_events();
    let started = {
        let _progress = ctx.out.track_progress(&ctx.host);
        tokio::select! {
            started = launcher.play(&id, options) => started,
            _ = tokio::signal::ctrl_c() => Err(PlayError::Cancelled),
        }
    };
    let game = started.map_err(in_words)?;
    ctx.out.note(describe(&game));
    if args.detach {
        let log = launcher.game_folder(&id)?.join("logs").join("latest.log");
        let log = log.display();
        return Report::new(&game, |_| format!("{id} runs. Its log is {log}."));
    }

    let end = tokio::select! {
        end = follow(ctx, &id, events) => end,
        end = interrupted(ctx, &id) => end?,
    };
    // Without an end nobody can say how it went.
    let end = end.ok_or_else(|| anyhow!("lost track of the game"))?;
    let failure = end.is_crash().then(|| match &end.crash_report {
        Some(report) => anyhow!("the game crashed; its report is {}", report.display()),
        None => anyhow!("the game failed; `quadrantmc instance logs {id}` has what it printed"),
    });
    let report = Report::new(&end, |end| {
        format!("Played for {}.", duration(end.seconds_played))
    })?;
    Ok(report.failing_with(failure))
}

fn in_words(error: PlayError) -> anyhow::Error {
    match error {
        PlayError::Account(MinecraftError::NotConnected) => anyhow!(
            "no Minecraft account is connected; connect one in the Quadrant app, or add --demo to try the game's demo"
        ),
        PlayError::Account(MinecraftError::PasswordRequired) => anyhow!(
            "the Minecraft password is needed on this computer; unlock the account in the Quadrant app, or pass the password with --password-stdin"
        ),
        error => error.into(),
    }
}

fn describe(game: &RunningGame) -> String {
    let who = match &game.player {
        PlayingAs::Player { name } => format!("as {name}"),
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
                        eprintln!("{}", plain(&indented(line)));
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
    tokio::signal::ctrl_c().await?;
    ctx.out
        .note("Stopping the game. Ctrl+C again ends it without saving.");
    let launcher = ctx.host.launcher();
    let politely = async {
        let (stopped, end) = tokio::join!(launcher.stop(id, Stop::Politely), launcher.over(id));
        stopped.map(|()| end)
    };
    let by_force = async {
        tokio::signal::ctrl_c().await?;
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
