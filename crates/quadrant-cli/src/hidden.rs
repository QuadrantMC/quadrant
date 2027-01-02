//! The commands that come with a feature of the account, and `quadrantmc`
//! without them while it is hidden: they aren't in the help, and calling one,
//! for its help too, is refused.

use std::ffi::OsString;

use anyhow::{Result, bail};
use clap::{
    Arg, ArgAction, CommandFactory as _, FromArgMatches as _,
    error::{ContextKind, ContextValue, ErrorKind},
};
use clap_complete::Shell;
#[cfg(feature = "launcher")]
use quadrant_core::events::LauncherAccess;
use quadrant_host::{QuadrantHost, QuadrantHostOptions};

use crate::{Cli, GlobalArgs, host_options, output::Report};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Feature {
    #[cfg(feature = "launcher")]
    Launcher,
    Social,
}

/// The commands of a modpack with an option about its server.
#[cfg(feature = "launcher")]
const WITH_A_SERVER: [&str; 2] = ["export", "share"];

impl Feature {
    pub const ALL: &[Self] = &[
        #[cfg(feature = "launcher")]
        Self::Launcher,
        Self::Social,
    ];

    /// Those of `quadrantmc modpack` with that before them.
    fn commands(self) -> &'static [&'static str] {
        match self {
            #[cfg(feature = "launcher")]
            Self::Launcher => &[
                "minecraft",
                "instance",
                "world",
                "server",
                "screenshot",
                "datapack",
                "modpack server",
                "modpack export-server",
            ],
            Self::Social => &["friends"],
        }
    }

    fn with_command(name: &str) -> Option<Self> {
        let mut all = Self::ALL.iter().copied();
        all.find(|feature| feature.commands().contains(&name))
    }

    /// Whose the command called `name` is, wherever it is.
    fn with_name(name: &str) -> Option<Self> {
        let mut all = Self::ALL.iter().copied();
        all.find(|feature| {
            let mut names = feature.commands().iter();
            names.any(|it| it.split(' ').next_back() == Some(name))
        })
    }

    /// Whether a host with `options` begins by showing it. Asks nobody.
    fn is_shown_with(self, options: &QuadrantHostOptions) -> bool {
        match self {
            #[cfg(feature = "launcher")]
            Self::Launcher => options.shows_launcher(),
            Self::Social => options.shows_social(),
        }
    }

    /// Whether `host` knows already that it is shown. Asks nobody.
    fn is_known_by(self, host: &QuadrantHost) -> bool {
        match self {
            #[cfg(feature = "launcher")]
            Self::Launcher => host.shows_launcher(),
            Self::Social => host.shows_social(),
        }
    }

    /// Whatever is asked of one of the commands begins here.
    pub async fn require(self, host: &QuadrantHost) -> Result<()> {
        let is_shown = match self {
            #[cfg(feature = "launcher")]
            Self::Launcher => host.is_launcher_shown().await,
            Self::Social => host.is_social_shown().await,
        };
        #[cfg(feature = "launcher")]
        if self == Self::Launcher && host.launcher().access() == LauncherAccess::TurnedOff {
            bail!(
                "you turned playing in Quadrant off; turn it on again with \
                 `quadrantmc settings set launcher true`"
            );
        }
        if !is_shown {
            bail!(
                "this command isn't available to you yet; Quadrant IDs get it step by step, \
                 so sign in with `quadrantmc account login` or try again later"
            );
        }
        Ok(())
    }
}

/// What to print for `words` that clap couldn't make a command of, most often
/// because they ask for help.
pub fn explain(error: clap::Error, words: &[OsString]) -> Result<clap::Error> {
    if error.kind() == ErrorKind::DisplayVersion {
        return Ok(error);
    }
    let (command, global) = understood(words)?;
    let options = host_options(global.data_dir, global.api_url, global.keyring_service);
    let asked = command.and_then(|name| Feature::with_command(&name));
    // Help for the rest needs nothing and nobody.
    let begins_with = |feature: &Feature| {
        let options = options.as_ref();
        options.is_ok_and(|options| feature.is_shown_with(options))
    };
    let mut shown: Vec<_> = Feature::ALL.iter().copied().filter(begins_with).collect();
    if let Some(feature) = asked {
        let host = QuadrantHost::new(options?)?;
        tokio::runtime::Runtime::new()?.block_on(feature.require(&host))?;
        shown.push(feature);
    }
    let again = with_the_commands(&shown).try_get_matches_from(words);
    let mut error = again.err().unwrap_or(error);
    let is_hidden = |name: &str| {
        let feature = Feature::with_name(name);
        feature.is_some_and(|feature| !shown.contains(&feature))
    };
    for kind in [
        ContextKind::SuggestedSubcommand,
        ContextKind::ValidSubcommand,
    ] {
        if let Some(ContextValue::Strings(mut names)) = error.remove(kind) {
            names.retain(|name| !is_hidden(name));
            if !names.is_empty() {
                error.insert(kind, ContextValue::Strings(names));
            }
        }
    }
    Ok(error)
}

/// The command, for a modpack's with its own after it, and the options that
/// `words` name, as far as they make sense.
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

/// `quadrantmc` as its help shows it with `shown`.
fn with_the_commands(shown: &[Feature]) -> clap::Command {
    let names = shown.iter().flat_map(|feature| feature.commands());
    let show = |command: clap::Command| command.hide(false);
    let cli = names.fold(Cli::command(), |cli, name| match name.split_once(' ') {
        Some((group, name)) => cli.mut_subcommand(group, |it| it.mut_subcommand(name, show)),
        None => cli.mut_subcommand(name, show),
    });
    #[cfg(feature = "launcher")]
    if shown.contains(&Feature::Launcher) {
        return cli.mut_subcommand("modpack", |modpack| {
            WITH_A_SERVER.iter().fold(modpack, |modpack, name| {
                modpack.mut_subcommand(*name, |command| {
                    command.mut_arg("without_server", |option| option.hide(false))
                })
            })
        });
    }
    cli
}

/// The script that completes commands in `shell`. It has those of a feature once
/// this computer knows that the user has that.
pub fn completions(shell: Shell, host: &QuadrantHost) -> Result<Report> {
    let known = Feature::ALL.iter().copied();
    let known: Vec<_> = known.filter(|feature| feature.is_known_by(host)).collect();
    let mut script = Vec::new();
    let mut command = visible(&with_the_commands(&known));
    clap_complete::generate(shell, &mut command, "quadrantmc", &mut script);
    Ok(Report::message(String::from_utf8(script)?))
}

/// `command` without what its help leaves out, which the scripts would have.
fn visible(command: &clap::Command) -> clap::Command {
    let about = command.get_about().cloned().unwrap_or_default();
    let arguments = command.get_arguments().filter(|it| !it.is_hide_set());
    let commands = command.get_subcommands().filter(|it| !it.is_hide_set());
    clap::Command::new(command.get_name().to_string())
        .about(about)
        .visible_aliases(
            command
                .get_visible_aliases()
                .map(str::to_string)
                .collect::<Vec<_>>(),
        )
        .args(arguments.cloned())
        .subcommands(commands.map(visible))
}

#[cfg(all(test, feature = "launcher"))]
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
        names_of(Feature::Launcher, text) || names_of(Feature::Social, text)
    }

    fn names_of(feature: Feature, text: &str) -> bool {
        feature.commands().iter().any(|name| {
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
            "friend",
            "modpack --help",
            "modpack serve",
        ] {
            let text = answer(&new, words).unwrap();
            assert!(!names_them(&text), "{words}: {text}");
        }
        let text = answer(&new, "notifications --help").unwrap();
        assert!(!text.to_lowercase().contains("friend"), "{text}");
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
            "friends --help",
            "help friends",
            "modpack server --help",
            "help modpack server",
        ] {
            let refusal = answer(&told_no, words).unwrap_err().to_string();
            assert!(
                refusal.contains("isn't available to you yet"),
                "{words}: {refusal}"
            );
        }
        let typo = answer(&told_no, "modpac").unwrap();
        assert!(typo.contains("'modpack'"), "{typo}");
    }

    #[test]
    fn shown_the_help_has_them() {
        let dir = tempfile::tempdir().unwrap();
        told(dir.path(), &["launcher"]);
        let help = answer(dir.path(), "--help").unwrap();
        assert!(names_of(Feature::Launcher, &help), "{help}");
        assert!(!names_of(Feature::Social, &help), "{help}");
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

    #[test]
    fn turned_off_the_commands_say_how_to_turn_them_on() {
        let dir = tempfile::tempdir().unwrap();
        told(dir.path(), &["launcher"]);
        let config = dir.path().join("config.json");
        let text = std::fs::read_to_string(&config).unwrap();
        let mut values: serde_json::Value = serde_json::from_str(&text).unwrap();
        values["launcher"] = false.into();
        std::fs::write(&config, values.to_string()).unwrap();
        assert!(!names_them(&answer(dir.path(), "--help").unwrap()));
        for words in ["instance --help", "world", "modpack server --help"] {
            let refusal = answer(dir.path(), words).unwrap_err().to_string();
            assert!(refusal.contains("settings set launcher true"), "{refusal}");
        }
    }

    #[test]
    fn friends_have_a_feature_of_their_own() {
        let dir = tempfile::tempdir().unwrap();
        told(dir.path(), &["social"]);
        let help = answer(dir.path(), "--help").unwrap();
        assert!(names_of(Feature::Social, &help), "{help}");
        assert!(!names_of(Feature::Launcher, &help), "{help}");
        let help = answer(dir.path(), "friends --help").unwrap();
        assert!(help.contains("quadrantmc friends"), "{help}");
        assert!(answer(dir.path(), "instance --help").is_err());
        assert!(!names_them(&answer(dir.path(), "instanc").unwrap()));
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
            assert!(
                refusal.contains("isn't available to you yet"),
                "{words}: {refusal}"
            );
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
                crate::Command::Friends(crate::friends::FriendsCommand::List),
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
            let refusal = dispatch(command, &hidden).await.err().unwrap().to_string();
            assert!(refusal.contains("isn't available to you yet"), "{refusal}");
        }
        let shown = Ctx::in_dir(dir.path());
        let [_, list, ..] = commands();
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

    #[test]
    fn completions_have_no_command_that_is_hidden() {
        let dir = tempfile::tempdir().unwrap();
        let script = |features: &[&str]| {
            let ctx = Ctx::showing(features, dir.path());
            let script = completions(Shell::Bash, &ctx.host).unwrap();
            script.rendered(false).unwrap().unwrap()
        };
        let hidden = script(&[]);
        assert!(hidden.contains("modpack"));
        for name in [
            "instance",
            "minecraft",
            "export-server",
            "without-server",
            "friends",
        ] {
            assert!(!hidden.contains(name), "{name}");
        }
        assert!(script(&["launcher"]).contains("instance"));
    }
}
