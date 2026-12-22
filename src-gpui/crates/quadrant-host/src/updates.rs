//! Quadrant's updates, for the GPUI app (`src-gpui`) and the Tauri app it
//! replaces: the `channel` setting, the update server's URLs, and, with the
//! `updates` feature, checking, verifying and installing a release.

use std::fmt;

use serde_json::Value;

use crate::QuadrantHost;

#[cfg(feature = "updates")]
mod install;
#[cfg(feature = "updates")]
mod release;

#[cfg(feature = "updates")]
pub use install::detect;
#[cfg(feature = "updates")]
pub use release::{PUBKEY, Release, Update, Updater, verify};

/// Quadrant's update server.
pub const API_BASE: &str = "https://api.usequadrant.dev";
/// The config key the channel is kept under.
pub const CHANNEL_KEY: &str = "channel";
/// How often an app with nothing downloaded looks for a release again. Closing
/// the window hides the app into the tray, where it can run for days.
pub const RECHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(5 * 60);

/// How long to wait before the next check after `failures` downloads in a row
/// started and never finished. A release that doesn't download or verify would
/// otherwise be fetched in full every [`RECHECK_EVERY`]. Doubles up to about
/// five hours.
pub fn recheck_after(failures: u32) -> std::time::Duration {
    RECHECK_EVERY * 2_u32.pow(failures.min(6))
}

/// A release version split into what orders it: `26.11.1-preview.2` is
/// `([26, 11, 1], "preview", 2)`.
fn parse_release_version(version: &str) -> Option<([u64; 3], &str, u64)> {
    let version = version.strip_prefix('v').unwrap_or(version);
    let (numbers, suffix) = version.split_once('-').unwrap_or((version, ""));
    let mut parts = numbers.split('.');
    let triple = [
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ];
    if parts.next().is_some() {
        return None;
    }
    // A trailing `.N` counts releases within one channel tag.
    let (tag, counter) = match suffix.rsplit_once('.') {
        Some((tag, counter)) => match counter.parse() {
            Ok(counter) => (tag, counter),
            Err(_) => (suffix, 0),
        },
        None => (suffix, 0),
    };
    Some((triple, tag, counter))
}

/// Whether `candidate` is a release to install over `current`. Within one
/// release line (the suffix after the number, `stable` in `26.7.0-stable`)
/// it has to be newer, so a server or channel that answers with an older
/// signed build can't roll the app back. A different line is a channel
/// switch, like preview back to stable, and any version counts. Versions
/// that don't follow `YY.MM.REVISION-<line>` count when they differ.
pub fn is_update(current: &str, candidate: &str) -> bool {
    match (
        parse_release_version(current),
        parse_release_version(candidate),
    ) {
        (Some((current, current_line, current_n)), Some((candidate, line, n))) => {
            if current_line == line {
                (candidate, n) > (current, current_n)
            } else {
                true
            }
        }
        _ => current != candidate,
    }
}

/// Quadrant on the update server.
const APP: &str = "quadrant";

/// The `channel` setting. Its value is also the channel's name on the update
/// server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Channel {
    #[default]
    Stable,
    Preview,
}

impl Channel {
    /// In the order the settings list them.
    pub const ALL: [Channel; 2] = [Channel::Stable, Channel::Preview];

    /// Reads a stored value. The channels Quadrant-Native had before it
    /// became Quadrant are its preview; anything else unknown is stable, as
    /// an unset one is.
    pub fn parse(value: &str) -> Channel {
        match value {
            "preview" => Channel::Preview,
            _ if is_retired(value) => Channel::Preview,
            _ => Channel::Stable,
        }
    }

    /// The stored value, the server's channel name and the locale key.
    pub const fn as_str(self) -> &'static str {
        match self {
            Channel::Stable => "stable",
            Channel::Preview => "preview",
        }
    }

    /// The server channels to ask, in order: preview falls back to
    /// stable.
    pub const fn server_channels(self) -> &'static [&'static str] {
        match self {
            Channel::Stable => &["stable"],
            Channel::Preview => &["preview", "stable"],
        }
    }

    /// The setting as stored in a config's JSON.
    pub fn from_config(value: Option<&Value>) -> Channel {
        value
            .and_then(Value::as_str)
            .map(Channel::parse)
            .unwrap_or_default()
    }

    /// The host's setting.
    pub fn read(host: &QuadrantHost) -> Channel {
        Channel::from_config(host.get_config_value(CHANNEL_KEY).ok().flatten().as_ref())
    }

    /// Stores `preview` over a channel Quadrant-Native had, so an install of
    /// it left behind finds that its channel is Quadrant's now. Like any
    /// repair rather than an edit, it leaves `lastSettingsUpdated` alone.
    pub fn migrate_retired(host: &QuadrantHost) -> crate::Result<()> {
        let stored = host.get_config_value(CHANNEL_KEY)?;
        if stored
            .as_ref()
            .and_then(Value::as_str)
            .is_some_and(is_retired)
        {
            host.set_config_value(CHANNEL_KEY, Channel::Preview.as_str().into())?;
        }
        Ok(())
    }

    /// This channel's update URLs, in the order to try them.
    /// The parts are plain strings so Tauri's updater can pass its
    /// `{{target}}`-style placeholders.
    pub fn urls(self, base: &str, platform: &Platform<'_>) -> Vec<String> {
        let base = base.trim_end_matches('/');
        let Platform {
            target,
            arch,
            version,
            variant,
        } = platform;
        self.server_channels()
            .iter()
            .map(|channel| {
                format!("{base}/api/any/{APP}/updates/{channel}/{target}/{arch}/{version}?variant={variant}")
            })
            .collect()
    }
}

/// Whether `value` is a channel Quadrant-Native had before it became Quadrant.
pub fn is_retired(value: &str) -> bool {
    matches!(value, "gpui-preview" | "gpui-experimental")
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// What the update server matches a release against.
pub struct Platform<'a> {
    /// Tauri's `{{target}}`: `windows`, `darwin` or `linux`.
    pub target: &'a str,
    /// Tauri's `{{arch}}`.
    pub arch: &'a str,
    /// The running version.
    pub version: &'a str,
    /// Tauri's `{{bundle_type}}`.
    pub variant: &'a str,
}

/// Tauri's `{{target}}` for this machine.
pub fn target() -> &'static str {
    match std::env::consts::OS {
        "macos" => "darwin",
        other => other,
    }
}

/// Tauri's `{{arch}}` for this machine.
pub fn arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86" => "i686",
        "arm" => "armv7",
        other => other,
    }
}

/// How an app was installed: the artifact the server answers with (Tauri's
/// `{{bundle_type}}`) and how a release is put in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bundle {
    /// The NSIS setup, run passively.
    Nsis,
    /// A macOS `.app`, from an `.app.tar.gz`.
    App,
    AppImage,
    Deb,
    Rpm,
}

impl Bundle {
    pub const fn variant(self) -> &'static str {
        match self {
            Bundle::Nsis => "nsis",
            Bundle::App => "app",
            Bundle::AppImage => "appimage",
            Bundle::Deb => "deb",
            Bundle::Rpm => "rpm",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_map_to_the_server_channels() {
        for (value, servers) in [
            ("stable", &["stable"][..]),
            ("preview", &["preview", "stable"][..]),
        ] {
            let channel = Channel::parse(value);
            assert_eq!(channel.to_string(), value);
            assert_eq!(channel.server_channels(), servers, "{value}");
        }
    }

    #[test]
    fn quadrant_natives_channels_are_preview() {
        for value in ["gpui-preview", "gpui-experimental"] {
            assert!(is_retired(value));
            assert_eq!(Channel::parse(value), Channel::Preview, "{value}");
        }
        assert!(Channel::ALL.iter().all(|each| !is_retired(each.as_str())));
    }

    #[test]
    fn a_stored_retired_channel_becomes_preview_and_others_stay() {
        let dir = tempfile::tempdir().unwrap();
        let mut options = crate::QuadrantHostOptions::new(dir.path().join("data"), "", "", "");
        options.mc_folder = Some(dir.path().join("mc"));
        options.keyring_service_name = "quadrant-host-updates-test".into();
        let host = QuadrantHost::new(options).unwrap();
        host.init_config().unwrap();
        let stamp = host.get_config_value("lastSettingsUpdated").unwrap();
        for (stored, migrated) in [
            ("gpui-experimental", "preview"),
            ("gpui-preview", "preview"),
            ("stable", "stable"),
        ] {
            host.set_config_value(CHANNEL_KEY, stored.into()).unwrap();
            Channel::migrate_retired(&host).unwrap();
            let value = host.get_config_value(CHANNEL_KEY).unwrap();
            assert_eq!(value, Some(migrated.into()));
        }
        assert_eq!(host.get_config_value("lastSettingsUpdated").unwrap(), stamp);
    }

    #[test]
    fn failed_downloads_space_the_checks_out() {
        let minutes = |failures| recheck_after(failures).as_secs() / 60;
        assert_eq!([0, 1, 2, 3].map(minutes), [5, 10, 20, 40]);
        assert_eq!([6, 7, u32::MAX].map(minutes), [320; 3]);
    }

    #[test]
    fn unknown_and_unset_values_are_stable() {
        for value in ["", "alpha", "gpuiPreview", "experimental", "Stable"] {
            assert_eq!(Channel::parse(value), Channel::Stable, "{value}");
        }
        assert_eq!(Channel::from_config(None), Channel::Stable);
        assert_eq!(Channel::from_config(Some(&Value::Null)), Channel::Stable);
        assert_eq!(
            Channel::from_config(Some(&Value::from("preview"))),
            Channel::Preview
        );
    }

    #[test]
    fn a_release_must_be_newer_within_its_line() {
        for (current, candidate, expected) in [
            ("26.11.0-stable", "26.11.1-stable", true),
            ("26.11.0-stable", "26.12.0-stable", true),
            ("26.11.0-stable", "27.1.0-stable", true),
            ("26.11.0-stable", "26.11.0-stable", false),
            ("26.11.1-stable", "26.11.0-stable", false),
            ("26.11.0-stable", "26.7.9-stable", false),
            ("26.11.0-stable", "v26.11.1-stable", true),
            // A channel switch may land on an older number.
            ("26.11.0-alpha", "26.7.0-stable", true),
            ("27.1.0-preview.7", "27.1.0-preview.8", true),
            ("27.1.0-preview.8", "27.1.0-preview.7", false),
            ("27.1.0-preview.8", "26.12.9-preview.9", false),
            ("27.1.0-preview.8", "27.1.0-stable", true),
            ("0.0.0", "26.7.0-stable", true),
            // Not a Quadrant version: the old rule, any difference.
            ("dev", "26.7.0-stable", true),
            ("dev", "dev", false),
        ] {
            assert_eq!(
                is_update(current, candidate),
                expected,
                "{current} -> {candidate}"
            );
        }
    }

    #[test]
    fn urls_name_the_channel_and_fall_back_from_preview() {
        let platform = Platform {
            target: "windows",
            arch: "x86_64",
            version: "26.11.0-stable",
            variant: "nsis",
        };
        assert_eq!(
            Channel::Preview.urls("https://api.test/", &platform),
            [
                "https://api.test/api/any/quadrant/updates/preview/windows/x86_64/26.11.0-stable?variant=nsis",
                "https://api.test/api/any/quadrant/updates/stable/windows/x86_64/26.11.0-stable?variant=nsis",
            ]
        );
        let tauri = Platform {
            target: "{{target}}",
            arch: "{{arch}}",
            version: "{{current_version}}",
            variant: "{{bundle_type}}",
        };
        assert_eq!(
            Channel::Stable.urls(API_BASE, &tauri),
            [
                "https://api.usequadrant.dev/api/any/quadrant/updates/stable/{{target}}/{{arch}}/{{current_version}}?variant={{bundle_type}}"
            ]
        );
    }

    #[test]
    fn platform_names_match_tauris() {
        assert!(["windows", "darwin", "linux"].contains(&target()));
        assert!(["x86_64", "aarch64", "i686", "armv7"].contains(&arch()));
    }
}
