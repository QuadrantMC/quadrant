//! Stable error codes for failures a host shows to the user.
//!
//! A code's [`ErrorCode::key`] is an i18n key the frontend translates, so the
//! wording of a Rust error never decides what the user reads.

use std::fmt;

/// Makes [`ErrorCode`] of its codes and their i18n keys.
macro_rules! error_codes {
    ($($(#[$about:meta])* $code:ident => $key:literal,)*) => {
        /// A failure the user can act on. `Display` prints the i18n key.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum ErrorCode {
            $($(#[$about])* $code,)*
        }

        impl ErrorCode {
            pub const ALL: &[ErrorCode] = &[$(Self::$code),*];

            pub const fn key(self) -> &'static str {
                match self {
                    $(Self::$code => $key,)*
                }
            }
        }
    };
}

error_codes! {
    ThirdPartyDownloadDisabled => "thirdPartyDownloadDisabled",
    DownloadRefused => "errorDownloadRefused",
    InvalidRequest => "errorInvalidRequest",
    Timeout => "errorTimeout",
    RateLimited => "errorRateLimited",
    Forbidden => "errorForbidden",
    NotFound => "errorNotFound",
    Server => "errorServer",
    Network => "errorNetwork",
    BadResponse => "errorBadResponse",
    Checksum => "errorChecksum",
    NoVersion => "noVersion",
    UnsupportedDownload => "unsupportedDownload",
    UnsafeDownload => "errorUnsafeDownload",
    CurseforgeDisabled => "errorCurseforgeDisabled",
    ModpackMissing => "errorModpackMissing",
    ModpackRequired => "modpackRequired",
    ModpackExists => "errorModpackExists",
    /// It isn't any more what was planned for.
    ModpackChanged => "errorModpackChanged",
    InvalidModpackName => "errorInvalidModpackName",
    ModAlreadyRegistered => "errorModAlreadyRegistered",
    ModMissing => "errorModMissing",
    /// The modpack lists the mod, but its file is gone.
    ModFileMissing => "errorModFileMissing",
    /// A mod's file is there on and off, so neither can take the other's name.
    ModFileTwice => "errorModFileTwice",
    ContentMissing => "errorContentMissing",
    /// A resource pack or shader in a game's folder is there for a modpack.
    ContentOfModpack => "errorContentOfModpack",
    FileAccess => "errorFileAccess",
    FileInUse => "errorFileInUse",
    DiskFull => "errorDiskFull",
    NoMinecraftFolder => "errorNoMinecraftFolder",
    SignedOut => "errorSignedOut",
    /// Everybody has the launcher, but only a Quadrant ID can play and make
    /// instances, and nobody is signed in.
    QuadrantIdNeeded => "errorQuadrantIdNeeded",
    /// The launcher is hidden or turned off.
    LauncherUnavailable => "errorLauncherUnavailable",
    /// The user only plays in Quadrant, so there is no other launcher to do it
    /// in.
    LauncherOnly => "errorLauncherOnly",
    /// The user only plays in Quadrant, and none of its games can take this.
    NoGameYet => "errorNoGameYet",
    Busy => "errorBusy",
    PrismInstanceMissing => "errorPrismInstanceMissing",
    MinecraftProfileMissing => "errorMinecraftProfileMissing",
    /// Where another launcher's game ran isn't there, such as a drive that is
    /// not connected.
    GameFolderMissing => "errorGameFolderMissing",
    /// It runs in a folder that has more than the game, such as the user's own.
    GameFolderTooWide => "errorGameFolderTooWide",
    PrismInstanceUnreadable => "errorPrismInstanceUnreadable",
    PrismLoaderVersionRequired => "errorPrismLoaderVersionRequired",
    PrismLoaderVersionNotFound => "errorPrismLoaderVersionNotFound",
    CloudSyncNewer => "errorCloudSyncNewer",
    UnreadableCloudModpack => "errorUnreadableCloudModpack",
    CloudLinkNotSaved => "errorCloudLinkNotSaved",
    DataSharingRequired => "enableDataSharing",
    UploadsUnavailable => "errorUploadsUnavailable",
    UploadsNotEnabled => "errorUploadsNotEnabled",
    UploadBanned => "errorUploadBanned",
    UploadTooLarge => "errorUploadTooLarge",
    UploadFileCountLimit => "errorUploadFileCountLimit",
    UploadStorageLimit => "errorUploadStorageLimit",
    UploadRejected => "errorUploadRejected",
    UploadDeleted => "errorUploadDeleted",
    UploadFileChanged => "errorUploadFileChanged",
    UploadBlockedBySize => "errorUploadBlockedBySize",
    UploadNotStored => "errorUploadNotStored",
    UploadOnModrinth => "errorUploadOnModrinth",
    UploadOnCurseforge => "errorUploadOnCurseforge",
    UploadNotChecked => "errorUploadNotChecked",
    InstanceMissing => "errorInstanceMissing",
    InstanceUnreadable => "errorInstanceUnreadable",
    ModpackWorldsUnknown => "errorModpackWorldsUnknown",
    InvalidInstanceName => "errorInvalidInstanceName",
    GameVersionMissing => "errorGameVersionMissing",
    GameVersionUnsupported => "errorGameVersionUnsupported",
    LoaderFilesMissing => "errorLoaderFilesMissing",
    /// The loader's version is there, but not everything that it needs.
    LoaderFileNotFound => "errorLoaderFileNotFound",
    LoaderUnavailable => "errorLoaderUnavailable",
    LoaderInstallFailed => "errorLoaderInstallFailed",
    DemoUnavailable => "errorDemoUnavailable",
    ZinkUnavailable => "errorZinkUnavailable",
    JavaUnavailable => "errorJavaUnavailable",
    JavaUnusable => "errorJavaUnusable",
    NoJavaInFolder => "errorNoJavaInFolder",
    InvalidArguments => "errorInvalidArguments",
    InvalidProxy => "errorInvalidProxy",
    InstanceRunning => "errorInstanceRunning",
    /// None of the mods to search among is on.
    NoModsOn => "errorNoModsOn",
    /// The modpack an instance plays with is gone.
    InstanceModpackMissing => "errorInstanceModpackMissing",
    /// The file is no picture that Minecraft takes as a skin.
    NotASkin => "errorNotASkin",
    SkinMissing => "errorSkinMissing",
    /// The account keeps as many skins as it may.
    SkinLimitReached => "errorSkinsFull",
    /// The API is from before synced skins.
    SkinSyncUnavailable => "errorSkinSyncUnavailable",
    DeletedMissing => "errorDeletedMissing",
    DeletedFromMissing => "errorDeletedFromMissing",
    WorldMissing => "errorWorldMissing",
    WorldUnreadable => "errorWorldUnreadable",
    WorldInUse => "errorWorldInUse",
    InvalidWorldName => "errorInvalidWorldName",
    BackupMissing => "errorBackupMissing",
    /// It was made on a system that can have other names.
    BackupNames => "errorBackupNames",
    NoWorldFound => "errorNoWorldFound",
    NotADataPack => "errorNotADataPack",
    ServersUnreadable => "errorServersUnreadable",
    ServerMissing => "errorServerMissing",
    InvalidServerAddress => "errorInvalidServerAddress",
    ServerSilent => "errorServerSilent",
    /// Nobody has told how to set up a server of this loader.
    ServerLoaderUnsupported => "errorServerLoaderUnsupported",
    /// Minecraft's first versions have no server to download.
    ServerUnavailable => "errorServerUnavailable",
    /// A folder that should be made is there with files in it.
    FolderNotEmpty => "errorFolderNotEmpty",
    ScreenshotMissing => "errorScreenshotMissing",
    ScreenshotUnreadable => "errorScreenshotUnreadable",
    NotSwitchable => "errorNotSwitchable",
    /// Where the user has the instances isn't there, such as a drive that is
    /// not connected.
    InstancesFolderMissing => "errorInstancesFolderMissing",
    InstancesFolderUnusable => "errorInstancesFolderUnusable",
    RecordingUnavailable => "errorRecordingUnavailable",
    ProfilerMissing => "errorProfilerMissing",
    ProfilerFailed => "errorProfilerFailed",
    GameNotRunning => "errorGameNotRunning",
    ShortcutUnavailable => "errorShortcutUnavailable",
    LogMissing => "errorLogMissing",
    /// The site for logs didn't take one, or didn't delete it.
    LogShareRefused => "errorLogShareRefused",
    ArchiveUnreadable => "errorArchiveUnreadable",
    ArchiveTooLarge => "errorArchiveTooLarge",
    /// A modpack for another game, or in a form that came later.
    UnsupportedPackFile => "errorUnsupportedPackFile",
    /// An archive names a file outside of the folder it is unpacked into.
    UnsafeArchive => "errorUnsafeArchive",
    /// A file that is being added is no longer what it was looked at as.
    LocalFileChanged => "errorLocalFileChanged",
    /// A file is none of those that are missing.
    WrongFile => "errorWrongFile",
    /// The account doesn't have friends and invites, or not any more.
    SocialUnavailable => "errorSocialUnavailable",
    /// No account has this name.
    PersonMissing => "errorPersonMissing",
    /// Somebody can't be a friend of their own, block or join themselves.
    PersonIsYou => "errorPersonIsYou",
    FriendLimitReached => "errorFriendLimitReached",
    TooManyFriendRequests => "errorTooManyFriendRequests",
    /// The other account can't have friends or play together yet.
    FriendUnavailable => "errorFriendUnavailable",
    /// The user has to unblock them first.
    PersonBlocked => "errorPersonBlocked",
    /// The friendship, request or block is gone.
    FriendMissing => "errorFriendMissing",
    /// The account can't play together, or the server has no relay.
    PlayUnavailable => "errorPlayUnavailable",
    /// The host stopped, or nothing was heard of them for a while.
    PlayOver => "errorPlayOver",
    PlayGuestMissing => "errorPlayGuestMissing",
    PlayFull => "errorPlayFull",
    PlayCodeUnknown => "errorPlayCodeUnknown",
    /// The server lets no game of this world through its relay, and the user
    /// didn't agree to connect directly.
    PlayDirectOnly => "errorPlayDirectOnly",
    /// Such a world, and no direct way was found.
    PlayNoDirectWay => "errorPlayNoDirectWay",
    /// The host didn't let the user in, or took them out.
    PlayRefused => "errorPlayRefused",
    /// The world isn't open to LAN, or not any more.
    WorldNotOpen => "errorWorldNotOpen",
    /// The user shares no world, or not any more.
    NotHosting => "errorNotHosting",
    /// Quadrant's relay doesn't answer.
    RelayUnreachable => "errorRelayUnreachable",
    /// The relay is there, but the host's Quadrant isn't.
    HostUnreachable => "errorHostUnreachable",
    /// The host's Quadrant says things that came later than this version.
    QuadrantTooOld => "errorQuadrantTooOld",
    /// The modpack's history no longer goes back that far.
    HistoryPointMissing => "errorHistoryPointMissing",
    /// A file that was kept for going back isn't what it was.
    HistoryFileChanged => "errorHistoryFileChanged",
    /// A modpack once had a link to a file outside the Minecraft folder.
    HistoryLinkOutside => "errorHistoryLinkOutside",
    /// Going back in a modpack's history was cut short and can't be finished yet.
    HistoryUnfinished => "errorHistoryUnfinished",
    /// The change to undo isn't the modpack's last one any more.
    ModpackChangedSince => "errorModpackChangedSince",
    NoteTooLong => "errorNoteTooLong",
    TagTooLong => "errorTagTooLong",
    TooManyTags => "errorTooManyTags",
    TooManyFavorites => "errorTooManyFavorites",
    /// The API is from before synced favorites and notes.
    LibraryUnavailable => "errorLibraryUnavailable",
}

impl ErrorCode {
    /// The code for an unsuccessful HTTP status, if it has one.
    pub fn from_status(status: reqwest::StatusCode) -> Option<Self> {
        match status.as_u16() {
            429 => Some(Self::RateLimited),
            401 | 403 => Some(Self::Forbidden),
            404 => Some(Self::NotFound),
            500..=599 => Some(Self::Server),
            _ => None,
        }
    }

    fn from_reqwest(error: &reqwest::Error) -> Option<Self> {
        if error.is_builder() {
            Some(Self::InvalidRequest)
        } else if error.is_timeout() {
            Some(Self::Timeout)
        } else if let Some(status) = error.status() {
            // The server answered, so an unmapped status is not a network
            // failure; leave it readable instead.
            Self::from_status(status)
        } else if error.is_decode() {
            Some(Self::BadResponse)
        } else {
            Some(Self::Network)
        }
    }

    fn from_io(error: &std::io::Error) -> Option<Self> {
        // Raw OS codes mean different things per platform, so only Windows'
        // sharing violation (no `ErrorKind` of its own) is read from one.
        #[cfg(windows)]
        if error.raw_os_error() == Some(32) {
            return Some(Self::FileInUse);
        }
        match error.kind() {
            std::io::ErrorKind::StorageFull => Some(Self::DiskFull),
            std::io::ErrorKind::PermissionDenied => Some(Self::FileAccess),
            std::io::ErrorKind::TimedOut => Some(Self::Timeout),
            _ => None,
        }
    }

    /// What `error` is, if it is one that has a code.
    pub fn classify(error: &anyhow::Error) -> Option<Self> {
        // A code attached with `.context(code)` is only reachable through
        // anyhow's own downcast, not through the `chain()` of causes.
        if let Some(code) = error.downcast_ref::<Self>() {
            return Some(*code);
        }
        error.chain().find_map(|cause| {
            if let Some(code) = cause.downcast_ref::<Self>() {
                Some(*code)
            } else if let Some(error) = cause.downcast_ref::<reqwest::Error>() {
                Self::from_reqwest(error)
            } else {
                cause
                    .downcast_ref::<std::io::Error>()
                    .and_then(Self::from_io)
            }
        })
    }
}

impl fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.key())
    }
}

impl std::error::Error for ErrorCode {}

/// Whether an error is the cloud-sync conflict the backend reports when a
/// submitted modpack is older than the copy it would overwrite.
///
/// Callers branch on this instead of comparing the backend's wording.
pub fn is_cloud_sync_conflict(error: &anyhow::Error) -> bool {
    ErrorCode::classify(error) == Some(ErrorCode::CloudSyncNewer)
}

/// Whether an error means there is no usable session, for example because the
/// refresh token was refused and the credentials were cleared.
pub fn is_signed_out(error: &anyhow::Error) -> bool {
    ErrorCode::classify(error) == Some(ErrorCode::SignedOut)
}

/// Whether an error means the named modpack is not there, for example because
/// it was renamed or deleted while something else worked on it.
pub fn is_modpack_missing(error: &anyhow::Error) -> bool {
    ErrorCode::classify(error) == Some(ErrorCode::ModpackMissing)
}

/// Whether an error means the server doesn't have what was asked for.
pub(crate) fn is_not_found(error: &anyhow::Error) -> bool {
    ErrorCode::classify(error) == Some(ErrorCode::NotFound)
}

/// Whether an error may go away by itself, so that asking again can help.
pub fn is_temporary(error: &anyhow::Error) -> bool {
    matches!(
        ErrorCode::classify(error),
        Some(ErrorCode::Timeout | ErrorCode::RateLimited | ErrorCode::Server | ErrorCode::Network)
    )
}

/// Whether an error means that a server couldn't be reached or wasn't working,
/// rather than that it refused something.
pub fn is_unreachable(error: &anyhow::Error) -> bool {
    matches!(
        ErrorCode::classify(error),
        Some(ErrorCode::Timeout | ErrorCode::Server | ErrorCode::Network)
    )
}

/// Converts an error for display by a host: a recognised failure becomes its
/// [`ErrorCode`] key, anything else passes through unchanged.
///
/// Hosts call this once, where errors leave the backend.
pub fn user_facing(error: anyhow::Error) -> anyhow::Error {
    match ErrorCode::classify(&error) {
        Some(code) => {
            log::warn!("{}: {error:#}", code.key());
            code.into()
        }
        None => error,
    }
}

/// The text of a failure: what `translate` has for its key, or else the
/// error's own words, which can be blank.
pub fn describe<T>(
    error: anyhow::Error,
    translate: impl FnOnce(&str) -> Option<T>,
) -> Result<T, String> {
    let raw = format!("{:#}", user_facing(error)).trim().to_string();
    // A key never contains whitespace, so an English sentence can't shadow one.
    if !raw.contains(char::is_whitespace)
        && let Some(text) = translate(&raw)
    {
        return Ok(text);
    }
    Err(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::{Context, anyhow};

    #[test]
    fn every_code_has_a_translation_in_every_locale() {
        let locales = [
            ("en", include_str!("../../../locales/en.json")),
            ("tr", include_str!("../../../locales/tr.json")),
            ("uk", include_str!("../../../locales/uk.json")),
        ];
        for (name, json) in locales {
            let strings: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(json).unwrap();
            for code in ErrorCode::ALL {
                assert!(
                    strings.contains_key(code.key()),
                    "{name}.json is missing {}",
                    code.key()
                );
            }
        }
    }

    #[test]
    fn keys_are_unique() {
        let mut keys: Vec<_> = ErrorCode::ALL.iter().map(|code| code.key()).collect();
        keys.sort_unstable();
        keys.dedup();
        assert_eq!(keys.len(), ErrorCode::ALL.len());
    }

    #[test]
    fn a_code_added_as_context_wins_over_the_error_it_wraps() {
        let io_error = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let error = anyhow::Error::from(io_error).context(ErrorCode::DownloadRefused);
        assert_eq!(user_facing(error).to_string(), "errorDownloadRefused");
    }

    #[test]
    fn a_code_survives_added_context() {
        let error = anyhow::Error::from(ErrorCode::ModpackMissing).context("while applying");
        assert_eq!(user_facing(error).to_string(), "errorModpackMissing");
    }

    #[test]
    fn io_errors_are_classified_by_kind() {
        let cases = [
            (
                std::io::Error::from(std::io::ErrorKind::PermissionDenied),
                Some("errorFileAccess"),
            ),
            (
                std::io::Error::from(std::io::ErrorKind::StorageFull),
                Some("errorDiskFull"),
            ),
            (std::io::Error::from(std::io::ErrorKind::NotFound), None),
            // EPIPE on Linux, a sharing violation on Windows.
            #[cfg(not(windows))]
            (std::io::Error::from_raw_os_error(32), None),
            #[cfg(windows)]
            (
                std::io::Error::from_raw_os_error(32),
                Some("errorFileInUse"),
            ),
        ];
        for (io_error, expected) in cases {
            let raw = io_error.to_string();
            let shown = user_facing(anyhow::Error::from(io_error)).to_string();
            assert_eq!(shown, expected.unwrap_or(&raw));
        }
    }

    #[test]
    fn http_statuses_map_to_codes() {
        let cases = [
            (429, Some(ErrorCode::RateLimited)),
            (401, Some(ErrorCode::Forbidden)),
            (403, Some(ErrorCode::Forbidden)),
            (404, Some(ErrorCode::NotFound)),
            (503, Some(ErrorCode::Server)),
            (400, None),
        ];
        for (status, expected) in cases {
            let status = reqwest::StatusCode::from_u16(status).unwrap();
            assert_eq!(ErrorCode::from_status(status), expected);
        }
    }

    #[test]
    fn a_request_without_a_valid_url_is_an_invalid_request() {
        let error = reqwest::Client::new().get("").build().unwrap_err();
        assert_eq!(
            user_facing(anyhow::Error::from(error)).to_string(),
            "errorInvalidRequest"
        );
    }

    #[test]
    fn unrecognised_errors_pass_through() {
        let error = Err::<(), _>(anyhow!("not a known failure"))
            .context("checking updates")
            .unwrap_err();
        assert_eq!(user_facing(error).to_string(), "checking updates");
    }

    #[test]
    fn a_failure_is_described_by_its_key_or_in_its_own_words() {
        let translate = |key: &str| key.starts_with("error").then(|| format!("<{key}>"));
        let text = |error| describe(error, translate);
        assert_eq!(
            text(anyhow::Error::from(ErrorCode::Busy).context("while syncing")),
            Ok("<errorBusy>".to_string())
        );
        assert_eq!(
            text(anyhow!("errorFromTheServer")),
            Ok("<errorFromTheServer>".to_string())
        );
        for words in ["error reading config.json", "teapot", ""] {
            assert_eq!(text(anyhow!("{words} ")), Err(words.to_string()));
        }
    }
}
