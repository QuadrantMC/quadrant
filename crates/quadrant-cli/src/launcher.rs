//! The commands for instances, what is in them and the Minecraft account while
//! the launcher is shown, and `quadrantmc` without them while it is hidden: they
//! aren't in the help, and calling one, for its help too, is refused.

use std::ffi::OsString;

use anyhow::{Result, bail};
use clap::{
    Arg, ArgAction, CommandFactory as _, FromArgMatches as _,
    error::{ContextKind, ContextValue, ErrorKind},
};
use quadrant_host::QuadrantHost;

use crate::{Cli, GlobalArgs, host_options};

const COMMANDS: [&str; 6] = [
    "minecraft",
    "instance",
    "world",
    "server",
    "screenshot",
    "datapack",
];

/// Those of `quadrantmc modpack`.
const OF_A_MODPACK: [&str; 2] = ["server", "export-server"];
/// The commands of a modpack with an option about its server.
const WITH_A_SERVER: [&str; 2] = ["export", "share"];

/// Whatever is asked of one of these begins here.
pub async fn require(host: &QuadrantHost) -> Result<()> {
    if !host.is_launcher_shown().await {
        bail!(
            "this command isn't available to you yet; Quadrant IDs get it step by step, \
             so sign in with `quadrantmc account login` or try again later"
        );
    }
    Ok(())
}

/// What to print for `words` that clap couldn't make a command of, most often
/// because they ask for help.
pub fn explain(mut error: clap::Error, words: &[OsString]) -> Result<clap::Error> {
    if error.kind() == ErrorKind::DisplayVersion {
        return Ok(error);
    }
    let (command, global) = understood(words)?;
    let options = host_options(global.data_dir, global.api_url, global.keyring_service);
    let is_shown = if command.is_some_and(|name| is_of_the_launcher(&name)) {
        let host = QuadrantHost::new(options?)?;
        tokio::runtime::Runtime::new()?.block_on(require(&host))?;
        true
    } else {
        // Help for the rest needs nothing and nobody.
        options.is_ok_and(|options| options.shows_launcher())
    };
    if is_shown {
        let again = with_the_commands().try_get_matches_from(words);
        return Ok(again.err().unwrap_or(error));
    }
    for kind in [
        ContextKind::SuggestedSubcommand,
        ContextKind::ValidSubcommand,
    ] {
        if let Some(ContextValue::Strings(mut names)) = error.remove(kind) {
            names.retain(|name| {
                let name = name.as_str();
                !COMMANDS.contains(&name) && !OF_A_MODPACK.contains(&name)
            });
            if !names.is_empty() {
                error.insert(kind, ContextValue::Strings(names));
            }
        }
    }
    Ok(error)
}

/// Whether `command`, as [`understood`] has it, is only there with the launcher.
fn is_of_the_launcher(command: &str) -> bool {
    match command.split_once(' ') {
        Some(("modpack", name)) => OF_A_MODPACK.contains(&name),
        _ => COMMANDS.contains(&command),
    }
}

/// The command, for a modpack's with its own after it, and the options that `words` name, as far as they make sense.
fn understood(words: &[OsString]) -> Result<(Option<String>, GlobalArgs)> {
    // clap's own flags would end this with the help or the version, wherever
    // they are, as in `-vh`.
    let help = Arg::new("help").short('h').long("help").global(true);
    let matches = Cli::command()
        .disable_help_flag(true)
        .disable_help_subcommand(true)
        .disable_version_flag(true)
        .arg(help.action(ArgAction::Count))
        .ignore_errors(true)
        .try_get_matches_from(words.iter().filter(|word| *word != "help"))?;
    let command = matches.subcommand().map(|(name, matches)| {
        let of_a_modpack = matches.subcommand_name().filter(|_| name == "modpack");
        of_a_modpack.map_or_else(|| name.to_string(), |it| format!("{name} {it}"))
    });
    Ok((command, GlobalArgs::from_arg_matches(&matches)?))
}

/// `quadrantmc` as its help shows it while the launcher is shown.
fn with_the_commands() -> clap::Command {
    let show =
        |cli: clap::Command, name: &&str| cli.mut_subcommand(*name, |command| command.hide(false));
    let cli = COMMANDS.iter().fold(Cli::command(), show);
    let show_option = |modpack: clap::Command, name: &&str| {
        modpack.mut_subcommand(*name, |command| {
            command.mut_arg("without_server", |option| option.hide(false))
        })
    };
    cli.mut_subcommand("modpack", |modpack| {
        let modpack = OF_A_MODPACK.iter().fold(modpack, show);
        WITH_A_SERVER.iter().fold(modpack, show_option)
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::{
        Ctx, NO_API,
        datapack::{DataPackCommand, WorldRef},
        dispatch,
        instance::InstanceCommand,
        minecraft::MinecraftCommand,
        screenshot::ScreenshotCommand,
        server::ServerCommand,
        world::WorldCommand,
    };

    /// What `quadrantmc` answers to these words, which make no command.
    fn answer(data: &Path, words: &str) -> Result<String> {
        quadrant_host::test_support::use_memory_keyring();
        let mut all = vec!["quadrantmc".into(), "--data-dir".into(), data.into()];
        if !words.contains("--api-url") {
            all.extend(["--api-url", NO_API].map(OsString::from));
        }
        all.extend(words.split_whitespace().map(OsString::from));
        let error = Cli::command().try_get_matches_from(&all).unwrap_err();
        explain(error, &all).map(|error| error.to_string())
    }

    /// A data folder in which the server just said that the account has these.
    fn told(dir: &Path, features: &[&str]) {
        told_of("accountFeatures", dir, features);
    }

    fn told_of(whose: &str, dir: &Path, features: &[&str]) {
        let now = chrono::Utc::now().timestamp_millis();
        let answer = serde_json::json!({ "login": null, "features": features, "at": now });
        let config = serde_json::json!({ whose: answer }).to_string();
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("config.json"), config).unwrap();
    }

    fn names_them(text: &str) -> bool {
        COMMANDS.iter().any(|name| {
            text.contains(&format!("\n  {name} ")) || text.contains(&format!("'{name}'"))
        })
    }

    #[test]
    fn hidden_the_commands_are_in_no_answer() {
        let dir = tempfile::tempdir().unwrap();
        let new = dir.path().join("new");
        for words in [
            "--help",
            "help",
            "instanc",
            "minecraf status",
            "worl",
            "datapac",
            "modpack --help",
            "modpack serve",
        ] {
            let text = answer(&new, words).unwrap();
            assert!(!names_them(&text), "{words}: {text}");
        }
        assert!(!new.exists(), "help makes no data folder");

        let told_no = dir.path().join("no");
        told(&told_no, &["another"]);
        assert!(!names_them(&answer(&told_no, "--help").unwrap()));
        for words in [
            "instance",
            "instance --help",
            "instance play",
            "help instance",
            "minecraft --help",
            "world list",
            "help server",
            "screenshot",
            "datapack --help",
            "modpack server --help",
            "help modpack server",
        ] {
            let refusal = answer(&told_no, words).unwrap_err().to_string();
            assert!(refusal.contains("isn't available to you yet"), "{words}");
        }
        let typo = answer(&told_no, "modpac").unwrap();
        assert!(typo.contains("'modpack'"), "{typo}");
    }

    #[test]
    fn shown_the_help_has_them() {
        let dir = tempfile::tempdir().unwrap();
        told(dir.path(), &["launcher"]);
        let help = answer(dir.path(), "--help").unwrap();
        assert!(names_them(&help), "{help}");
        let help = answer(dir.path(), "modpack --help").unwrap();
        assert!(help.contains("\n  server "), "{help}");
        for words in ["modpack export --help", "modpack share --help"] {
            let help = answer(dir.path(), words).unwrap();
            assert!(help.contains("--without-server"), "{help}");
        }
        for words in ["instance --help", "help instance", "instance bogus"] {
            let text = answer(dir.path(), words).unwrap();
            assert!(text.contains("quadrantmc instance"), "{words}: {text}");
        }
        assert!(
            answer(dir.path(), "instanc")
                .unwrap()
                .contains("'instance'")
        );
    }

    /// Packaging checks an installed `quadrantmc` with it.
    #[test]
    fn the_version_is_an_answer_and_no_failure() {
        let dir = tempfile::tempdir().unwrap();
        for words in ["--version", "-V", "-qV"] {
            let words = ["quadrantmc", words].map(OsString::from);
            let error = Cli::command().try_get_matches_from(&words).unwrap_err();
            let answer = explain(error, &words).unwrap();
            assert_eq!(answer.exit_code(), 0);
            assert!(answer.to_string().contains(env!("CARGO_PKG_VERSION")));
        }
        assert!(answer(dir.path(), "--version").is_ok());
    }

    #[test]
    fn help_beside_other_flags_is_still_help() {
        let dir = tempfile::tempdir().unwrap();
        told(dir.path(), &["another"]);
        for words in ["-qh", "-hq", "-vvh", "-hV", "modpack -qh", "-q modpack -h"] {
            let text = answer(dir.path(), words).unwrap();
            assert!(text.contains("Usage: quadrantmc"), "{words}: {text}");
            assert!(!names_them(&text), "{words}: {text}");
        }
        for words in [
            "instance -vh",
            "instance list -vh",
            "minecraft -hq",
            "instance -hh",
        ] {
            let refusal = answer(dir.path(), words).unwrap_err().to_string();
            assert!(refusal.contains("isn't available to you yet"), "{words}");
        }
    }

    #[test]
    fn help_needs_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("config.json");
        let names = || {
            let entries = std::fs::read_dir(dir.path()).unwrap();
            let names = entries.map(|entry| entry.unwrap().file_name());
            names.collect::<Vec<_>>()
        };
        let helps = || {
            for words in [
                "--help",
                "modpack --help",
                "--api-url nonsense --help",
                "modpac",
            ] {
                let text = answer(dir.path(), words).unwrap();
                assert!(!names_them(&text), "{words}: {text}");
            }
        };
        helps();
        assert!(names().is_empty());
        std::fs::write(&config, "{").unwrap();
        helps();
        assert_eq!(names(), ["config.json"]);
        std::fs::remove_file(&config).unwrap();
        // Can't be read at all.
        std::fs::create_dir(&config).unwrap();
        helps();
        assert_eq!(names(), ["config.json"]);
    }

    #[tokio::test]
    async fn the_commands_run_only_while_it_is_shown() {
        let dir = tempfile::tempdir().unwrap();
        let instance = || "Isles".to_string();
        let commands = || {
            [
                crate::Command::Instance(InstanceCommand::List),
                crate::Command::Minecraft(MinecraftCommand::Status),
                crate::Command::World(WorldCommand::List {
                    instance: instance(),
                }),
                crate::Command::Server(ServerCommand::List {
                    instance: instance(),
                    ping: false,
                }),
                crate::Command::Screenshot(ScreenshotCommand::List {
                    instance: instance(),
                }),
                crate::Command::DataPack(DataPackCommand::List {
                    world: WorldRef {
                        instance: instance(),
                        world: "Home".to_string(),
                    },
                }),
            ]
        };
        let hidden = Ctx::showing(&[], dir.path());
        for command in commands() {
            let refusal = dispatch(command, &hidden).await.err().unwrap();
            assert!(refusal.to_string().contains("isn't available to you yet"));
        }
        let shown = Ctx::in_dir(dir.path());
        let [list, ..] = commands();
        assert!(dispatch(list, &shown).await.is_ok());
    }

    /// Everybody has the launcher then, and nobody is signed in.
    #[tokio::test]
    async fn without_a_quadrant_id_a_new_instance_is_refused_and_the_rest_works() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        told_of("featuresOfAll", &data, &["launcher"]);
        assert!(names_them(&answer(&data, "--help").unwrap()));
        let ctx = Ctx::showing(&[], dir.path());
        let run = async |words: &str| {
            let words = ["quadrantmc"].into_iter().chain(words.split_whitespace());
            let command = <Cli as clap::Parser>::try_parse_from(words)
                .unwrap()
                .command;
            dispatch(command, &ctx).await
        };
        run("instance list").await.unwrap();
        let refusal = run("instance create Isles --minecraft 1.21.1").await;
        assert_eq!(
            crate::i18n::describe(refusal.err().unwrap()),
            "This needs a Quadrant ID. Sign in first."
        );
    }
}
