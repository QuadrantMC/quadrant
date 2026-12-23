//! What only screenshot mode asks of the page: states that otherwise take an
//! account, a slow provider or a running export.

use std::path::PathBuf;

use gpui::{Context, Window};
use quadrant_core::account::quadrant_sync::SyncedModpack;

use super::{ModpacksPage, Op, SyncTarget, View, details::SharedPack, review::Review};
use crate::{loadable::Reload, mod_catalog::ModCatalog};

impl ModpacksPage {
    /// Shows `records` as the account's Quadrant Sync packs. The answer to a
    /// request already made is dropped.
    pub fn preview_synced(&mut self, records: Vec<SyncedModpack>, cx: &mut Context<Self>) {
        self.synced_listing = Reload::default();
        self.show_synced(Ok(records));
        cx.notify();
    }

    pub fn preview_search(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |input, cx| {
            input.set_value(text.to_string(), window, cx)
        });
        self.rows_stale = true;
        cx.notify();
    }

    /// Opens `synced` as a Quadrant Sync download whose mods are still being
    /// asked about. Nothing is asked of the providers.
    pub fn preview_shared(&mut self, synced: &SyncedModpack, cx: &mut Context<Self>) {
        let Ok(modpack) = synced.to_installed(&synced.name) else {
            return;
        };
        let shared = SharedPack::new(modpack, Some(SyncTarget::of(synced)));
        let keys = shared.keys().to_vec();
        ModCatalog::global(cx).update(cx, |catalog, _| catalog.preview_pending(keys));
        self.show(View::Shared(Box::new(shared)), cx);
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
            sync: Some(SyncTarget::of(synced)),
        };
        self.confirm_install(op, &synced.name, review, window, cx);
    }

    /// Shows `name` as exporting, or nothing running with `None`. Nothing is
    /// exported.
    pub fn preview_exporting(&mut self, name: Option<&str>, cx: &mut Context<Self>) {
        self.running = name
            .map(|name| Op::Export {
                name: name.to_string(),
                to: PathBuf::new(),
            })
            .into_iter()
            .collect();
        cx.notify();
    }

    /// Opens `modpack`'s Prism Launcher menu, as a click on its button does,
    /// or closes the open one.
    pub fn preview_prism_menu(&mut self, modpack: Option<&str>, cx: &mut Context<Self>) {
        let modpack = modpack.map(str::to_string);
        self.prism
            .update(cx, |menus, cx| menus.set_open(modpack, cx));
    }
}
