//! The user's favorites, read once for everything that shows a heart.
//!
//! [`quadrant_core::favorites`] says what they are. A change is made to the copy
//! here at once and then to the settings, which the command line changes too.

use std::sync::Arc;

use chrono::Utc;
use gpui::{App, AppContext as _, Context, Entity, Global};
use quadrant_core::{
    favorites::{Favorite, Favorites},
    providers::Project,
};
use tokio::sync::oneshot;

use crate::{
    backend::Backend,
    i18n::{describe, t_with},
    loadable::Reload,
    snackbar::{self, Action, SnackbarKind},
};

pub struct FavoriteStore {
    favorites: Favorites,
    were_read: bool,
    reading: Reload,
    /// How many changes were made, and how many of them aren't saved yet.
    changes: usize,
    unsaved: usize,
}

struct GlobalFavorites(Entity<FavoriteStore>);

impl Global for GlobalFavorites {}

impl FavoriteStore {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(favorites) = cx.try_global::<GlobalFavorites>() {
            return favorites.0.clone();
        }
        let favorites = cx.new(|cx| {
            let mut this = Self {
                favorites: Favorites::default(),
                were_read: false,
                reading: Reload::default(),
                changes: 0,
                unsaved: 0,
            };
            this.start_read(cx);
            this
        });
        cx.set_global(GlobalFavorites(favorites.clone()));
        favorites
    }

    /// [`Self::global`] for a view with hearts, which is drawn again as they
    /// change.
    pub fn follow<V: 'static>(cx: &mut Context<V>) -> Entity<Self> {
        let favorites = Self::global(cx);
        cx.observe(&favorites, |_, _, cx| cx.notify()).detach();
        favorites
    }

    /// Reads them again, as the command line may have changed them.
    pub fn refresh(cx: &mut App) {
        Self::global(cx).update(cx, |this, cx| {
            if this.reading.ask() {
                this.start_read(cx);
            }
        });
    }

    pub fn were_read(&self) -> bool {
        self.were_read
    }

    pub fn all(&self) -> &Favorites {
        &self.favorites
    }

    /// Whether one of `records`, which are the same project, is a favorite.
    pub fn has<'a>(&self, mut records: impl Iterator<Item = &'a Arc<Project>>) -> bool {
        records.any(|record| self.favorites.has(record))
    }

    /// Makes what `records` are a favorite, or no favorite any more.
    pub fn toggle(records: &[Arc<Project>], cx: &mut App) {
        let this = Self::global(cx);
        let before: Vec<Favorite> = {
            let all = this.read(cx).favorites.iter();
            let is_it = |it: &&Favorite| records.iter().any(|record| it.is(record));
            all.filter(is_it).cloned().collect()
        };
        let Some(first) = before.first() else {
            let added = records.first().and_then(|it| Favorite::new(it, Utc::now()));
            if let Some(added) = added {
                Self::add(vec![added], cx);
            }
            return;
        };
        let text = t_with("favoriteRemoved", &[("name", &first.name)]);
        let gone = records.to_vec();
        Self::change(cx, move |favorites| {
            gone.iter().for_each(|record| favorites.remove(record));
            Ok(())
        });
        let undo = Action::new("undo", move |_, cx| Self::add(before.clone(), cx));
        snackbar::offer(cx, SnackbarKind::Neutral, text, vec![undo]);
    }

    fn add(added: Vec<Favorite>, cx: &mut App) {
        Self::change(cx, move |favorites| {
            let mut added = added.iter().cloned();
            added.try_for_each(|favorite| favorites.add(favorite))
        });
    }

    fn change(
        cx: &mut App,
        change: impl Fn(&mut Favorites) -> anyhow::Result<()> + Send + 'static,
    ) {
        Self::global(cx).update(cx, |this, cx| {
            let mut favorites = this.favorites.clone();
            if let Err(error) = change(&mut favorites) {
                return snackbar::show(cx, SnackbarKind::Error, describe(error));
            }
            this.show(favorites, cx);
            this.changes += 1;
            this.unsaved += 1;
            let (refuse, refused) = oneshot::channel();
            let task = Backend::global(cx).change_settings(cx, move |values| {
                let mut favorites = Favorites::read(values);
                match change(&mut favorites) {
                    Ok(()) => favorites.write(values),
                    Err(error) => drop(refuse.send(error)),
                }
            });
            cx.spawn(async move |this, cx| {
                let failed = match task.await {
                    // There can be more of them than were known here.
                    Ok(()) => refused.await.ok(),
                    Err(error) => Some(error),
                };
                let _ = this.update(cx, |this, cx| {
                    this.unsaved -= 1;
                    if let Some(error) = failed {
                        snackbar::show(cx, SnackbarKind::Error, describe(error));
                    }
                    if this.unsaved == 0 && this.reading.ask() {
                        this.start_read(cx);
                    }
                });
            })
            .detach();
        });
    }

    fn start_read(&mut self, cx: &mut Context<Self>) {
        let changes = self.changes;
        let task = Backend::global(cx).run(cx, |host| async move {
            Ok(Favorites::read(&host.config_values()?))
        });
        self.reading.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                // The end of the last change has them read again.
                let is_current = this.unsaved == 0 && this.changes == changes;
                match result {
                    Ok(favorites) if is_current => this.show(favorites, cx),
                    Ok(_) => {}
                    Err(error) => log::warn!("Couldn't read the favorites: {error:#}"),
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

    fn show(&mut self, favorites: Favorites, cx: &mut Context<Self>) {
        if self.favorites != favorites {
            self.favorites = favorites;
            cx.notify();
        }
    }
}
