mod account;
mod args;
mod batch;
mod changelog;
mod compare;
mod config;
mod content;
#[cfg(feature = "launcher")]
mod datapack;
mod deeplink;
mod deleted;
mod favorites;
mod friends;
mod hidden;
mod i18n;
#[cfg(feature = "launcher")]
mod instance;
#[cfg(target_os = "linux")]
mod krunner;
mod look;
mod loose;
mod mcp;
#[cfg(feature = "launcher")]
mod minecraft;
mod misc;
mod modpack;
mod mods;
mod notes;
mod notifications;
mod output;
mod pack_files;
mod pack_history;
mod pack_mods;
mod pack_moves;
mod pack_server;
mod prism;
mod proxy;
#[cfg(feature = "launcher")]
mod screenshot;
#[cfg(feature = "launcher")]
mod server;
#[cfg(feature = "launcher")]
mod server_pack;
mod settings;
mod sync;
mod updates;
mod uploads;
#[cfg(feature = "launcher")]
mod world;

use std::{path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, anyhow, bail};
use clap::{ArgAction, Args, Parser, Subcommand};
use quadrant_core::error::ErrorCode;
use quadrant_host::{DISCORD_APPLICATION_ID, QuadrantHost, QuadrantHostOptions};
use serde_json::json;

use crate::{
    hidden::Feature,
    look::{ColorChoice, Paint},
    output::{Output, Report},
};

/// The desktop app's identifier, whose data folder the CLI shares.
const APP_IDENTIFIER: &str = "dev.mrquantumoff.mcmodpackmanager";

#[derive(Debug, Parser)]
#[command(
    name = "quadrantmc",
    version,
    about = "Manage Minecraft mods and modpacks with Quadrant",
    styles = look::HELP,
    max_term_width = 100,
    after_help = "Examples:\n  \
                  quadrantmc modpack list\n  \
                  quadrantmc mod search sodium --modpack \"My pack\"\n  \
                  quadrantmc mod install sodium --source modrinth --modpack \"My pack\" --with-deps\n  \
                  quadrantmc modpack updates \"My pack\" --apply\n  \
                  quadrantmc --json modpack list | jq -r '.[].name'\n\n\
                  In a pipe, tables have a tab between their columns and no headings.\n\n\
                  Shares settings, modpacks and the Quadrant ID login with the desktop app.\n\n\
                  Not an official Minecraft product. Not approved by or associated with Mojang or \
                  Microsoft."
)]
struct Cli {
    #[command(flatten)]
    global: GlobalArgs,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Clone, Args)]
#[command(next_help_heading = "Global options")]
struct GlobalArgs {
    /// Print the result as JSON on stdout, and a failure as JSON on stderr.
    #[arg(long, global = true)]
    json: bool,
    /// When to use colors.
    #[arg(long, global = true, value_name = "WHEN", default_value = "auto")]
    color: ColorChoice,
    /// Hide progress and notes on stderr; warnings still show.
    #[arg(long, short, global = true)]
    quiet: bool,
    /// Show backend logs on stderr; repeat for more detail.
    #[arg(long, short, global = true, action = ArgAction::Count)]
    verbose: u8,
    /// Quadrant data folder [default: the desktop app's]
    #[arg(long, global = true, value_name = "DIR")]
    data_dir: Option<PathBuf>,
    /// Quadrant API base URL.
    #[arg(long, global = true, env = "QUADRANT_API_BASE_URL", value_name = "URL")]
    api_url: Option<String>,
    /// OS keyring service the Quadrant ID login is kept under [default: the
    /// desktop app's]
    #[arg(
        long,
        global = true,
        env = "QUADRANT_KEYRING_SERVICE",
        value_name = "NAME"
    )]
    keyring_service: Option<String>,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Create, apply, export and update modpacks.
    #[command(subcommand, visible_alias = "pack")]
    Modpack(modpack::ModpackCommand),
    /// Search, inspect, install and update mods and packs.
    #[command(name = "mod", subcommand, visible_alias = "mods")]
    Mod(mods::ModCommand),
    /// Manage installed resource packs and shader packs.
    #[command(subcommand)]
    Content(content::ContentCommand),
    /// Link modpacks to Prism Launcher instances.
    #[command(subcommand)]
    Prism(prism::PrismCommand),
    /// List what was deleted lately, and put it back.
    #[command(subcommand)]
    Deleted(deleted::DeletedCommand),
    /// Sign in to Quadrant ID and show the account.
    #[command(subcommand)]
    Account(account::AccountCommand),
    /// Manage the Minecraft accounts of your Quadrant ID, and their skins.
    #[cfg(feature = "launcher")]
    #[command(subcommand, hide = true)]
    Minecraft(minecraft::MinecraftCommand),
    /// Create, install and play Minecraft instances.
    #[cfg(feature = "launcher")]
    #[command(subcommand, hide = true)]
    Instance(instance::InstanceCommand),
    /// List, copy, back up and import the worlds of an instance.
    #[cfg(feature = "launcher")]
    #[command(subcommand, hide = true)]
    World(world::WorldCommand),
    /// Manage the servers of an instance.
    #[cfg(feature = "launcher")]
    #[command(subcommand, hide = true)]
    Server(server::ServerCommand),
    /// List and delete the screenshots of an instance.
    #[cfg(feature = "launcher")]
    #[command(subcommand, hide = true)]
    Screenshot(screenshot::ScreenshotCommand),
    /// Manage the data packs of a world.
    #[cfg(feature = "launcher")]
    #[command(name = "datapack", subcommand, hide = true)]
    DataPack(datapack::DataPackCommand),
    /// Ask, accept and block friends of your Quadrant ID.
    #[command(subcommand, hide = true)]
    Friends(friends::FriendsCommand),
    /// Read and answer Quadrant ID notifications.
    #[command(subcommand)]
    Notifications(notifications::NotificationsCommand),
    /// Back modpacks up to Quadrant Sync and collaborate on them.
    #[command(subcommand)]
    Sync(sync::SyncCommand),
    /// Upload mods no provider publishes and manage your uploads.
    #[command(subcommand)]
    Uploads(uploads::UploadsCommand),
    /// Read and change Quadrant settings.
    #[command(subcommand)]
    Settings(settings::SettingsCommand),
    /// Choose the proxy that Quadrant's connections go through.
    #[command(subcommand)]
    Proxy(proxy::ProxyCommand),
    /// Act on a mod, modpack or sign-in link like the desktop app does.
    Open(deeplink::OpenArgs),
    /// List the Minecraft release versions mods can target.
    Versions,
    /// Show the Quadrant news feed.
    News,
    /// Inspect or send usage telemetry.
    #[command(subcommand)]
    Telemetry(misc::TelemetryCommand),
    /// Let AI assistants such as Claude Code, Codex and opencode use Quadrant.
    #[command(subcommand)]
    Mcp(mcp::McpCommand),
    /// Print a script that completes commands with Tab in your shell.
    Completions { shell: clap_complete::Shell },
    /// Answer KDE's KRunner over D-Bus, which starts this itself.
    #[cfg(target_os = "linux")]
    #[command(name = "krunner", hide = true)]
    KRunner(krunner::KRunnerArgs),
}

/// Why a Quadrant ID command can't run.
const NO_ACCOUNT: &str = "this build has no Quadrant ID credentials; rebuild with \
     QUADRANT_OAUTH2_CLIENT_ID and QUADRANT_OAUTH2_CLIENT_SECRET set";

/// What every command handler gets: the host and where its output goes.
pub struct Ctx {
    pub host: QuadrantHost,
    pub out: Output,
}

impl Ctx {
    /// Quadrant ID commands need the OAuth client baked in at build time.
    pub fn require_account_build(&self) -> Result<()> {
        let options = self.host.options();
        if options.oauth_client_id.is_empty() || options.oauth_client_secret.is_empty() {
            bail!("{NO_ACCOUNT}");
        }
        Ok(())
    }

    /// Quadrant Share and telemetry need the API key baked in at build time.
    pub fn require_api_key(&self) -> Result<()> {
        if self.host.options().quadrant_api_key.is_empty() {
            bail!("this build has no Quadrant API key; rebuild with QUADRANT_API_KEY set");
        }
        Ok(())
    }
}

#[cfg(test)]
const NO_API: &str = "http://127.0.0.1:9";

#[cfg(test)]
impl Ctx {
    /// A build without credentials and with no provider to ask. Its keyring is
    /// empty and nothing listens at its API's address, so no test reaches an
    /// account or a site.
    pub fn in_dir(dir: &std::path::Path) -> Self {
        Self::showing(&["launcher"], dir)
    }

    pub fn showing(features: &[&str], dir: &std::path::Path) -> Self {
        quadrant_host::test_support::use_memory_keyring();
        let mut options = QuadrantHostOptions::new(dir.join("data"), "", "", "");
        options.api_base_url = Some(NO_API.to_string());
        options.mc_folder = Some(dir.join("mc"));
        options.features = features.iter().map(ToString::to_string).collect();
        let host = QuadrantHost::new(options).unwrap();
        for provider in ["modrinth", "curseforge"] {
            host.set_config_value(provider, false.into()).unwrap();
        }
        let out = Output {
            quiet: true,
            ..Output::default()
        };
        Self { host, out }
    }
}

fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return without_a_command(error),
    };
    let json = cli.global.json;
    look::choose(cli.global.color);
    quiet_backend_logs(cli.global.verbose);
    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to start the async runtime")
        .and_then(|runtime| runtime.block_on(run(cli)));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(error, json),
    }
}

fn fail(error: anyhow::Error, json: bool) -> ExitCode {
    let code = match error.is::<modpack::NoModpack>() {
        true => Some(modpack::NoModpack::CODE),
        false => ErrorCode::classify(&error),
    };
    let code = code.map(ErrorCode::key);
    let message = i18n::describe(error);
    if json {
        let message = look::render(&message, false);
        eprintln!(
            "{}",
            json!({ "error": { "message": message, "code": code } })
        );
    } else {
        let text = format!("{} {message}", Paint::Bad.on("Error:"));
        eprintln!("{}", output::for_stderr(&text));
    }
    ExitCode::FAILURE
}

/// Prints the help, or what is wrong with the arguments.
fn without_a_command(error: clap::Error) -> ExitCode {
    quiet_backend_logs(0);
    match hidden::explain(error, &std::env::args_os().collect::<Vec<_>>()) {
        Ok(error) => error.exit(),
        Err(error) => fail(error, false),
    }
}

/// The host logs at info level to stderr, which would bury command output;
/// `RUST_LOG` still wins when set.
fn quiet_backend_logs(verbose: u8) {
    if std::env::var_os("RUST_LOG").is_some() {
        return;
    }
    let level = match verbose {
        0 => "error",
        1 => "warn",
        2 => "info",
        _ => "debug",
    };
    // Runs before the async runtime starts any threads.
    unsafe { std::env::set_var("RUST_LOG", level) };
}

async fn run(cli: Cli) -> Result<()> {
    let out = Output {
        json: cli.global.json,
        quiet: cli.global.quiet,
        remarks: None,
    };
    // It makes its own hosts.
    let command = match cli.command {
        Command::Mcp(command) => {
            let report = mcp::run(command, cli.global, &out).await?;
            return out.print(report);
        }
        command => command,
    };
    let GlobalArgs {
        data_dir,
        api_url,
        keyring_service,
        ..
    } = cli.global;
    let ctx = Ctx {
        host: QuadrantHost::new(host_options(data_dir, api_url, keyring_service)?)?,
        out,
    };
    let report = dispatch(command, &ctx).await?;
    ctx.out.print(report)?;
    // It may have changed a favorite or a note.
    ctx.host.sync_changed_library().await;
    Ok(())
}

async fn dispatch(command: Command, ctx: &Ctx) -> Result<Report> {
    match command {
        Command::Modpack(command) => modpack::run(command, ctx).await,
        Command::Mod(command) => mods::run(command, ctx).await,
        Command::Content(command) => content::run(command, ctx).await,
        Command::Prism(command) => prism::run(command, ctx).await,
        Command::Deleted(command) => deleted::run(command, ctx).await,
        Command::Account(command) => account::run(command, ctx).await,
        #[cfg(feature = "launcher")]
        Command::Minecraft(command) => {
            Feature::Launcher.require(&ctx.host).await?;
            minecraft::run(command, ctx).await
        }
        #[cfg(feature = "launcher")]
        Command::Instance(command) => {
            Feature::Launcher.require(&ctx.host).await?;
            instance::run(command, ctx).await
        }
        #[cfg(feature = "launcher")]
        Command::World(command) => {
            Feature::Launcher.require(&ctx.host).await?;
            world::run(command, ctx).await
        }
        #[cfg(feature = "launcher")]
        Command::Server(command) => {
            Feature::Launcher.require(&ctx.host).await?;
            server::run(command, ctx).await
        }
        #[cfg(feature = "launcher")]
        Command::Screenshot(command) => {
            Feature::Launcher.require(&ctx.host).await?;
            screenshot::run(command, ctx).await
        }
        #[cfg(feature = "launcher")]
        Command::DataPack(command) => {
            Feature::Launcher.require(&ctx.host).await?;
            datapack::run(command, ctx).await
        }
        Command::Friends(command) => {
            Feature::Social.require(&ctx.host).await?;
            friends::run(command, ctx).await
        }
        Command::Notifications(command) => notifications::run(command, ctx).await,
        Command::Sync(command) => sync::run(command, ctx).await,
        Command::Uploads(command) => uploads::run(command, ctx).await,
        Command::Settings(command) => settings::run(command, ctx).await,
        Command::Proxy(command) => proxy::run(command, ctx),
        Command::Open(link) => deeplink::open(link, ctx).await,
        Command::Versions => misc::versions().await,
        Command::News => misc::news().await,
        Command::Telemetry(command) => misc::telemetry(command, ctx).await,
        Command::Mcp(_) => bail!("this can't run inside another command"),
        Command::Completions { shell } => hidden::completions(shell, &ctx.host),
        #[cfg(target_os = "linux")]
        Command::KRunner(args) => krunner::serve(args, ctx).await,
    }
}

fn data_folder(chosen: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(chosen) = chosen {
        return Ok(chosen);
    }
    let data = dirs::data_dir();
    let data = data.ok_or_else(|| anyhow!("no data folder on this system; pass --data-dir"))?;
    Ok(data.join(APP_IDENTIFIER))
}

fn host_options(
    data_dir: Option<PathBuf>,
    api_url: Option<String>,
    keyring_service: Option<String>,
) -> Result<QuadrantHostOptions> {
    let mut options = QuadrantHostOptions::new(
        data_folder(data_dir)?,
        option_env!("QUADRANT_OAUTH2_CLIENT_ID").unwrap_or_default(),
        option_env!("QUADRANT_OAUTH2_CLIENT_SECRET").unwrap_or_default(),
        option_env!("QUADRANT_API_KEY").unwrap_or_default(),
    );
    options.discord_application_id = Some(DISCORD_APPLICATION_ID.to_string());
    options.api_base_url = api_url;
    if let Some(keyring_service) = keyring_service {
        options.keyring_service_name = keyring_service;
    }
    Ok(options)
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;

    #[test]
    fn a_build_without_the_launcher_has_no_command_for_it() {
        let command = Cli::command();
        for name in [
            "minecraft",
            "instance",
            "world",
            "server",
            "screenshot",
            "datapack",
        ] {
            let is_there = command.find_subcommand(name).is_some();
            assert_eq!(is_there, cfg!(feature = "launcher"), "{name}");
        }
        command.debug_assert();
    }
}
