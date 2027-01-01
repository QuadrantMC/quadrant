//! One local modpack with its mods, where no page of its own has them: the
//! Current modpack page shows the applied pack in it, and a pack's Details on
//! the Apply page opens it. What the pack is stands over its [`ModsTab`] and
//! scrolls away with the mods.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use gpui::{
    AnyView, App, AppContext as _, Context, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Styled as _, WeakEntity, Window, div,
};
use quadrant_core::models::LocalModpack;

use crate::{
    assets::MdIcon,
    i18n::t,
    local_packs::LocalPacks,
    pages::{
        entry_tabs::mods::ModsTab,
        notes,
        pack_ui::{
            Back, Badge, about, back_button, facts, header_bar, header_notes, sync_dates,
            unreadable_notice,
        },
    },
    theme::Tone,
    widgets,
};

/// Where else a pack is, as the list says too.
#[derive(Clone, Default, PartialEq)]
pub struct Elsewhere {
    /// When its Quadrant Sync copy was synced, if it has one.
    pub synced_at: Option<DateTime<Utc>>,
    /// Who shares that copy, and what can be done with it.
    pub sync_panel: Option<AnyView>,
    /// The Prism Launcher instances it is applied to, in a sentence.
    pub prism: Option<SharedString>,
}

/// What the header says of `modpack`, and in Details also where `elsewhere` it
/// is.
fn details(
    modpack: &LocalModpack,
    elsewhere: Option<&Elsewhere>,
    cx: &App,
) -> impl IntoElement + use<> {
    let in_sync = elsewhere.and_then(|elsewhere| elsewhere.synced_at);
    let synced = match elsewhere {
        Some(_) => in_sync.is_some(),
        None => modpack.synced_at().is_some(),
    };
    let badges = [
        (modpack.is_applied, Badge::Applied),
        (elsewhere.is_some(), Badge::Local),
        (synced, Badge::Synced),
    ];
    let badges = badges
        .into_iter()
        .filter(|(has, _)| *has)
        .map(|(_, badge)| badge.element());
    let prism = elsewhere.and_then(|elsewhere| elsewhere.prism.clone());
    about(
        &modpack.name,
        facts(modpack.mod_loader, &modpack.version, Some(&modpack.mods)),
        badges,
        sync_dates(modpack, in_sync).into_iter().chain(prism),
    )
    .children(notes::on_page(modpack, cx))
}

pub struct ModpackView {
    modpack: Arc<LocalModpack>,
    /// Where else the pack is, in Details.
    elsewhere: Option<Elsewhere>,
    mods: Entity<ModsTab>,
}

impl EventEmitter<Back> for ModpackView {}

impl ModpackView {
    /// Follows its pack's manifest in [`LocalPacks`] for as long as it lives.
    pub fn new(
        modpack: Arc<LocalModpack>,
        elsewhere: Option<Elsewhere>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mods = cx.new(|cx| ModsTab::new(modpack.name.clone(), window, cx));
        Self::with_mods(modpack, mods, elsewhere, cx)
    }

    /// With the view of the mods that another page had.
    pub fn with_mods(
        modpack: Arc<LocalModpack>,
        mods: Entity<ModsTab>,
        elsewhere: Option<Elsewhere>,
        cx: &mut Context<Self>,
    ) -> Self {
        let packs = LocalPacks::global(cx);
        cx.observe(&packs, |this, packs, cx| {
            if let Some(modpack) = packs.read(cx).named(&this.modpack.name)
                && !Arc::ptr_eq(modpack, &this.modpack)
            {
                this.modpack = modpack.clone();
                cx.notify();
            }
        })
        .detach();
        let panel = elsewhere.as_ref().and_then(|it| it.sync_panel.clone());
        let page = cx.entity().downgrade();
        let top = cx.new(|_| Top(page)).into();
        mods.update(cx, |mods, cx| {
            mods.show_sync_panel(panel, cx);
            mods.set_top(top, cx);
        });
        Self {
            modpack,
            elsewhere,
            mods,
        }
    }

    pub fn modpack(&self) -> &Arc<LocalModpack> {
        &self.modpack
    }

    pub fn mods(&self) -> &Entity<ModsTab> {
        &self.mods
    }

    pub fn show_elsewhere(&mut self, elsewhere: Elsewhere, cx: &mut Context<Self>) {
        if self.elsewhere.as_ref() == Some(&elsewhere) {
            return;
        }
        let panel = elsewhere.sync_panel.clone();
        self.mods
            .update(cx, |mods, cx| mods.show_sync_panel(panel, cx));
        self.elsewhere = Some(elsewhere);
        cx.notify();
    }

    pub fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.mods
            .update(cx, |mods, cx| mods.focus_search(window, cx));
    }
}

/// What the pack is, over its mods.
struct Top(WeakEntity<ModpackView>);

impl Render for Top {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = self.0.update(cx, |page, cx| page.render_header(cx)).ok();
        div().px_4().pt_4().children(header)
    }
}

impl ModpackView {
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let elsewhere = self.elsewhere.as_ref();
        let back = elsewhere
            .is_some()
            .then(|| back_button("backToModpacks", cx));
        // Once there is one, its own button changes it.
        let write = self.modpack.notes.pack.is_empty().then(|| {
            let name = self.modpack.name.clone();
            let size = widgets::Round::Toolbar;
            widgets::round_button("write-note", Tone::Control, MdIcon::Label, size, cx)
                .debug_selector(|| "write-note".into())
                .accessibility_label(t("noteAndTags"))
                .tooltip(t("noteAndTags"))
                .on_click(move |_, window, cx| notes::open(&name, None, window, cx))
        });
        header_bar(back, details(&self.modpack, elsewhere, cx), write)
            .debug_selector(|| "pack-header".into())
            .children(header_notes(unreadable_notice(&self.modpack)))
    }
}

impl Render for ModpackView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child(self.mods.clone())
    }
}
