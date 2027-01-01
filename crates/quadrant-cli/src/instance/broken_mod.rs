//! Finding the mod that breaks an instance from a terminal, one command for each
//! step. What is printed says what the next one is.

use anyhow::{Result, anyhow, bail};
use clap::{Args, Subcommand, ValueEnum};
use quadrant_core::launcher::{
    broken_mod::{Answer, Crash, RoundKind, Search, Verdict, Waits},
    instance::SearchSize,
};
use quadrant_host::{
    launcher::{InstanceState, PlayOptions, SearchInfo, SuspectNow},
    pack_repairs::Repaired,
};
use serde_json::{Value, json};

use super::{find, play};
use crate::{Ctx, content::format_size, look::table, output::Report, world::find_world};

#[derive(Debug, Args)]
pub struct SearchArgs {
    instance: String,
    #[command(subcommand)]
    step: Option<Step>,
}

#[derive(Debug, Subcommand)]
pub enum Step {
    /// Say how far the search is and what comes next. So does no step at all.
    Status,
    /// Begin. This copies the mods, the configuration and the packs.
    Start {
        /// Play the rounds in a copy of this world, by its folder or name.
        #[arg(long, value_name = "WORLD")]
        world: Option<String>,
        /// Only say how much that would be, and begin nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Play the next round, or the last one again. Prints the game's log until it
    /// ends. The crash that is looked for answers the round by itself, if it says
    /// why.
    Play(play::How),
    /// Say whether the problem was there in the last round.
    Answer { answer: Said },
    /// Take the last answer back.
    Undo,
    /// Turn off the mod that was found, with those that need it. That ends the
    /// search, unless it can be another mod too.
    TurnOff {
        /// Which one, by its name or file, if there are several.
        #[arg(name = "MOD")]
        named: Option<String>,
    },
    /// Install another version of the mod that was found, which ends the search
    /// like `turn-off`. Only for a mod of a modpack.
    OtherVersion {
        /// Which one, by its name or file, if there are several.
        #[arg(name = "MOD")]
        named: Option<String>,
    },
    /// End the search, also its game, and delete the temporary copy.
    Stop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Said {
    /// The problem is still there.
    Yes,
    /// It is gone.
    No,
    /// Nobody can tell. Another round goes around it.
    Unsure,
}

impl From<Said> for Answer {
    fn from(said: Said) -> Self {
        match said {
            Said::Yes => Self::StillThere,
            Said::No => Self::Gone,
            Said::Unsure => Self::Unclear,
        }
    }
}

pub async fn run(args: SearchArgs, ctx: &Ctx) -> Result<Report> {
    let launcher = ctx.host.launcher();
    let id = find(launcher, &args.instance)?;
    let there = launcher.search_of(&id)?;
    let search = || {
        let how = format!("quadrantmc instance find-broken-mod {id} start");
        there
            .clone()
            .ok_or_else(|| anyhow!("no search of {id} is under way; `{how}` begins one"))
    };
    match args.step.unwrap_or(Step::Status) {
        Step::Status => match &there {
            Some(search) => status(search),
            None => Report::new(&json!({ "instance": id, "state": "none" }), |_| {
                format!("No mod of {id} is being looked for.")
            }),
        },
        Step::Start { world, dry_run } => {
            if there.is_some() {
                bail!("a search of {id} is under way; `stop` ends it");
            }
            let world = match world {
                Some(world) => Some(find_world(launcher, &id, &world).await?),
                None => None,
            };
            if dry_run {
                return size(launcher.search_size(&id, world).await?);
            }
            status(&launcher.start_search(&id, world).await?)
        }
        Step::Play(how) => {
            let SearchInfo {
                stand_in, search, ..
            } = search()?;
            if search.rounds.search().verdict().is_some() {
                bail!("the search is over; `undo` takes the last answer back");
            }
            play::require_account_build(&how, ctx)?;
            play::play(&stand_in, &id, PlayOptions::default(), how, ctx).await?;
            let now = launcher.search_of(&id)?;
            status(&now.ok_or_else(|| anyhow!("the search was ended"))?)
        }
        Step::Answer { answer } => {
            let waits = search()?.search.rounds.waits().clone();
            if waits == Waits::ForTheGame {
                bail!("there is nothing to answer before the round was played");
            }
            status(&launcher.answer_round(&id, answer.into()).await?)
        }
        Step::Undo => {
            if search()?.search.rounds.search().told().is_empty() {
                bail!("nothing was answered yet");
            }
            status(&launcher.undo_answer(&id).await?)
        }
        Step::TurnOff { named } => {
            let place = chosen(search()?.search.rounds.search(), named.as_deref())?;
            let off = ctx.host.turn_off_found(&id, place).await?;
            let goes_on = launcher.search_of(&id)?.is_some();
            Report::new(&json!({ "turnedOff": off, "goesOn": goes_on }), |_| {
                let off = format!("Turned off {}.", off.join(", "));
                match goes_on {
                    true => format!(
                        "{off} Play {id} to see whether that helps. If it doesn't, `quadrantmc instance find-broken-mod {id}` lists the others."
                    ),
                    false => off,
                }
            })
        }
        Step::OtherVersion { named } => {
            let info = search()?;
            let search = info.search.rounds.search();
            let place = chosen(search, named.as_deref())?;
            let name = &search.suspects()[place].name;
            match ctx.host.replace_found(&id, place).await? {
                Repaired::Installed { version, .. } => {
                    Report::new(&json!({ "mod": name, "version": version }), |_| {
                        format!("{name} is now {version}. Play {id} to see whether that helps.")
                    })
                }
                Repaired::Lacks(_) => bail!("there is no other version of {name} that fits"),
                Repaired::TurnedOn(_) | Repaired::Already => {
                    Ok(Report::message(format!("{name} is as it should be.")))
                }
            }
        }
        Step::Stop => {
            launcher.end_search(&id).await?;
            Ok(Report::message(format!("No mod of {id} is looked for.")))
        }
    }
}

fn size(size: SearchSize) -> Result<Report> {
    let json = json!({ "bytes": size.bytes, "free": size.free, "fits": size.fits() });
    Report::new(&json, |_| {
        let takes = format!("A search takes {}.", format_size(size.bytes));
        match size.free {
            Some(free) if !size.fits() => {
                format!(
                    "{takes} That is too much, only {} is free.",
                    format_size(free)
                )
            }
            _ => takes,
        }
    })
}

/// The places of what the search found, and nothing before that.
fn found(search: &Search) -> &[usize] {
    match search.verdict() {
        Some(Verdict::Found { mods, .. } | Verdict::OneOf { mods, .. }) => mods,
        _ => &[],
    }
}

/// The one of the found mods that `named` is the name or the file of.
fn chosen(search: &Search, named: Option<&str>) -> Result<usize> {
    let found = found(search);
    let suspects = search.suspects();
    let mut fitting = found.iter().copied().filter(|place| {
        let it = &suspects[*place];
        named.is_none_or(|named| it.name.eq_ignore_ascii_case(named) || it.file == named)
    });
    match (fitting.next(), fitting.next(), named) {
        (Some(only), None, _) => Ok(only),
        (None, _, _) if found.is_empty() => bail!("no mod was found yet"),
        (None, _, Some(named)) => bail!("{named:?} is none of {}", names(search, found)),
        _ => bail!("name one of {}", names(search, found)),
    }
}

fn names(search: &Search, places: &[usize]) -> String {
    let names = places.iter().map(|place| &*search.suspects()[*place].name);
    names.collect::<Vec<_>>().join(", ")
}

/// What the search waits for, in a word for scripts.
fn state(info: &SearchInfo) -> &'static str {
    match (&info.state, info.search.rounds.waits()) {
        (InstanceState::Running { .. } | InstanceState::Installing { .. }, _) => "playing",
        _ if info.search.rounds.search().verdict().is_some() => "over",
        (_, Waits::ForTheGame) => "play",
        (_, Waits::ForAnAnswer { .. }) => "answer",
    }
}

fn status(info: &SearchInfo) -> Result<Report> {
    let (rounds, state) = (&info.search.rounds, state(info));
    let search = rounds.search();
    let round = search.round();
    let listed = |places: &[usize]| -> Vec<Value> {
        let mods = places.iter().map(|place| &search.suspects()[*place]);
        mods.map(|it| json!({ "name": it.name, "version": it.version, "file": it.file }))
            .collect()
    };
    let in_question = |places: &[usize]| {
        let mut mods = listed(places);
        for (it, place) in mods.iter_mut().zip(places) {
            it["now"] = json!(now(info, *place));
        }
        mods
    };
    let verdict = search.verdict().map(|verdict| match verdict {
        Verdict::NotHere => json!({ "kind": "notHere" }),
        Verdict::NotTheMods => json!({ "kind": "notTheMods" }),
        Verdict::Found {
            mods,
            with,
            is_sure,
        } => json!({
            "kind": "found", "mods": listed(mods), "needs": listed(with), "isSure": is_sure,
        }),
        Verdict::OneOf { mods, with } => json!({
            "kind": "oneOf", "mods": in_question(mods), "togetherWith": listed(with),
        }),
    });
    let crash = match rounds.waits() {
        Waits::ForAnAnswer { crash } => crash.as_ref(),
        Waits::ForTheGame => None,
    };
    let on = round.as_ref().map(|round| {
        let on: Vec<_> = round.on.iter().copied().collect();
        listed(&on)
    });
    let json = json!({
        "instance": info.of,
        "world": info.search.world,
        "state": state,
        "round": round.as_ref().map(|round| json!({
            "number": search.told().len() + 1, "kind": round.kind, "mods": on,
        })),
        "roundsLeft": search.rounds_left(),
        "crash": crash,
        "leftOut": info.search.left_out,
        "verdict": verdict,
    });
    Report::new(&json, |_| in_words(info, state, crash))
}

fn in_words(info: &SearchInfo, state: &str, crash: Option<&Crash>) -> String {
    let search = info.search.rounds.search();
    let command = format!("quadrantmc instance find-broken-mod {}", info.of);
    let Some(round) = search.round() else {
        return format!(
            "{}\n\n{}",
            found_in_words(info),
            next_steps(search, &command)
        );
    };
    let with = match round.kind {
        RoundKind::WithAll => "all mods, to see whether the problem is there".to_string(),
        RoundKind::WithNone => "no mods, to see whether it is gone".to_string(),
        RoundKind::WithSome | RoundKind::Alone => {
            format!("{} of {} mods", round.on.len(), search.suspects().len())
        }
    };
    let left_out = match &info.search.left_out[..] {
        files if files.is_empty() || round.kind != RoundKind::WithAll => String::new(),
        files => format!(
            "In no round, as they are in subfolders of `mods`: {}\n",
            files.join(", ")
        ),
    };
    let number = search.told().len() + 1;
    let left = search.rounds_left();
    let next = match state {
        "playing" => "Its game runs.".to_string(),
        "play" => format!("Play it with `{command} play`."),
        _ => {
            let crash = match crash {
                Some(Crash { error: Some(error) }) => format!("The game crashed: {error}\n"),
                Some(Crash { error: None }) => "The game crashed.\n".to_string(),
                None => String::new(),
            };
            format!("{crash}Is the problem still there? `{command} answer yes|no|unsure`")
        }
    };
    format!("Round {number}, with {with}. About {left} left with this one.\n{left_out}{next}")
}

/// How the instance has a mod that was searched.
fn now(info: &SearchInfo, place: usize) -> &'static str {
    match info.changed.get(&place) {
        None => "on",
        Some(SuspectNow::Off) => "off",
        Some(SuspectNow::Gone) => "changed",
    }
}

fn found_in_words(info: &SearchInfo) -> String {
    let search = info.search.rounds.search();
    match search.verdict() {
        None => String::new(),
        Some(Verdict::NotHere) => {
            "The problem wasn't there with all mods. It may come from a world: begin again with --world."
                .to_string()
        }
        Some(Verdict::NotTheMods) => {
            "The problem is there without any mods too, so none of them causes it.".to_string()
        }
        Some(Verdict::Found { mods, is_sure, .. }) => {
            let heading = match (mods.len(), is_sure) {
                (1, true) => "This mod causes the problem:",
                (1, false) => "This mod most likely causes the problem:",
                (_, _) => "These mods cause the problem together:",
            };
            format!("{heading}\n{}", mods_table(info, mods))
        }
        Some(Verdict::OneOf { mods, .. }) => {
            format!(
                "It is most likely one of these mods, and another one can have a part in it:\n{}",
                mods_table(info, mods)
            )
        }
    }
}

fn mods_table(info: &SearchInfo, places: &[usize]) -> String {
    let suspects = info.search.rounds.search().suspects();
    let rows: Vec<_> = places
        .iter()
        .map(|place| {
            let it = &suspects[*place];
            let version = it.version.clone().unwrap_or_default();
            let now = match now(info, *place) {
                "on" => "",
                now => now,
            };
            [it.name.clone(), version, it.file.clone(), now.to_string()]
        })
        .collect();
    table(["Name", "Version", "File", "State"], &rows)
}

fn next_steps(search: &Search, command: &str) -> String {
    match found(search) {
        [] => format!("`{command} stop` ends the search."),
        _ => format!(
            "`{command} turn-off` turns it off, `other-version` installs another version, and `stop` ends the search without a change."
        ),
    }
}
