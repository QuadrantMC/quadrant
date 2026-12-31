//! Brings the tab into the states its pictures show.

use gpui::{Context, SharedString, Window};
use quadrant_core::{
    models::{ModSource, ModType},
    modpacks::items::PackItem,
};

use super::{
    ModsTab, changelog,
    op::{Change, PackOp},
    unlisted::Proposal,
    versions,
};
use crate::ops::InFlight;

/// What was pressed, with the name of the mod it was pressed for.
#[derive(Clone, Copy)]
pub enum Press {
    Updates,
    /// "What's new" of an update.
    News(&'static str),
    Select(&'static [&'static str]),
    Switch(&'static str),
    Delete(&'static [&'static str]),
    ChangeVersion(&'static str),
    WhatsNew(&'static str),
}

impl ModsTab {
    fn items(&self, names: &[&str]) -> Vec<PackItem> {
        let rows = self.rows.iter();
        let named = rows.filter(|row| names.contains(&row.name.as_ref()));
        named.map(|row| row.item.clone()).collect()
    }

    pub fn press(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        let of = |tab: &Self, name| tab.items(&[name]).pop();
        match press {
            Press::Updates => self.open_updates(None, cx),
            Press::News(name) => {
                if let Some(item) = of(self, name) {
                    self.unfold_news(&item, cx);
                }
            }
            Press::Select(names) => {
                self.selection = Some(self.items(names));
                cx.notify();
            }
            Press::Switch(name) => {
                let on = self.rows.iter().find(|row| row.name == name);
                let on = on.is_some_and(|row| !self.is_on(row));
                self.switch(self.items(&[name]), on, window, cx);
            }
            Press::Delete(names) => self.delete(self.items(names), window, cx),
            Press::ChangeVersion(name) => {
                if let Some(item) = of(self, name) {
                    versions::open(self, &item, window, cx);
                }
            }
            Press::WhatsNew(name) => {
                if let Some(item) = of(self, name) {
                    changelog::open(self, &item, window, cx);
                }
            }
        }
    }

    /// Puts back what was pressed and never confirmed.
    pub fn drop_switches(&mut self, cx: &mut Context<Self>) {
        self.switching = Default::default();
        cx.notify();
    }

    pub fn find(&self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.set_value(text.to_string(), window, cx);
        });
        cx.notify();
    }

    /// Shows `file` as found to be the mod `name`, and `missing` files as
    /// missing.
    pub fn preview_found(
        &mut self,
        file: &str,
        name: impl Into<SharedString>,
        missing: usize,
        cx: &mut Context<Self>,
    ) {
        let proposal = |source: ModSource| Proposal {
            file_name: file.to_string(),
            name: SharedString::default(),
            source,
            mod_type: ModType::Mod,
            id: String::new(),
            download_url: String::new(),
        };
        let name = name.into();
        self.unlisted.proposals = [ModSource::Modrinth, ModSource::CurseForge]
            .map(|source| Proposal {
                name: name.clone(),
                ..proposal(source)
            })
            .into();
        self.missing = missing;
        cx.notify();
    }

    /// Shows the ticked updates while they are installed, each at `percent`, or
    /// at rest again without it.
    pub fn preview_updating(&mut self, percent: Option<u8>, cx: &mut Context<Self>) {
        let (items, wishes): (Vec<_>, Vec<_>) = self.updates.ticked().unzip();
        self.progress.clear();
        let mut op = None;
        if let Some(percent) = percent {
            for item in &items {
                if let PackItem::Mod { id, .. } = item {
                    self.progress.insert(id.clone(), percent);
                }
            }
            op = Some(PackOp {
                modpack: self.name.clone(),
                only_mods: self.only_mods(&items),
                items,
                change: Change::Update(wishes),
            });
        }
        InFlight::<PackOp>::global(cx).update(cx, |ops, cx| ops.preview(op, cx));
    }
}
