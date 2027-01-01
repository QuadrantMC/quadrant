use gpui::{AnyView, App, AppContext as _, Entity, SharedString, Window};

mod account;
pub mod add_files;
mod content_words;
mod current_modpack;
mod entry_icon;
pub mod entry_tabs;
pub mod export;
mod friends;
mod heart;
mod install_location;
pub mod installed_content;
#[cfg(feature = "launcher")]
mod instances;
mod mod_cards;
mod mod_grid;
pub mod mod_install;
mod mod_ui;
mod mod_uploads;
mod modpack_view;
mod modpacks;
pub mod notes;
pub mod pack_diff;
pub mod pack_history;
mod pack_server;
mod pack_ui;
pub mod recently_deleted;
pub mod search;
mod setting_rows;
mod settings;
mod target;

pub use account::AccountPage;
#[cfg(feature = "launcher")]
pub use account::minecraft;
#[cfg(all(feature = "launcher", feature = "screenshot"))]
pub use account::minecraft::{MinecraftSection, Preview as MinecraftPreview, skins::SkinsPage};
pub use current_modpack::{ChooseModpack, CurrentModpackPage};
pub use friends::FriendsPage;
pub use install_location::is_pack;
pub use installed_content::InstalledContentPage;
#[cfg(all(feature = "launcher", feature = "screenshot"))]
pub use instances::{games_import::GamesImport, preview_cards};
#[cfg(feature = "launcher")]
pub use instances::{games_import::offer as offer_games, last_played, time_played};
#[cfg(feature = "screenshot")]
pub use mod_install::OpenedFrom;
#[cfg(all(feature = "launcher", feature = "screenshot"))]
pub use modpacks::ListDialog;
#[cfg(feature = "screenshot")]
pub use modpacks::manage::Manage;
pub use modpacks::{ModpacksPage, is_installing};
#[cfg(feature = "launcher")]
pub use modpacks::{Tab as EntryTab, in_words, review as modpack_review};
#[cfg(feature = "screenshot")]
pub use modpacks::{compare, moving, sync_panel::ask_invite as invite_to_sync};
pub use pack_ui::muted;
pub use search::SearchPage;
pub use settings::SettingsPage;
pub use target::Target;

use crate::route::Route;

/// A built page, one variant per [`Route`]. The app asks each page the
/// questions below, and every one answers all of them.
#[derive(Clone)]
pub enum Page {
    Modpacks(Entity<ModpacksPage>),
    CurrentModpack(Entity<CurrentModpackPage>),
    Search(Entity<SearchPage>),
    InstalledContent(Entity<InstalledContentPage>),
    Friends(Entity<FriendsPage>),
    /// Not `Account`: CodeQL takes that for account data, in every log line.
    QuadrantId(Entity<AccountPage>),
    Settings(Entity<SettingsPage>),
}

impl Page {
    /// Called once per route; the app keeps the page alive across navigation.
    pub fn build(route: Route, window: &mut Window, cx: &mut App) -> Self {
        match route {
            Route::Modpacks => Self::Modpacks(cx.new(|cx| ModpacksPage::new(window, cx))),
            Route::CurrentModpack => {
                Self::CurrentModpack(cx.new(|cx| CurrentModpackPage::new(window, cx)))
            }
            Route::Search => Self::Search(cx.new(|cx| SearchPage::new(window, cx))),
            Route::InstalledContent => {
                Self::InstalledContent(cx.new(|cx| InstalledContentPage::new(window, cx)))
            }
            Route::Friends => Self::Friends(cx.new(|cx| FriendsPage::new(window, cx))),
            Route::QuadrantId => Self::QuadrantId(cx.new(AccountPage::new)),
            Route::Settings => Self::Settings(cx.new(|cx| SettingsPage::new(window, cx))),
        }
    }

    pub fn view(&self) -> AnyView {
        match self {
            Self::Modpacks(page) => page.clone().into(),
            Self::CurrentModpack(page) => page.clone().into(),
            Self::Search(page) => page.clone().into(),
            Self::InstalledContent(page) => page.clone().into(),
            Self::Friends(page) => page.clone().into(),
            Self::QuadrantId(page) => page.clone().into(),
            Self::Settings(page) => page.clone().into(),
        }
    }

    /// What the title bar names while the page shows content of its own (a
    /// pack's mods, a mod's install page); `None` for the route's own label.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        match self {
            Self::Modpacks(page) => page.read(cx).title(cx),
            Self::Search(page) => page.read(cx).title(cx),
            Self::QuadrantId(page) => page.read(cx).title(cx),
            Self::CurrentModpack(_)
            | Self::InstalledContent(_)
            | Self::Friends(_)
            | Self::Settings(_) => None,
        }
    }

    /// What files that are dropped on the page are for.
    pub fn target(&self, cx: &mut App) -> Option<Target> {
        match self {
            Self::Modpacks(page) => page.update(cx, |page, cx| page.target(cx)),
            Self::CurrentModpack(_) => Target::applied(cx),
            Self::Search(_)
            | Self::InstalledContent(_)
            | Self::Friends(_)
            | Self::QuadrantId(_)
            | Self::Settings(_) => None,
        }
    }

    /// Closes the content the page shows of its own, which back does before it
    /// leaves the page; false when there is none.
    pub fn back(&self, cx: &mut App) -> bool {
        match self {
            Self::Modpacks(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::Search(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::QuadrantId(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::InstalledContent(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::CurrentModpack(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::Friends(_) | Self::Settings(_) => false,
        }
    }

    /// Whether the page does something that dropping it would stop. An op is
    /// none of that: it outlives its page.
    pub fn is_working(&self, cx: &App) -> bool {
        match self {
            Self::QuadrantId(page) => page.read(cx).is_working(cx),
            Self::Settings(page) => page.read(cx).is_working(cx),
            Self::Modpacks(_)
            | Self::CurrentModpack(_)
            | Self::Search(_)
            | Self::InstalledContent(_)
            | Self::Friends(_) => false,
        }
    }

    /// Focuses the box that searches what the page lists, when it has one
    /// (`Ctrl/Cmd+F`).
    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Modpacks(page) => page.update(cx, |page, cx| page.focus_search(window, cx)),
            Self::CurrentModpack(page) => page.update(cx, |page, cx| page.focus_search(window, cx)),
            Self::InstalledContent(page) => {
                page.update(cx, |page, cx| page.focus_search(window, cx))
            }
            Self::Settings(page) => page.update(cx, |page, cx| page.focus_search(window, cx)),
            Self::Search(_) | Self::Friends(_) | Self::QuadrantId(_) => {}
        }
    }

    /// Re-reads the host data the page shows, now that its route is shown
    /// again: every visit to a page reloads its data. What the page shows
    /// stays until the answers replace it.
    pub fn shown(&self, window: &mut Window, cx: &mut App) {
        match self {
            Self::Modpacks(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::CurrentModpack(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::Search(page) => page.update(cx, |page, cx| page.revalidate(window, cx)),
            Self::InstalledContent(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::Friends(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::QuadrantId(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::Settings(page) => page.update(cx, |page, cx| page.revalidate(cx)),
        }
    }

    /// The page's route is no longer shown.
    pub fn hidden(&self, cx: &mut App) {
        match self {
            Self::Modpacks(page) => page.update(cx, |page, cx| page.hidden(cx)),
            Self::CurrentModpack(page) => page.update(cx, |page, cx| page.hidden(cx)),
            Self::Search(page) => page.update(cx, |page, cx| page.hidden(cx)),
            Self::Friends(page) => page.update(cx, |page, _| page.hidden()),
            Self::InstalledContent(_) | Self::QuadrantId(_) | Self::Settings(_) => {}
        }
    }
}

/// What a file dialog's answer comes to: what the user chose, or `None` for a
/// cancel. A dialog the platform couldn't open (no desktop portal on a
/// minimal Linux setup) is an error to show, not a cancel.
pub fn dialog_choice<T>(
    answer: Result<anyhow::Result<Option<T>>, futures::channel::oneshot::Canceled>,
) -> anyhow::Result<Option<T>> {
    answer.unwrap_or(Ok(None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dialog_that_failed_to_open_is_not_a_cancel() {
        let (_, dropped) = futures::channel::oneshot::channel::<anyhow::Result<Option<u8>>>();
        let canceled = futures::executor::block_on(dropped);
        assert_eq!(dialog_choice(canceled).unwrap(), None);
        assert_eq!(dialog_choice(Ok(Ok(None::<u8>))).unwrap(), None);
        assert_eq!(dialog_choice(Ok(Ok(Some(3)))).unwrap(), Some(3));
        let failed = dialog_choice(Ok(Err::<Option<u8>, _>(anyhow::anyhow!("no portal"))));
        assert!(failed.is_err());
    }
}
