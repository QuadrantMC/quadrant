//! Quadrant's updates: the update server's URLs and, with the `updates`
//! feature, checking, verifying and installing a release.

use quadrant_core::settings::{CHANNEL, Channel};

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

/// Whether `candidate` is newer than `current` whatever their lines are, where
/// a stable release is newer than the previews of its number. [`is_update`]
/// lets a channel switch go back to an older one, which only the user may ask
/// for: the preview channel answers with a stable release too, when its own
/// feed can't be read.
pub fn is_newer(current: &str, candidate: &str) -> bool {
    let order = |version| {
        parse_release_version(version)
            .map(|(numbers, line, counter)| (numbers, line == "stable", counter))
    };
    match (order(current), order(candidate)) {
        (Some(current), Some(candidate)) => candidate > current,
        _ => false,
    }
}

/// Quadrant on the update server.
const APP: &str = "quadrant";

/// Stores `preview` over a channel Quadrant-Native had, so an install of it
/// left behind finds that its channel is Quadrant's now.
pub fn rename_retired_channel(host: &QuadrantHost) -> crate::Result<()> {
    host.change_settings(|values| {
        if CHANNEL.read(values) == Channel::Preview {
            CHANNEL.write(values, Channel::Preview);
        }
    })
}

/// The update URLs of `channel`, in the order to try them: preview falls back to
/// stable.
pub fn urls(channel: Channel, base: &str, platform: &Platform<'_>) -> Vec<String> {
    let base = base.trim_end_matches('/');
    let Platform {
        target,
        arch,
        version,
        variant,
    } = platform;
    let asked: &[Channel] = match channel {
        Channel::Stable => &[Channel::Stable],
        Channel::Preview => &[Channel::Preview, Channel::Stable],
    };
    asked
        .iter()
        .map(|channel| {
            format!(
                "{base}/api/any/{APP}/updates/{channel}/{target}/{arch}/{version}?variant={variant}"
            )
        })
        .collect()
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
    /// Whether installing one asks for an administrator's password.
    pub const fn asks_for_password(self) -> bool {
        matches!(self, Bundle::Deb | Bundle::Rpm)
    }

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
    fn a_stored_retired_channel_becomes_preview_and_others_stay() {
        let dir = tempfile::tempdir().unwrap();
        let mut options = crate::QuadrantHostOptions::new(dir.path().join("data"), "", "", "");
        options.mc_folder = Some(dir.path().join("mc"));
        options.keyring_service_name = "quadrant-host-updates-test".into();
        let host = QuadrantHost::new(options).unwrap();
        for (stored, renamed) in [
            ("gpui-experimental", "preview"),
            ("gpui-preview", "preview"),
            ("stable", "stable"),
            ("of-another-version", "of-another-version"),
        ] {
            host.set_config_value(CHANNEL.key, stored.into()).unwrap();
            rename_retired_channel(&host).unwrap();
            let value = host.get_config_value(CHANNEL.key).unwrap();
            assert_eq!(value, Some(renamed.into()));
        }
    }

    #[test]
    fn failed_downloads_space_the_checks_out() {
        let minutes = |failures| recheck_after(failures).as_secs() / 60;
        assert_eq!([0, 1, 2, 3].map(minutes), [5, 10, 20, 40]);
        assert_eq!([6, 7, u32::MAX].map(minutes), [320; 3]);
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
    fn a_newer_release_is_newer_in_any_line() {
        for (current, candidate, expected) in [
            ("27.1.1-stable", "27.1.2-stable", true),
            ("27.1.1-stable", "27.1.2-preview.1", true),
            ("27.1.2-preview.1", "27.1.2-preview.2", true),
            ("27.1.2-preview.9", "27.1.2-stable", true),
            ("27.1.2-preview.1", "27.1.1-stable", false),
            ("27.1.2-stable", "27.1.2-preview.9", false),
            ("27.1.2-stable", "27.1.2-stable", false),
            ("dev", "27.1.2-stable", false),
        ] {
            assert_eq!(
                is_newer(current, candidate),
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
            urls(Channel::Preview, "https://api.test/", &platform),
            [
                "https://api.test/api/any/quadrant/updates/preview/windows/x86_64/26.11.0-stable?variant=nsis",
                "https://api.test/api/any/quadrant/updates/stable/windows/x86_64/26.11.0-stable?variant=nsis",
            ]
        );
    }

    #[test]
    fn platform_names_match_tauris() {
        assert!(["windows", "darwin", "linux"].contains(&target()));
        assert!(["x86_64", "aarch64", "i686", "armv7"].contains(&arch()));
    }
}
