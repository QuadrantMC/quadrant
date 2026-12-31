//! The command line, and what kind of run it asks for.

use std::{
    ffi::{OsStr, OsString},
    path::PathBuf,
};

use anyhow::{Result, anyhow, bail};
use quadrant_host::single_instance::Message;

#[cfg(feature = "perf")]
use crate::harness::perf;

#[derive(Debug, Default, PartialEq)]
pub struct Args {
    pub data_dir: Option<PathBuf>,
    pub mc_folder: Option<PathBuf>,
    /// `--api-url`: another Quadrant API, such as a local one.
    pub api_url: Option<String>,
    pub mode: Mode,
    /// `--noupdater`: the package manager (AUR, Flatpak) owns updates.
    pub no_updater: bool,
    /// `--debug` or `--log`: a console on Windows, and verbose logs.
    pub debug: bool,
    /// `--autostart`, as the login item launches it: start in the tray.
    pub autostart: bool,
    /// `QUADRANT_NATIVE_BACKGROUND`, debug builds only: the window opens
    /// without taking focus and stays out of the user's tray, for test runs
    /// that need a real window (the update end-to-end test drives it through
    /// UI Automation) but must not take over the user's keyboard.
    pub background: bool,
    /// `--play`: the id of an instance to play, as its shortcut has it.
    pub play: Option<String>,
    /// `--modpack`, with `--play`: the modpack to play with that instance.
    pub modpack: Option<String>,
    /// Links to open: every argument that isn't a flag.
    pub urls: Vec<String>,
}

/// Who drives the window.
#[derive(Debug, Default, PartialEq)]
pub enum Mode {
    /// The user.
    #[default]
    Interactive,
    /// Screenshot mode, rendering into this folder (feature `screenshot`).
    Screenshot(PathBuf),
    /// Perf mode (feature `perf`).
    #[cfg(feature = "perf")]
    Perf(perf::Plan),
}

impl Args {
    /// Flags win over the environment, which wins over the defaults.
    pub fn parse(
        args: impl IntoIterator<Item = OsString>,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self> {
        let mut data_dir = env("QUADRANT_GPUI_DATA_DIR");
        let mut mc_folder = env("QUADRANT_GPUI_MC_FOLDER");
        let mut screenshot = None;
        let mut api_url = None;
        let [mut play, mut modpack] = [None, None];
        let [mut perf, mut perf_out, mut perf_runs, mut perf_placement] = [None, None, None, None];
        let mut perf_rate = None;
        let [mut no_updater, mut debug, mut autostart] = [false; 3];
        let mut urls = Vec::new();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == "--noupdater" {
                no_updater = true;
                continue;
            }
            if arg == "--autostart" {
                autostart = true;
                continue;
            }
            if !arg.to_string_lossy().starts_with('-') {
                urls.push(arg.to_string_lossy().into_owned());
                continue;
            }
            if is_debug_flag(&arg) {
                debug = true;
                continue;
            }
            // macOS LaunchServices occasionally passes `-psn_*` or
            // `-NSDocumentRevisionsDebugMode YES` on launch.
            if let Some(flag) = arg.to_str() {
                if flag.starts_with("-psn_") {
                    continue;
                }
                if flag == "-NSDocumentRevisionsDebugMode" {
                    let _ = args.next();
                    continue;
                }
            }
            let slot = match arg.to_str() {
                Some("--data-dir") => &mut data_dir,
                Some("--mc-folder") => &mut mc_folder,
                Some("--api-url") => &mut api_url,
                Some("--play") if cfg!(feature = "launcher") => &mut play,
                Some("--modpack") if cfg!(feature = "launcher") => &mut modpack,
                Some("--screenshot") if cfg!(feature = "screenshot") => &mut screenshot,
                Some("--perf") if cfg!(feature = "perf") => &mut perf,
                Some("--perf-out") if cfg!(feature = "perf") => &mut perf_out,
                Some("--perf-runs") if cfg!(feature = "perf") => &mut perf_runs,
                Some("--perf-placement") if cfg!(feature = "perf") => &mut perf_placement,
                Some("--perf-rate") if cfg!(feature = "perf") => &mut perf_rate,
                _ => bail!("unknown argument {}", arg.to_string_lossy()),
            };
            let value = args
                .next()
                .ok_or_else(|| anyhow!("{} needs a value", arg.to_string_lossy()))?;
            *slot = Some(value);
        }
        let parsed = Self {
            data_dir: data_dir.map(PathBuf::from),
            mc_folder: mc_folder.map(PathBuf::from),
            api_url: api_url.map(|url| url.to_string_lossy().into_owned()),
            mode: match (screenshot, perf) {
                (None, None) => Mode::Interactive,
                (Some(dir), None) => Mode::Screenshot(dir.into()),
                #[cfg(feature = "perf")]
                (None, Some(scenario)) => Mode::Perf(perf::Plan::parse(
                    &scenario.to_string_lossy(),
                    perf_out.map(PathBuf::from),
                    perf_runs.as_deref().and_then(|runs| runs.to_str()),
                    perf_placement
                        .as_deref()
                        .and_then(|placement| placement.to_str()),
                    perf_rate.as_deref().and_then(|rate| rate.to_str()),
                )?),
                _ => bail!("--screenshot and --perf can't run together"),
            },
            no_updater,
            debug,
            autostart,
            background: cfg!(debug_assertions) && env("QUADRANT_NATIVE_BACKGROUND").is_some(),
            play: play.map(|id| id.to_string_lossy().into_owned()),
            modpack: modpack.map(|name| name.to_string_lossy().into_owned()),
            urls,
        };
        #[cfg(not(feature = "perf"))]
        let _ = (perf_out, perf_runs, perf_placement, perf_rate);
        // Whoever sends a link must not have a game started with it.
        if parsed.play.is_some() && !parsed.urls.is_empty() {
            bail!("--play takes no links");
        }
        if parsed.modpack.is_some() && parsed.play.is_none() {
            bail!("--modpack needs --play");
        }
        // Perf mode measures on fixtures and must never touch real data.
        #[cfg(feature = "perf")]
        if matches!(parsed.mode, Mode::Perf(_))
            && (parsed.data_dir.is_none() || parsed.mc_folder.is_none())
        {
            bail!("--perf needs --data-dir and --mc-folder, pointing at a sandbox");
        }
        // Screenshot mode turns Prism Launcher support on and registers a mod in
        // a pack, which on the default folders would change the user's
        // settings (and their sync) and a real pack.
        if matches!(parsed.mode, Mode::Screenshot(_))
            && (parsed.data_dir.is_none() || parsed.mc_folder.is_none())
        {
            bail!("--screenshot needs --data-dir and --mc-folder, pointing at a sandbox");
        }
        // The host saves the Minecraft folder as the data folder's `mcFolder`
        // setting, so without a data folder of its own it would rewrite the
        // user's real one.
        if parsed.mc_folder.is_some() && parsed.data_dir.is_none() {
            bail!(
                "--mc-folder (or QUADRANT_GPUI_MC_FOLDER) needs --data-dir (or QUADRANT_GPUI_DATA_DIR) too, or it would change your own Quadrant's Minecraft folder setting"
            );
        }
        Ok(parsed)
    }

    /// What this launch asks of the app that already runs, or of itself.
    pub fn message(&self) -> Message {
        match &self.play {
            Some(id) => Message::Play {
                play: id.clone(),
                modpack: self.modpack.clone(),
            },
            None => Message::Links(self.urls.clone()),
        }
    }

    /// Whether the user drives the window. Screenshot and perf runs drive it
    /// themselves: they never sign in, sync, share, update or take another
    /// launch's links.
    pub fn interactive(&self) -> bool {
        self.mode == Mode::Interactive
    }

    /// Whether the run is the user's own, on their data rather than a
    /// `--data-dir` sandbox's. Only such a run may touch what every data
    /// folder shares: the login item, the mod cache and the usage report.
    pub fn is_real(&self) -> bool {
        self.interactive() && self.data_dir.is_none()
    }

    /// The folders as absolute paths, so the keyring entry, the host's saved
    /// `mcFolder` and the login item (which records absolute paths) all name
    /// the same folders whatever the working directory.
    pub fn absolute(mut self) -> Result<Self> {
        self.data_dir = self.data_dir.map(std::path::absolute).transpose()?;
        self.mc_folder = self.mc_folder.map(std::path::absolute).transpose()?;
        Ok(self)
    }

    /// The arguments every process this app starts of itself gets.
    pub fn relaunch(&self, why: Relaunch) -> Vec<OsString> {
        // Without `..`, so a new flag doesn't compile until it is decided on.
        let Self {
            data_dir,
            mc_folder,
            api_url,
            mode: _,
            no_updater,
            debug,
            autostart: _,
            background: _,
            play: _,
            modpack: _,
            urls: _,
        } = self;
        let mut args = Vec::new();
        for (flag, folder) in [("--data-dir", data_dir), ("--mc-folder", mc_folder)] {
            if let Some(folder) = folder {
                args.extend([flag.into(), folder.into()]);
            }
        }
        match why {
            Relaunch::Replace => {
                if let Some(api_url) = api_url {
                    args.extend(["--api-url".into(), api_url.into()]);
                }
                if *no_updater {
                    args.push("--noupdater".into());
                }
                if *debug {
                    args.push("--debug".into());
                }
            }
            Relaunch::Login => args.push("--autostart".into()),
        }
        args
    }
}

/// Why this app starts a process of itself.
#[derive(Clone, Copy)]
pub enum Relaunch {
    /// A crash or an update: the new process takes over from this one, whose
    /// user has the window open and has seen the links it was started with.
    Replace,
    /// The login item, which starts the app in the tray.
    Login,
}

pub fn is_debug_flag(arg: &OsStr) -> bool {
    arg == "--debug" || arg == "--log"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn flags_override_the_environment() {
        let env = |key: &str| (key == "QUADRANT_GPUI_DATA_DIR").then(|| OsString::from("env-data"));
        let parsed =
            Args::parse(args(&["--data-dir", "flag-data", "--mc-folder", "mc"]), env).unwrap();
        assert_eq!(
            parsed,
            Args {
                data_dir: Some("flag-data".into()),
                mc_folder: Some("mc".into()),
                api_url: None,
                mode: Mode::Interactive,
                no_updater: false,
                debug: false,
                autostart: false,
                background: false,
                play: None,
                modpack: None,
                urls: Vec::new(),
            }
        );
    }

    #[test]
    fn links_are_the_arguments_that_arent_flags() {
        let parsed = Args::parse(
            args(&[
                "--autostart",
                "modrinth://mod/sodium",
                "--data-dir",
                "data",
                "quadrantnext://modpack?code=1234567",
            ]),
            |_| None,
        )
        .unwrap();
        assert!(parsed.autostart);
        assert_eq!(parsed.data_dir, Some("data".into()));
        assert_eq!(
            parsed.urls,
            [
                "modrinth://mod/sodium",
                "quadrantnext://modpack?code=1234567"
            ]
        );
        assert!(!Args::parse(args(&[]), |_| None).unwrap().autostart);
    }

    #[test]
    fn api_url_points_the_host_at_another_api() {
        let parsed = Args::parse(args(&["--api-url", "http://localhost:8080"]), |_| None).unwrap();
        assert_eq!(parsed.api_url.as_deref(), Some("http://localhost:8080"));
        assert!(Args::parse(args(&["--api-url"]), |_| None).is_err());
    }

    #[test]
    fn environment_fills_missing_flags() {
        let env = |key: &str| (key == "QUADRANT_GPUI_MC_FOLDER").then(|| OsString::from("env-mc"));
        let parsed = Args::parse(args(&["--data-dir", "data"]), env).unwrap();
        assert_eq!(parsed.mc_folder, Some("env-mc".into()));
        assert_eq!(parsed.data_dir, Some("data".into()));
    }

    #[test]
    fn a_minecraft_folder_needs_its_own_data_folder() {
        assert!(Args::parse(args(&["--mc-folder", "mc"]), |_| None).is_err());
        let env_mc = |key: &str| (key == "QUADRANT_GPUI_MC_FOLDER").then(|| OsString::from("mc"));
        assert!(Args::parse(args(&[]), env_mc).is_err());
        let env_data =
            |key: &str| (key == "QUADRANT_GPUI_DATA_DIR").then(|| OsString::from("data"));
        assert!(Args::parse(args(&["--mc-folder", "mc"]), env_data).is_ok());
        assert_eq!(Args::parse(args(&[]), |_| None).unwrap(), Args::default());
    }

    #[test]
    fn macos_launch_services_flags_are_ignored() {
        let parsed = Args::parse(
            args(&[
                "-psn_0_123456",
                "-NSDocumentRevisionsDebugMode",
                "YES",
                "quadrantnext://modpack?code=1234567",
            ]),
            |_| None,
        )
        .unwrap();
        assert_eq!(parsed.urls, ["quadrantnext://modpack?code=1234567"]);
    }

    #[cfg(feature = "perf")]
    #[test]
    fn perf_runs_need_a_sandbox() {
        let perf = |extra: &[&str]| {
            let mut list = vec!["--perf", "idle", "--perf-out", "out"];
            list.extend(extra);
            Args::parse(args(&list), |_| None)
        };
        assert!(perf(&[]).is_err());
        assert!(perf(&["--data-dir", "data"]).is_err());
        let parsed = perf(&["--data-dir", "data", "--mc-folder", "mc"]).unwrap();
        assert!(!parsed.interactive());
        assert!(perf(&["--data-dir", "d", "--mc-folder", "m", "--perf-runs", "0"]).is_err());
        assert!(perf(&["--data-dir", "d", "--mc-folder", "m", "--perf", "nope"]).is_err());
        assert!(perf(&["--data-dir", "d", "--mc-folder", "m", "--perf-rate", "0"]).is_err());
        assert!(perf(&["--data-dir", "d", "--mc-folder", "m", "--perf-rate", "144"]).is_ok());
        let all = Args::parse(
            args(&[
                "--perf",
                "all",
                "--perf-out",
                "o",
                "--data-dir",
                "d",
                "--mc-folder",
                "m",
            ]),
            |_| None,
        )
        .unwrap();
        let Mode::Perf(plan) = all.mode else {
            panic!("not perf mode");
        };
        assert_eq!(plan.scenarios, perf::Scenario::ALL);
        assert_eq!(plan.runs, 5);
        assert_eq!(plan.placement, perf::Placement::Offscreen);
        assert!(
            perf(&[
                "--data-dir",
                "d",
                "--mc-folder",
                "m",
                "--perf-placement",
                "up"
            ])
            .is_err()
        );
    }

    #[test]
    fn noupdater_takes_no_value() {
        let parsed = Args::parse(args(&["--noupdater", "--data-dir", "data"]), |_| None).unwrap();
        assert!(parsed.no_updater);
        assert_eq!(parsed.data_dir, Some("data".into()));
        assert!(!Args::parse(args(&[]), |_| None).unwrap().no_updater);
    }

    #[test]
    fn debug_and_log_are_the_same_switch() {
        for flag in ["--debug", "--log"] {
            let parsed = Args::parse(args(&[flag, "--data-dir", "data"]), |_| None).unwrap();
            assert!(parsed.debug);
            assert_eq!(parsed.data_dir, Some("data".into()));
        }
        assert!(!Args::parse(args(&[]), |_| None).unwrap().debug);
    }

    #[cfg(feature = "screenshot")]
    #[test]
    fn screenshots_need_a_sandbox() {
        let shoot = |extra: &[&str]| {
            let mut list = vec!["--screenshot", "out"];
            list.extend(extra);
            Args::parse(args(&list), |_| None)
        };
        assert!(shoot(&[]).is_err());
        assert!(shoot(&["--data-dir", "data"]).is_err());
        assert!(shoot(&["--data-dir", "data", "--mc-folder", "mc"]).is_ok());
    }

    #[test]
    fn the_folders_become_absolute_once_so_every_user_of_them_agrees() {
        let parsed = Args::parse(
            args(&["--data-dir", "sandbox/data", "--mc-folder", "sandbox/mc"]),
            |_| None,
        )
        .unwrap()
        .absolute()
        .unwrap();
        let (data, mc) = (parsed.data_dir.unwrap(), parsed.mc_folder.unwrap());
        assert!(data.is_absolute() && data.ends_with("sandbox/data"));
        assert!(mc.is_absolute() && mc.ends_with("sandbox/mc"));
        assert_eq!(Args::default().absolute().unwrap(), Args::default());
    }

    #[test]
    fn a_process_that_takes_over_shows_its_window_and_follows_no_old_link() {
        let running = Args::parse(
            args(&[
                "--autostart",
                "--data-dir",
                "/tmp/sandbox data",
                "quadrantnext://modpack?code=x",
                "--noupdater",
                "--mc-folder",
                "/tmp/mc",
                "--api-url",
                "http://localhost:8080",
                "--log",
            ]),
            |_| None,
        )
        .unwrap();
        let next = Args::parse(running.relaunch(Relaunch::Replace), |_| None).unwrap();
        assert_eq!(
            next,
            Args {
                autostart: false,
                urls: Vec::new(),
                ..running
            }
        );
    }

    #[test]
    fn the_login_item_starts_the_same_folders_in_the_tray() {
        let running = Args::parse(
            args(&[
                "--data-dir",
                "/tmp/sandbox data",
                "--mc-folder",
                "/tmp/mc",
                "--debug",
                "modrinth://mod/sodium",
            ]),
            |_| None,
        )
        .unwrap();
        assert_eq!(
            Args::parse(running.relaunch(Relaunch::Login), |_| None).unwrap(),
            Args {
                autostart: true,
                debug: false,
                urls: Vec::new(),
                ..running
            }
        );
        assert_eq!(
            Args::default().relaunch(Relaunch::Login),
            args(&["--autostart"])
        );
    }

    #[test]
    fn rejects_unknown_and_valueless_flags() {
        assert!(Args::parse(args(&["--verbose"]), |_| None).is_err());
        assert!(Args::parse(args(&["--data-dir"]), |_| None).is_err());
    }

    #[cfg(feature = "launcher")]
    #[test]
    fn a_shortcut_plays_and_a_link_beside_it_is_refused() {
        let parse = |list: &[&str]| Args::parse(args(list), |_| None);
        let parsed = parse(&["--data-dir", "data", "--play", "isles"]).unwrap();
        let message = |modpack: Option<&str>| Message::Play {
            play: "isles".to_string(),
            modpack: modpack.map(str::to_string),
        };
        assert_eq!(parsed.message(), message(None));
        let with_pack = parse(&["--play", "isles", "--modpack", "Alpha & co"]).unwrap();
        assert_eq!(with_pack.message(), message(Some("Alpha & co")));
        assert!(parse(&["--modpack", "Alpha"]).is_err());
        // What the app starts of itself later has nothing to do with it.
        let next = parsed.relaunch(Relaunch::Replace);
        assert_eq!(next, args(&["--data-dir", "data"]));
        assert!(parse(&["--play", "isles", "modrinth://mod/sodium"]).is_err());
        assert!(parse(&["--play"]).is_err());
    }
}
