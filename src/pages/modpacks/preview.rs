//! What only the harnesses ask of the page: its dialogs without a press, and
//! states that otherwise take an account, a slow provider or a running export.

use std::sync::Arc;

use gpui::{Context, Window};
use quadrant_core::models::LocalModpack;

use super::{ModpacksPage, form};

impl ModpacksPage {
    pub fn open_create_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        form::create(window, cx);
    }

    pub fn open_update_dialog(
        &mut self,
        modpack: Arc<LocalModpack>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        form::edit(modpack, window, cx);
    }
}

#[cfg(feature = "screenshot")]
mod pictures {
    use std::path::PathBuf;

    use gpui::{App, Context, Entity, Window};
    use quadrant_core::account::quadrant_sync::SyncedModpack;

    use super::super::{ModpacksPage, Op, Shown, details::Origin, install, review::Review};
    use crate::{mod_catalog::ModCatalog, ops::InFlight, pages::entry_tabs::mods::ModsTab};

    impl ModpacksPage {
        /// Shows `records` as the account's Quadrant Sync packs. The answer to a
        /// request already made is dropped.
        pub fn preview_synced(&mut self, records: Vec<SyncedModpack>, cx: &mut Context<Self>) {
            let cloud = self.list.read(cx).cloud.clone();
            cloud.update(cx, |cloud, cx| cloud.preview(records, cx));
        }

        /// The mods of the open modpack.
        pub fn mods(&self, cx: &App) -> Option<Entity<ModsTab>> {
            self.view.mods(cx)
        }

        /// Unfolds or folds the Quadrant Sync panel of the open Details.
        pub fn toggle_sync_panel(&mut self, cx: &mut Context<Self>) {
            if let Some(panel) = self.list.read(cx).sync_panel.clone() {
                panel.update(cx, |panel, cx| panel.toggle(cx));
            }
        }

        pub fn preview_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
            self.list.update(cx, |list, cx| {
                list.search.update(cx, |search, cx| {
                    search.set_value(text.to_string(), window, cx)
                });
                list.relist(cx);
            });
        }

        /// Opens `synced` as a Quadrant Sync download whose mods are still being
        /// asked about. Nothing is asked of the providers.
        pub fn preview_shared(
            &mut self,
            synced: &SyncedModpack,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let Ok(modpack) = synced.to_installed(&synced.name) else {
                return;
            };
            ModCatalog::global(cx).update(cx, |catalog, _| catalog.preview_pending(&modpack));
            self.open_shared(modpack, Origin::Cloud(synced.link()), window, cx);
        }

        /// Asks about installing `synced` as its download button would. Nothing
        /// is installed.
        pub fn preview_install_review(
            &mut self,
            synced: &SyncedModpack,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let Ok(modpack) = synced.to_installed(&synced.name) else {
                return;
            };
            let review = Review::of(&modpack.mods, &Default::default());
            let op = Op::Install {
                modpack: Box::new(modpack),
                link: Some(synced.link()),
            };
            install::confirm(op, &synced.name, review, window, cx);
        }

        /// Shows `name` as exporting, or nothing running with `None`. Nothing is
        /// exported.
        pub fn preview_exporting(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
            let op = name.map(|name| Op::Export {
                name: name.to_string(),
                to: PathBuf::new(),
            });
            InFlight::global(cx).update(cx, |ops, cx| ops.preview(op, cx));
        }

        /// Opens `modpack`'s Prism Launcher menu, as a click on its button does,
        /// or closes the open one.
        pub fn preview_prism_menu(&mut self, modpack: Option<&str>, cx: &mut Context<Self>) {
            let modpack = modpack.map(|name| Shown::Local(name.to_string()));
            let prism = self.list.read(cx).cards.prism.clone();
            prism.update(cx, |menus, cx| match modpack {
                #[cfg(feature = "launcher")]
                Some(modpack) => menus.preview(modpack, Vec::new(), cx),
                modpack => menus.set_open(modpack, cx),
            });
        }
    }
}

#[cfg(all(feature = "launcher", feature = "screenshot"))]
mod play {
    use gpui::{App, Context, Entity, Window};
    use quadrant_core::launcher::destinations::Destination;
    use quadrant_host::launcher::InstanceInfo;

    use super::super::{ModpacksPage, View, list::Shown, menu};
    use crate::pages::instances::{self, GamePage};

    impl ModpacksPage {
        /// Opens the arrow's menu of the modpack, or else of the instance.
        pub fn preview_start_menu(
            &mut self,
            pack: Option<&str>,
            instance: &str,
            destinations: Vec<Destination>,
            cx: &mut Context<Self>,
        ) {
            let shown = match pack {
                Some(pack) => Shown::Local(pack.to_string()),
                None => Shown::Own(instance.to_string()),
            };
            let prism = self.list.read(cx).cards.prism.clone();
            prism.update(cx, |menus, cx| menus.preview(shown, destinations, cx));
        }

        pub fn preview_minecraft_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            instances::create(window, cx);
        }

        /// Unfolds or folds the launch options of the open entry.
        pub fn toggle_launch_options(&mut self, cx: &mut Context<Self>) {
            if let View::Entry { view, .. } = &self.view
                && let Some(settings) = view.read(cx).settings()
            {
                settings.update(cx, |settings, cx| settings.toggle_launch_options(cx));
            }
        }

        /// The settings of the open entry, once they are shown.
        pub fn game_settings(&self, cx: &App) -> Option<Entity<GamePage>> {
            let View::Entry { view, .. } = &self.view else {
                return None;
            };
            view.read(cx).settings()
        }

        pub fn preview_change(&mut self, pack: &str, window: &mut Window, cx: &mut Context<Self>) {
            instances::choose_worlds(pack.into(), window, cx);
        }

        pub fn preview_delete_pack(
            &mut self,
            pack: &str,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            menu::delete(pack.into(), window, cx);
        }

        /// Asks about deleting the instance, or the worlds of the modpack `pack`
        /// that it holds.
        pub fn preview_delete(
            &mut self,
            info: &InstanceInfo,
            pack: Option<&str>,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            instances::delete(info, pack.map(str::to_string), window, cx);
        }

        pub fn preview_export(
            &mut self,
            info: &InstanceInfo,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            instances::export(&info.instance, window, cx);
        }
    }
}
