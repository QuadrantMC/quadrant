use gpui::{AnyView, App, AppContext as _, Entity, SharedString, Window};

mod account;
pub mod add_files;
mod current_modpack;
// The entry's page takes its tabs from here once both have landed.
#[allow(dead_code)]
pub mod entry_tabs;
#[cfg_attr(
    not(any(test, feature = "screenshot")),
    allow(dead_code, reason = "no page opens it yet")
)]
pub mod export;
mod install_location;
mod installed_content;
#[cfg(feature = "launcher")]
mod instances;
mod mod_cards;
mod mod_grid;
pub mod mod_install;
mod mod_ui;
mod mod_uploads;
mod modpack_view;
mod modpacks;
mod pack_ui;
pub mod recently_deleted;
pub mod search;
mod settings;
mod target;

pub use account::AccountPage;
#[cfg(feature = "launcher")]
pub use account::minecraft;
#[cfg(all(feature = "launcher", feature = "screenshot"))]
pub use account::minecraft::{MinecraftSection, Preview as MinecraftPreview};
pub use current_modpack::{ChooseModpack, CurrentModpackPage};
pub use install_location::is_pack;
pub use installed_content::InstalledContentPage;
#[cfg(feature = "launcher")]
pub use instances::{ChooseFor, InstancesPage, choose_instance};
#[cfg(all(feature = "launcher", feature = "screenshot"))]
pub use instances::{Tab as InstanceTab, prism_import::PrismImport};
#[cfg(feature = "screenshot")]
pub use mod_install::OpenedFrom;
pub use modpacks::{ModpacksPage, is_installing};
#[cfg(feature = "launcher")]
pub use pack_ui::muted;
pub use search::SearchPage;
pub use settings::SettingsPage;
pub use target::Target;

use crate::{local_packs::LocalPacks, route::Route};

/// A built page, one variant per [`Route`]. The app asks each page the
/// questions below, and every one answers all of them.
#[derive(Clone)]
pub enum Page {
    #[cfg(feature = "launcher")]
    Instances(Entity<InstancesPage>),
    Modpacks(Entity<ModpacksPage>),
    CurrentModpack(Entity<CurrentModpackPage>),
    Search(Entity<SearchPage>),
    InstalledContent(Entity<InstalledContentPage>),
    Account(Entity<AccountPage>),
    Settings(Entity<SettingsPage>),
}

impl Page {
    /// Called once per route; the app keeps the page alive across navigation.
    pub fn build(route: Route, window: &mut Window, cx: &mut App) -> Self {
        match route {
            #[cfg(feature = "launcher")]
            Route::Instances => Self::Instances(cx.new(InstancesPage::new)),
            Route::Modpacks => Self::Modpacks(cx.new(|cx| ModpacksPage::new(window, cx))),
            Route::CurrentModpack => {
                Self::CurrentModpack(cx.new(|cx| CurrentModpackPage::new(window, cx)))
            }
            Route::Search => Self::Search(cx.new(|cx| SearchPage::new(window, cx))),
            Route::InstalledContent => {
                Self::InstalledContent(cx.new(|cx| InstalledContentPage::new(window, cx)))
            }
            Route::Account => Self::Account(cx.new(AccountPage::new)),
            Route::Settings => Self::Settings(cx.new(|cx| SettingsPage::new(window, cx))),
        }
    }

    pub fn view(&self) -> AnyView {
        match self {
            #[cfg(feature = "launcher")]
            Self::Instances(page) => page.clone().into(),
            Self::Modpacks(page) => page.clone().into(),
            Self::CurrentModpack(page) => page.clone().into(),
            Self::Search(page) => page.clone().into(),
            Self::InstalledContent(page) => page.clone().into(),
            Self::Account(page) => page.clone().into(),
            Self::Settings(page) => page.clone().into(),
        }
    }

    /// What the title bar names while the page shows content of its own (a
    /// pack's mods, a mod's install page); `None` for the route's own label.
    pub fn title(&self, cx: &App) -> Option<SharedString> {
        match self {
            #[cfg(feature = "launcher")]
            Self::Instances(page) => page.read(cx).title(cx),
            Self::Modpacks(page) => page.read(cx).title(cx),
            Self::Search(page) => page.read(cx).title(cx),
            Self::Account(page) => page.read(cx).title(cx),
            Self::CurrentModpack(_) | Self::InstalledContent(_) | Self::Settings(_) => None,
        }
    }

    /// What files that are dropped on the page are for.
    pub fn target(&self, cx: &mut App) -> Option<Target> {
        match self {
            #[cfg(feature = "launcher")]
            Self::Instances(page) => {
                let name = page.read(cx).title(cx)?;
                Target::of_instance_named(&name, cx)
            }
            Self::Modpacks(page) => {
                let name = page.read(cx).title(cx)?;
                let packs = LocalPacks::global(cx);
                let is_here = packs.read(cx).named(&name).is_some();
                is_here.then(|| Target::of_modpack(&name, cx))
            }
            Self::CurrentModpack(_) => Target::applied(cx),
            Self::Search(_) | Self::InstalledContent(_) | Self::Account(_) | Self::Settings(_) => {
                None
            }
        }
    }

    /// Closes the content the page shows of its own, which back does before it
    /// leaves the page; false when there is none.
    pub fn back(&self, cx: &mut App) -> bool {
        match self {
            #[cfg(feature = "launcher")]
            Self::Instances(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::Modpacks(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::Search(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::Account(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::InstalledContent(page) => page.update(cx, |page, cx| page.back(cx)),
            Self::CurrentModpack(_) | Self::Settings(_) => false,
        }
    }

    /// Focuses the box that searches what the page lists, when it has one
    /// (`Ctrl/Cmd+F`).
    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        match self {
            #[cfg(feature = "launcher")]
            Self::Instances(_) => {}
            Self::Modpacks(page) => page.update(cx, |page, cx| page.focus_search(window, cx)),
            Self::CurrentModpack(page) => page.update(cx, |page, cx| page.focus_search(window, cx)),
            Self::InstalledContent(page) => {
                page.update(cx, |page, cx| page.focus_search(window, cx))
            }
            Self::Search(_) | Self::Account(_) | Self::Settings(_) => {}
        }
    }

    /// Re-reads the host data the page shows, now that its route is shown
    /// again: every visit to a page reloads its data. What the page shows
    /// stays until the answers replace it.
    pub fn shown(&self, window: &mut Window, cx: &mut App) {
        match self {
            #[cfg(feature = "launcher")]
            Self::Instances(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::Modpacks(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::CurrentModpack(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::Search(page) => page.update(cx, |page, cx| page.revalidate(window, cx)),
            Self::InstalledContent(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::Account(page) => page.update(cx, |page, cx| page.revalidate(cx)),
            Self::Settings(page) => page.update(cx, |page, cx| page.revalidate(cx)),
        }
    }

    /// The page's route is no longer shown.
    pub fn hidden(&self, cx: &mut App) {
        match self {
            #[cfg(feature = "launcher")]
            Self::Instances(page) => page.update(cx, |page, _| page.hidden()),
            Self::Modpacks(page) => page.update(cx, |page, cx| page.hidden(cx)),
            Self::CurrentModpack(page) => page.update(cx, |page, cx| page.hidden(cx)),
            Self::Search(page) => page.update(cx, |page, cx| page.hidden(cx)),
            Self::InstalledContent(_) | Self::Account(_) | Self::Settings(_) => {}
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
