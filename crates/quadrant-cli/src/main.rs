mod account;
mod args;
mod config;
mod content;
mod deeplink;
mod i18n;
#[cfg(feature = "launcher")]
mod instance;
#[cfg(target_os = "linux")]
mod krunner;
#[cfg(feature = "launcher")]
mod minecraft;
mod misc;
mod modpack;
mod mods;
mod notifications;
mod output;
mod prism;
mod settings;
mod sync;
mod uploads;

use std::{path::PathBuf, process::ExitCode};

use anyhow::{Context, Result, anyhow, bail};
use clap::{ArgAction, Args, Parser, Subcommand};
use quadrant_host::{QuadrantHost, QuadrantHostOptions};

use crate::output::{Output, Report};

/// The desktop app's identifier, whose data folder the CLI shares.
const APP_IDENTIFIER: &str = "dev.mrquantumoff.mcmodpackmanager";

#[derive(Debug, Parser)]
#[command(
    name = "quadrantmc",
    version,
    about = "Manage Minecraft mods and modpacks with Quadrant",
    after_help = "Shares settings, modpacks and the Quadrant ID login with the desktop app.\n\n\
                  Not an official Minecraft product. Not approved by or associated with Mojang or \
                  Microsoft."
)]
struct Cli {
    #[command(flatten)]
    global: GlobalArgs,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Args)]
#[command(next_help_heading = "Global options")]
struct GlobalArgs {
    /// Print the result as JSON on stdout.
    #[arg(long, global = true)]
    json: bool,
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
    #[command(subcommand)]
    Modpack(modpack::ModpackCommand),
    /// Search, inspect, install and update mods and packs.
    #[command(name = "mod", subcommand)]
    Mod(mods::ModCommand),
    /// Manage installed resource packs and shader packs.
    #[command(subcommand)]
    Content(content::ContentCommand),
    /// Link modpacks to Prism Launcher instances.
    #[command(subcommand)]
    Prism(prism::PrismCommand),
    /// Sign in to Quadrant ID and show the account.
    #[command(subcommand)]
    Account(account::AccountCommand),
    /// Show or disconnect the Minecraft account of your Quadrant ID.
    #[cfg(feature = "launcher")]
    #[command(subcommand)]
    Minecraft(minecraft::MinecraftCommand),
    /// Create, install and play Minecraft instances.
    #[cfg(feature = "launcher")]
    #[command(subcommand)]
    Instance(instance::InstanceCommand),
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
    /// Act on a mod, modpack or sign-in link like the desktop app does.
    Open(deeplink::OpenArgs),
    /// List the Minecraft release versions mods can target.
    Versions,
    /// Show the Quadrant news feed.
    News,
    /// Inspect or send usage telemetry.
    #[command(subcommand)]
    Telemetry(misc::TelemetryCommand),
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
impl Ctx {
    /// A build without credentials and with no provider to ask, so no test
    /// reaches an account or a site.
    pub fn in_dir(dir: &std::path::Path) -> Self {
        let mut options = QuadrantHostOptions::new(dir.join("data"), "", "", "");
        options.mc_folder = Some(dir.join("mc"));
        let host = QuadrantHost::new(options).unwrap();
        for provider in ["modrinth", "curseforge"] {
            host.set_config_value(provider, false.into()).unwrap();
        }
        let out = Output {
            json: false,
            quiet: true,
        };
        Self { host, out }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    quiet_backend_logs(cli.global.verbose);
    let result = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("failed to start the async runtime")
        .and_then(|runtime| runtime.block_on(run(cli)));
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {}", output::plain(&i18n::describe(error)));
            ExitCode::FAILURE
        }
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
    let GlobalArgs {
        json,
        quiet,
        data_dir,
        api_url,
        keyring_service,
        ..
    } = cli.global;
    let out = Output { json, quiet };
    let ctx = Ctx {
        host: build_host(data_dir, api_url, keyring_service)?,
        out,
    };
    let report = dispatch(cli.command, &ctx).await?;
    out.print(report)
}

async fn dispatch(command: Command, ctx: &Ctx) -> Result<Report> {
    match command {
        Command::Modpack(command) => modpack::run(command, ctx).await,
        Command::Mod(command) => mods::run(command, ctx).await,
        Command::Content(command) => content::run(command, ctx).await,
        Command::Prism(command) => prism::run(command, ctx).await,
        Command::Account(command) => account::run(command, ctx).await,
        #[cfg(feature = "launcher")]
        Command::Minecraft(command) => minecraft::run(command, ctx).await,
        #[cfg(feature = "launcher")]
        Command::Instance(command) => instance::run(command, ctx).await,
        Command::Notifications(command) => notifications::run(command, ctx).await,
        Command::Sync(command) => sync::run(command, ctx).await,
        Command::Uploads(command) => uploads::run(command, ctx).await,
        Command::Settings(command) => settings::run(command, ctx).await,
        Command::Open(link) => deeplink::open(link, ctx).await,
        Command::Versions => misc::versions().await,
        Command::News => misc::news().await,
        Command::Telemetry(command) => misc::telemetry(command, ctx).await,
        #[cfg(target_os = "linux")]
        Command::KRunner(args) => krunner::serve(args, ctx).await,
    }
}

fn build_host(
    data_dir: Option<PathBuf>,
    api_url: Option<String>,
    keyring_service: Option<String>,
) -> Result<QuadrantHost> {
    let data_dir = match data_dir {
        Some(data_dir) => data_dir,
        None => dirs::data_dir()
            .ok_or_else(|| anyhow!("no data folder on this system; pass --data-dir"))?
            .join(APP_IDENTIFIER),
    };
    let mut options = QuadrantHostOptions::new(
        data_dir,
        option_env!("QUADRANT_OAUTH2_CLIENT_ID").unwrap_or_default(),
        option_env!("QUADRANT_OAUTH2_CLIENT_SECRET").unwrap_or_default(),
        option_env!("QUADRANT_API_KEY").unwrap_or_default(),
    );
    options.api_base_url = api_url;
    if let Some(keyring_service) = keyring_service {
        options.keyring_service_name = keyring_service;
    }
    QuadrantHost::new(options)
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory as _;

    use super::*;

    #[test]
    fn only_the_launcher_has_its_commands() {
        let command = Cli::command();
        for name in ["minecraft", "instance"] {
            let offered = command.find_subcommand(name).is_some();
            assert_eq!(offered, cfg!(feature = "launcher"), "{name}");
        }
        command.debug_assert();
    }
}
