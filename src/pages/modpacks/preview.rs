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

#[cfg(all(feature = "launcher", feature = "screenshot"))]
pub use pictures::Dialog;

#[cfg(feature = "screenshot")]
mod pictures {
    use std::sync::Arc;

    use gpui::{App, Context, Entity, Window};
    use quadrant_core::{account::quadrant_sync::SyncedModpack, models::LocalModpack};

    use super::super::{
        ModpacksPage, Op, Shown, View, details::Origin, duplicate, groups, install, look,
        manage::Manage, review::Review,
    };
    #[cfg(feature = "launcher")]
    use super::super::{entry::Tab, server};
    use crate::{
        mod_catalog::ModCatalog,
        ops::InFlight,
        pages::{entry_tabs::mods::ModsTab, notes},
    };
    #[cfg(feature = "launcher")]
    use quadrant_core::models::InstalledModpack;

    #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
    #[derive(Clone, Copy)]
    pub enum Dialog {
        Look,
        Group,
        Duplicate,
        #[cfg(feature = "launcher")]
        Server,
        #[cfg(feature = "launcher")]
        Share,
    }

    impl ModpacksPage {
        /// Shows `records` as the account's Quadrant Sync packs. The answer to a
        /// request already made is dropped.
        pub fn preview_synced(&mut self, records: Vec<SyncedModpack>, cx: &mut Context<Self>) {
            let cloud = self.list.read(cx).cloud.clone();
            cloud.update(cx, |cloud, cx| cloud.preview(records, cx));
        }

        pub fn write_note(
            &mut self,
            modpack: &str,
            of_mod: Option<notes::OfMod>,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            notes::open(modpack, of_mod, window, cx);
        }

        /// Opens the Manage tab of the open modpack.
        pub fn open_manage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
            match &self.view {
                View::Details { view, .. } => {
                    view.update(cx, |view, cx| view.show_manage(window, cx));
                }
                #[cfg(feature = "launcher")]
                View::Entry { view, .. } => {
                    view.update(cx, |view, cx| view.show_tab(Tab::Manage, window, cx));
                }
                View::List | View::Shared { .. } => {}
            }
        }

        /// What the Manage tab of the open modpack shows.
        pub fn manage(&self, cx: &App) -> Option<Entity<Manage>> {
            match &self.view {
                View::Details { view, .. } => view.read(cx).manage(),
                #[cfg(feature = "launcher")]
                View::Entry { view, .. } => view.read(cx).manage(),
                View::List | View::Shared { .. } => None,
            }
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

        /// Opens `modpack` as if it came from a code. Nothing is asked of the
        /// providers.
        #[cfg(feature = "launcher")]
        pub fn preview_received(
            &mut self,
            modpack: &LocalModpack,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            let modpack = InstalledModpack::from(modpack.clone());
            ModCatalog::global(cx).update(cx, |catalog, _| catalog.preview_pending(&modpack));
            self.open_shared(modpack, Origin::Share("123456".into()), window, cx);
        }

        /// Opens the dialog about `modpack` that `what` names.
        #[cfg_attr(not(feature = "launcher"), expect(dead_code))]
        pub fn preview_dialog(
            &mut self,
            what: Dialog,
            modpack: Arc<LocalModpack>,
            window: &mut Window,
            cx: &mut Context<Self>,
        ) {
            #[cfg(feature = "launcher")]
            let (name, tied) = (modpack.name.clone(), modpack.server.clone());
            #[cfg(feature = "launcher")]
            match (what, tied) {
                (Dialog::Server, _) => return server::choose(&modpack, window, cx),
                (Dialog::Share, Some(tied)) => {
                    return server::ask_to_share(name, tied, window, cx);
                }
                _ => {}
            }
            let of = look::Of::Pack(modpack);
            match what {
                Dialog::Look => look::open(of, window, cx),
                Dialog::Group => groups::choose(of.key(), window, cx),
                Dialog::Duplicate => duplicate::open(of, window, cx),
                #[cfg(feature = "launcher")]
                Dialog::Server | Dialog::Share => {}
            }
        }

        /// Deletes the modpack `name` as its menu does, without asking.
        #[cfg(feature = "launcher")]
        pub fn preview_deletion(&mut self, name: &str, cx: &mut Context<Self>) {
            InFlight::start(Op::Delete(name.to_string()), cx);
        }

        /// Shows `name` as being shared, or nothing running with `None`. Nothing
        /// is shared.
        pub fn preview_sharing(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
            let op = name.map(|name| Op::Share {
                name: name.to_string(),
                with_server: false,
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
    use crate::pages::{
        Target, export,
        instances::{self, GamePage},
    };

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
            export::open(Target::of_instance(info.instance.id(), cx), window, cx);
        }
    }
}
