//! The commands for instances, what is in them and the Minecraft account while
//! the launcher is shown, and `quadrantmc` without them while it is hidden: they
//! aren't in the help, and calling one, for its help too, is refused.

use std::ffi::OsString;

use anyhow::{Result, bail};
use clap::{
    CommandFactory as _, FromArgMatches as _,
    error::{ContextKind, ContextValue},
};
use quadrant_host::QuadrantHost;

use crate::{Cli, GlobalArgs, build_host, data_folder};

const COMMANDS: [&str; 6] = [
    "minecraft",
    "instance",
    "world",
    "server",
    "screenshot",
    "datapack",
];

/// Whatever is asked of one of the [`COMMANDS`] begins here.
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
    let (command, global) = understood(words)?;
    let is_ours = command.is_some_and(|name| COMMANDS.contains(&name.as_str()));
    let is_there = data_folder(global.data_dir.clone()).is_ok_and(|dir| dir.is_dir());
    // Help for the rest asks nobody, and makes no data folder.
    let is_shown = if is_ours || is_there {
        let host = build_host(global.data_dir, global.api_url, global.keyring_service)?;
        if is_ours {
            tokio::runtime::Runtime::new()?.block_on(require(&host))?;
        }
        host.launcher().is_shown()
    } else {
        false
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
            names.retain(|name| !COMMANDS.contains(&name.as_str()));
            if !names.is_empty() {
                error.insert(kind, ContextValue::Strings(names));
            }
        }
    }
    Ok(error)
}

/// The command and the options that `words` name, as far as they make sense.
fn understood(words: &[OsString]) -> Result<(Option<String>, GlobalArgs)> {
    let is_help = |word: &OsString| ["help", "--help", "-h"].iter().any(|help| word == help);
    let matches = Cli::command()
        .ignore_errors(true)
        .try_get_matches_from(words.iter().filter(|word| !is_help(word)))?;
    let command = matches.subcommand_name().map(str::to_string);
    Ok((command, GlobalArgs::from_arg_matches(&matches)?))
}

/// `quadrantmc` as its help shows it while the launcher is shown.
fn with_the_commands() -> clap::Command {
    COMMANDS.iter().fold(Cli::command(), |cli, name| {
        cli.mut_subcommand(name, |command| command.hide(false))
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
        all.extend(["--api-url", NO_API].map(OsString::from));
        all.extend(words.split_whitespace().map(OsString::from));
        let error = Cli::command().try_get_matches_from(&all).unwrap_err();
        explain(error, &all).map(|error| error.to_string())
    }

    /// A data folder in which the server just said that the account has these.
    fn told(dir: &Path, features: &[&str]) {
        let now = chrono::Utc::now().timestamp();
        let answer = serde_json::json!({ "login": null, "features": features, "at": now });
        let config = serde_json::json!({ "accountFeatures": answer }).to_string();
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
}
