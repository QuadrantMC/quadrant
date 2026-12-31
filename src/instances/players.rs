//! The Minecraft accounts that can play, for whatever starts a game.
//!
//! The page of the accounts reads them for itself, with what is wrong with each.
//! Here are only those that are ready to be chosen. Without the server they are
//! the ones who have played on this computer. After them come the names that the
//! user made up to play offline with, while there is an account.

use gpui::{App, AppContext as _, Context, Entity, Global, SharedString};
use quadrant_core::{account::minecraft::skin_image, events::HostEvent};
use quadrant_host::QuadrantHost;
use uuid::Uuid;

use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::t_with,
    launcher,
    loadable::Reload,
    pages::minecraft::{HEAD_SCALE, Picture},
    prefs::Prefs,
};

#[derive(Clone, PartialEq, Eq)]
struct Found {
    uuid: Uuid,
    name: String,
    /// Whether they have played online on this computer.
    plays_offline: bool,
    is_made_up: bool,
    head: Option<skin_image::Picture>,
}

pub struct Player {
    pub uuid: Uuid,
    name: String,
    pub plays_offline: bool,
    /// A name that is no account and only ever plays offline.
    pub is_made_up: bool,
    /// Once this computer saw their skin.
    pub head: Option<Picture>,
}

pub struct Players {
    /// The one of the default account first.
    all: Vec<Player>,
    /// What they are made of.
    found: Vec<Found>,
    /// Whether the server said so, which knows of all of them.
    are_all: bool,
    reading: Reload,
}

struct GlobalPlayers(Entity<Players>);

impl Global for GlobalPlayers {}

impl Players {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(players) = cx.try_global::<GlobalPlayers>() {
            return players.0.clone();
        }
        let players = cx.new(|cx| {
            launcher::observe(cx, |this: &mut Self, cx| this.refresh(cx));
            let events = HostEvents::global(cx);
            cx.subscribe(&events, |this, _, event, cx| {
                if matches!(event, HostEvent::AccountChanged) {
                    this.refresh(cx);
                }
            })
            .detach();
            let mut this = Self {
                all: Vec::new(),
                found: Vec::new(),
                are_all: false,
                reading: Reload::default(),
            };
            this.start_read(cx);
            this
        });
        cx.set_global(GlobalPlayers(players.clone()));
        players
    }

    /// Something the app did may have changed the accounts.
    pub fn changed(cx: &mut App) {
        if let Some(players) = cx.try_global::<GlobalPlayers>() {
            let players = players.0.clone();
            players.update(cx, |players, cx| players.refresh(cx));
        }
    }

    pub fn all(&self) -> &[Player] {
        &self.all
    }

    /// Whether there are no others, as far as the server knew.
    pub fn are_all(&self) -> bool {
        self.are_all
    }

    /// Who plays where `chosen` is the instance's own account.
    pub fn playing(&self, chosen: Option<Uuid>) -> Option<&Player> {
        match chosen {
            Some(chosen) => self.all.iter().find(|player| player.uuid == chosen),
            None => self.all.first(),
        }
    }

    /// The name of the player at `index`, or in streamer mode their number.
    pub fn name(&self, index: usize, cx: &App) -> SharedString {
        if Prefs::global(cx).streamer_mode {
            let number = (index + 1).to_string();
            t_with("hiddenAccount", &[("number", &number)])
        } else {
            self.all[index].name.clone().into()
        }
    }

    /// Reads them again. A read asked for while one runs follows it.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.reading.ask() {
            self.start_read(cx);
        }
    }

    fn start_read(&mut self, cx: &mut Context<Self>) {
        if !launcher::can_play(cx) {
            return self.show(Vec::new(), false, cx);
        }
        let backend = Backend::global(cx);
        // Those on this computer are there at once.
        let near = self.all.is_empty().then(|| {
            backend.run(cx, |host| async move {
                Ok(
                    tokio::task::spawn_blocking(move || with_names(on_this_computer(&host), &host))
                        .await?,
                )
            })
        });
        let task = backend.run(cx, read);
        self.reading.start(cx.spawn(async move |this, cx| {
            if let Some(near) = near
                && let Ok(near) = near.await
            {
                let _ = this.update(cx, |this, cx| this.show(near, false, cx));
            }
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((found, are_all)) => this.show(found, are_all, cx),
                    Err(error) => log::warn!("Couldn't read who can play: {error:#}"),
                }
                if this.reading.landed() {
                    this.start_read(cx);
                }
            });
        }));
    }

    /// Shows these as if they were connected. Each says whether they have played
    /// online here.
    #[cfg(feature = "screenshot")]
    pub fn preview(&mut self, players: &[(&str, bool)], cx: &mut Context<Self>) {
        self.reading = Reload::default();
        let players = players.iter().enumerate();
        let found = players.map(|(at, (name, plays_offline))| Found {
            uuid: Uuid::from_u128(at as u128),
            name: name.to_string(),
            plays_offline: *plays_offline,
            is_made_up: false,
            head: (at < 2).then(|| crate::pages::minecraft::sample_head(at + 1)),
        });
        self.show(found.collect(), true, cx);
    }

    fn show(&mut self, found: Vec<Found>, are_all: bool, cx: &mut Context<Self>) {
        if found == self.found && are_all == self.are_all {
            return;
        }
        self.are_all = are_all;
        let shown = found.iter().map(|found| Player {
            uuid: found.uuid,
            name: found.name.clone(),
            plays_offline: found.plays_offline,
            is_made_up: found.is_made_up,
            head: (found.head.as_ref()).map(|head| Picture::new(head, HEAD_SCALE)),
        });
        let old = std::mem::replace(&mut self.all, shown.collect());
        for head in old.into_iter().filter_map(|player| player.head) {
            head.forget(cx);
        }
        self.found = found;
        cx.notify();
    }
}

fn on_this_computer(host: &QuadrantHost) -> Vec<Found> {
    let minecraft = host.minecraft();
    let players = minecraft.offline_players().into_iter();
    let found = players.map(|player| Found {
        head: minecraft.head(player.uuid),
        uuid: player.uuid,
        name: player.name,
        plays_offline: true,
        is_made_up: false,
    });
    found.collect()
}

/// `accounts`, and after them the made-up names, which can't play without one.
fn with_names(mut accounts: Vec<Found>, host: &QuadrantHost) -> Vec<Found> {
    if accounts.is_empty() {
        return accounts;
    }
    let names = host.minecraft().offline_names().unwrap_or_else(|error| {
        log::warn!("Couldn't read the names to play offline with: {error}");
        Vec::new()
    });
    accounts.extend(names.into_iter().map(|player| Found {
        uuid: player.uuid,
        name: player.name,
        plays_offline: true,
        is_made_up: true,
        head: None,
    }));
    accounts
}

async fn read(host: QuadrantHost) -> anyhow::Result<(Vec<Found>, bool)> {
    let status = host.minecraft().status().await;
    let found = tokio::task::spawn_blocking(move || {
        let here = on_this_computer(&host);
        let Ok(status) = status.inspect_err(|error| {
            log::info!("Only those who have played on this computer can be chosen: {error}");
        }) else {
            return (with_names(here, &host), false);
        };
        let connections = status
            .accounts
            .into_iter()
            .map(|account| account.connection);
        let found = connections.filter_map(|connection| {
            let uuid = connection.uuid?;
            Some(Found {
                uuid,
                name: connection.name?,
                plays_offline: here.iter().any(|player| player.uuid == uuid),
                is_made_up: false,
                head: host.minecraft().head(uuid),
            })
        });
        (with_names(found.collect(), &host), true)
    });
    Ok(found.await?)
}
