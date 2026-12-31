//! How the user arranged the list of modpacks and Minecrafts: its order, its
//! groups and the icons in it, read once for everything that shows them.
//!
//! The rules are in [`quadrant_core::entries`]. A change is made to the copy
//! here at once and then to the settings. The host changes them too, as the
//! entries are renamed, copied, deleted and brought back, so whatever reads the
//! modpacks or the instances again has these read again first.

use std::{path::PathBuf, sync::Arc};

use gpui::{App, AppContext as _, Context, Entity, Global};
use quadrant_core::{
    entries::{
        EntryKey,
        groups::Groups,
        icons::{EntryIcon, Icon, Icons},
        order::Order,
    },
    settings::Values,
};

use crate::{
    backend::Backend,
    i18n::describe,
    loadable::Reload,
    snackbar::{self, SnackbarKind},
};

pub struct Arrangement {
    /// The settings with the changes that aren't saved yet.
    values: Values,
    order: Order,
    groups: Arc<Groups>,
    icons: Icons,
    pictures: PathBuf,
    were_read: bool,
    reading: Reload,
    /// How many changes were made, and how many of them aren't saved yet.
    changes: usize,
    unsaved: usize,
}

struct GlobalArrangement(Entity<Arrangement>);

impl Global for GlobalArrangement {}

impl Arrangement {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(arrangement) = cx.try_global::<GlobalArrangement>() {
            return arrangement.0.clone();
        }
        let pictures = Backend::global(cx).pictures();
        let arrangement = cx.new(|cx| {
            let mut this = Self {
                values: Values::new(),
                order: Order::default(),
                groups: Arc::default(),
                icons: Icons::default(),
                pictures,
                were_read: false,
                reading: Reload::default(),
                changes: 0,
                unsaved: 0,
            };
            this.start_read(cx);
            this
        });
        cx.set_global(GlobalArrangement(arrangement.clone()));
        arrangement
    }

    /// The host may have changed it.
    pub fn changed(cx: &mut App) {
        Self::global(cx).update(cx, |this, cx| this.refresh(cx));
    }

    /// Whether it is known yet, so that nothing moves once it is.
    pub fn were_read(&self) -> bool {
        self.were_read
    }

    pub fn order(&self) -> Order {
        self.order
    }

    pub fn groups(&self) -> &Arc<Groups> {
        &self.groups
    }

    pub fn icon(&self, key: &EntryKey) -> &EntryIcon {
        self.icons.of(key)
    }

    /// The folder of the pictures that the user chose.
    pub fn pictures(&self) -> &PathBuf {
        &self.pictures
    }

    pub fn set_order(order: Order, cx: &mut App) {
        Self::change(cx, move |values| order.write(values));
    }

    pub fn choose_icon(key: EntryKey, chosen: Option<Icon>, cx: &mut App) {
        Self::change(cx, move |values| {
            let mut icons = Icons::read(values);
            icons.choose(&key, chosen.clone());
            icons.write(values);
        });
    }

    pub fn change_groups(cx: &mut App, change: impl Fn(&mut Groups) + Send + 'static) {
        Self::change(cx, move |values| {
            let mut groups = Groups::read(values);
            change(&mut groups);
            groups.write(values);
        });
    }

    fn change(cx: &mut App, change: impl Fn(&mut Values) + Send + 'static) {
        Self::global(cx).update(cx, |this, cx| {
            let mut values = this.values.clone();
            change(&mut values);
            this.show(values, cx);
            this.changes += 1;
            this.unsaved += 1;
            let task = Backend::global(cx).change_settings(cx, change);
            cx.spawn(async move |this, cx| {
                let saved = task.await;
                let _ = this.update(cx, |this, cx| {
                    this.unsaved -= 1;
                    if let Err(error) = saved {
                        snackbar::show(cx, SnackbarKind::Error, describe(error));
                    }
                    if this.unsaved == 0 {
                        this.refresh(cx);
                    }
                });
            })
            .detach();
        });
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.reading.ask() {
            self.start_read(cx);
        }
    }

    fn start_read(&mut self, cx: &mut Context<Self>) {
        let changes = self.changes;
        let task = Backend::global(cx).run(cx, |host| async move { host.config_values() });
        self.reading.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                // The end of the last change has it read again.
                let is_current = this.unsaved == 0 && this.changes == changes;
                match result {
                    Ok(values) if is_current => this.show(values, cx),
                    Ok(_) => {}
                    Err(error) => log::warn!("Couldn't read how the list is arranged: {error:#}"),
                }
                if !std::mem::replace(&mut this.were_read, true) {
                    cx.notify();
                }
                if this.reading.landed() {
                    this.start_read(cx);
                }
            });
        }));
    }

    fn show(&mut self, values: Values, cx: &mut Context<Self>) {
        let (order, groups, icons) = (
            Order::read(&values),
            Groups::read(&values),
            Icons::read(&values),
        );
        self.values = values;
        if order == self.order && groups == *self.groups && icons == self.icons {
            return;
        }
        (self.order, self.groups, self.icons) = (order, Arc::new(groups), icons);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::test_app;

    #[gpui::test]
    fn changes_are_saved_in_the_order_they_were_made(cx: &mut TestAppContext) {
        const LAST: usize = 100;
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        let alpha = EntryKey::pack("Alpha");
        let arrangement = cx.update(|_, cx| {
            let key = alpha.clone();
            Arrangement::change_groups(cx, move |groups| groups.put(&key, Some("0")));
            for n in 0..LAST {
                let (from, to) = (n.to_string(), (n + 1).to_string());
                Arrangement::change_groups(cx, move |groups| groups.rename(&from, &to));
            }
            Arrangement::global(cx)
        });
        test_app::wait_for(&mut cx, "the changes to be saved", |cx| {
            arrangement.read_with(cx, |this, _| this.unsaved == 0 && !this.reading.runs())
        });
        let group = |groups: &Groups| groups.of(&alpha).map(str::to_string);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let saved = Groups::read(&host.config_values().unwrap());
        assert_eq!(group(&saved), Some(LAST.to_string()));
        let shown = arrangement.read_with(&cx, |this, _| group(this.groups()));
        assert_eq!(shown, group(&saved));
    }
}
