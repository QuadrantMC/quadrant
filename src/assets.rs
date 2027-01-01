use std::borrow::Cow;

use gpui::{AssetSource, SharedString};
use gpui_component::IconNamed;

macro_rules! md_icons {
    ($($(#[$meta:meta])* $name:ident => $file:literal,)*) => {
        /// The Material Design icons the app draws (react-icons/md), extracted
        /// into `assets/icons` by `scripts/extract-icons.mjs`.
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub enum MdIcon {
            $($(#[$meta])* $name,)*
        }

        impl IconNamed for MdIcon {
            fn path(self) -> SharedString {
                match self {
                    $(Self::$name => concat!("icons/md/", $file, ".svg"),)*
                }
                .into()
            }
        }

        const MD_ICON_FILES: &[(&str, &[u8])] = &[
            $((concat!("icons/md/", $file, ".svg"), include_bytes!(concat!("../assets/icons/", $file, ".svg"))),)*
        ];
    };
}

md_icons! {
    AccountCircle => "account-circle",
    Add => "add",
    Archive => "archive",
    ArrowBack => "arrow-back",
    Check => "check",
    Clear => "clear",
    Close => "close",
    Computer => "computer",
    Delete => "delete",
    Description => "description",
    Edit => "edit",
    Folder => "folder",
    Info => "info",
    Minimize => "minimize",
    Notifications => "notifications",
    Refresh => "refresh",
    Remove => "remove",
    Search => "search",
    Settings => "settings",
    SmartToy => "smart-toy",
    Share => "share",
    Sync => "sync",
    // Resource packs, and what was recently deleted
    Lock => "lock",
    LockOpen => "lock-open",
    PowerSettingsNew => "power-settings-new",
    Image => "image",
    Public => "public",
    // Search and mod pages
    ArrowForward => "arrow-forward",
    ChevronLeft => "chevron-left",
    Download => "download",
    ExpandMore => "expand-more",
    Extension => "extension",
    FileDownload => "file-download",
    FilterAlt => "filter-alt",
    FirstPage => "first-page",
    GridView => "grid-view",
    LastPage => "last-page",
    OpenInNew => "open-in-new",
    Person => "person",
    Update => "update",
    WbSunny => "wb-sunny",
    // What the user likes, and what they wrote down
    Favorite => "favorite",
    FavoriteBorder => "favorite-border",
    Label => "label",
    // Content, settings and account pages
    ContentCopy => "content-copy",
    OpenInBrowser => "open-in-browser",
    Cloud => "cloud",
    CloudDone => "cloud-done",
    PersonAdd => "person-add",
    // Friends
    Block => "block",
    Group => "group",
    PersonRemove => "person-remove",
    // Mod uploads
    CloudUpload => "cloud-upload",
    InfoOutline => "info-outline",
    Warning => "warning",
    // Shared modpacks
    Flag => "flag",
    // Prism Launcher menu
    ViewList => "view-list",
    MoreHoriz => "more-horiz",
    // A modpack's mods
    History => "history",
    Science => "science",
    // Instances
    SportsEsports => "sports-esports",
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    PlayArrow => "play-arrow",
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    Stop => "stop",
    Build => "build",
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    CloudOff => "cloud-off",
    Dns => "dns",
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    FiberManualRecord => "fiber-manual-record",
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    PushPin => "push-pin",
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    OutlinePushPin => "outline-push-pin",
    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    Speed => "speed",
    // Title bar
    MarkEmailRead => "mark-email-read",
    #[cfg_attr(
        not(any(feature = "updater", feature = "launcher")),
        expect(dead_code)
    )]
    InstallDesktop => "install-desktop",
}

/// The top quarter of `circular_progress`'s 8px ring: the slate-700 top of a
/// 150.4px circle, cut along the diagonals.
pub const PROGRESS_ARC: &str = "shapes/progress-arc.svg";

/// The emerald-400 top of the 1.5rem, 2px wide ring of `spinner`, as beside
/// "Loading mods…", cut the same way.
pub const SPINNER_ARC: &str = "shapes/spinner-arc.svg";

const SHAPE_FILES: &[(&str, &[u8])] = &[
    (
        PROGRESS_ARC,
        include_bytes!("../assets/shapes/progress-arc.svg"),
    ),
    (
        SPINNER_ARC,
        include_bytes!("../assets/shapes/spinner-arc.svg"),
    ),
];

/// The app's own icons, falling back to gpui-component's for its widgets.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        match MD_ICON_FILES
            .iter()
            .chain(SHAPE_FILES)
            .find(|(file, _)| *file == path)
        {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit_assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut paths = gpui_kit_assets::Assets.list(path)?;
        paths.extend(
            MD_ICON_FILES
                .iter()
                .chain(SHAPE_FILES)
                .filter(|(file, _)| file.starts_with(path))
                .map(|(file, _)| SharedString::from(*file)),
        );
        Ok(paths)
    }
}
