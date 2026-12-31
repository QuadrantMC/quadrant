//! What the cards have while the launcher is shown: when each entry was played,
//! everywhere it is applied, and the main button that plays it. A Minecraft
//! without a modpack only has a card then.

use std::{cell::RefCell, sync::Arc};

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Styled as _, div,
};
use quadrant_core::{
    entries::{EntryKey, order::Order},
    events::GameEnd,
    launcher::instance::Instance,
    models::LocalModpack,
};
use quadrant_host::launcher::{InstanceInfo, InstanceState};

use super::{
    cards::{At, Cards, OpenMods, Parts, about, buttons, id, large_buttons, large_card, opens},
    cards::{outlined, row, sync_badge, with_icon},
    cloud::CloudPack,
    entry::Tab,
    list::{ModpackList, Shown},
    main_button::{self, Subject},
    menu::instance_menu,
    places::{self, in_words},
};
use crate::{
    arrangement::Arrangement,
    game_crash::{CrashId, CrashNote, Place},
    i18n::{t, t_with},
    instances::{
        Instances,
        entries::{Doing, Entry, doing},
        mismatch, play,
    },
    pages::{
        entry_icon::{Size, beside, entry_icon},
        last_played,
        pack_ui::{self, local_facts, muted, sync_dates},
        time_played,
    },
    theme::Tone,
    widgets,
};

/// The facts of an entry, then when it was played `last`, or for how long it was if `game` is
/// its last one, in a list that is ordered by that.
fn with_played(
    at: At,
    facts: &str,
    plays: bool,
    last: Option<DateTime<Utc>>,
    game: Option<&Instance>,
    cx: &mut App,
) -> String {
    let crashed = game.is_some_and(|game| has_crashed(game.id(), cx));
    let by_time =
        !matches!(at, At::Page) && Arrangement::global(cx).read(cx).order() == Order::TimePlayed;
    let time = game.and_then(|game| time_played(game.seconds_played));
    let played = match time.filter(|_| by_time) {
        _ if plays => t("playingNow"),
        _ if crashed => t("runCrashed"),
        Some(time) => t_with("playedFor", &[("time", &time)]),
        None => last_played(last),
    };
    format!("{facts} · {played}")
}

fn is_running(info: &InstanceInfo) -> bool {
    matches!(info.state, InstanceState::Running { .. })
}

/// Whether the last game that was seen of the instance `id` crashed.
fn has_crashed(id: &str, cx: &mut App) -> bool {
    let end = Instances::global(cx).read(cx).last_end(id);
    end.is_some_and(GameEnd::is_crash)
}

/// The note about the last crash that the large card showed, with the instance
/// and when that was played.
#[derive(Default)]
pub(super) struct LastCrash(RefCell<Option<(Game, Entity<CrashNote>)>>);

type Game = (String, Option<DateTime<Utc>>);

impl LastCrash {
    /// Says why the last game of `instance` crashed, if it did.
    fn note(&self, instance: &Instance, cx: &mut App) -> Option<AnyElement> {
        let mut shown = self.0.borrow_mut();
        if !has_crashed(instance.id(), cx) {
            *shown = None;
            return None;
        }
        let game = (instance.id().to_string(), instance.last_played);
        let note = match shown.take_if(|(of, _)| *of == game) {
            Some((_, note)) => note,
            None => CrashNote::new(CrashId::last(instance.id()), Place::List, cx),
        };
        *shown = Some((game, note.clone()));
        Some(note.into_any_element())
    }
}

/// What the card of this instance is known by.
pub fn own_item(id: &str) -> SharedString {
    self::id("own", id)
}

/// What the page of an entry says of it, and the buttons beside that.
pub struct Head {
    pub about: Div,
    pub buttons: Vec<AnyElement>,
    pub activity: Option<AnyElement>,
}

impl Cards {
    pub(super) fn shown_parts(
        &self,
        at: At,
        modpack: &Arc<LocalModpack>,
        cx: &mut Context<ModpackList>,
    ) -> Parts {
        let name = &modpack.name;
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let entry = instances.entry_for(name);
        let here = match doing(&entry, instances.all()) {
            Doing::Here(info) => Some(info),
            _ => None,
        };
        let plays = instances.played_with(name);
        let has_settings = plays.is_some() && matches!(at, At::OnTop(_));
        // Another modpack that shares the instance may have been played last.
        let plays = plays.filter(|info| info.modpack.as_ref() == Some(name));
        let last = instances.last_played(name);
        let game = plays.map(|info| info.instance.clone());
        let plays = here.is_some_and(is_running);
        let activity = here.and_then(|info| play::activity_line(info, cx));
        let shared = match &entry {
            Entry::Pack(entry) => in_words(&entry.shared_with),
            Entry::Own(_) => None,
        };
        let shared = shared.map(|names| t_with("sharedWith", &[("names", &names)]));
        let facts = with_played(at, &local_facts(modpack), plays, last, game.as_ref(), cx);
        let crash = game.filter(|_| matches!(at, At::OnTop(_)) && activity.is_none());
        let crash = crash.and_then(|game| self.crash.note(&game, cx));
        let applied = places::applied_line(modpack, self.prism.read(cx));
        let subject = Subject::Pack(modpack.clone());
        let main = main_button::split(&subject, at, &self.prism, cx);
        Parts {
            facts,
            lines: applied.into_iter().chain(shared).collect(),
            main: Some(main.into_any_element()),
            settings: has_settings.then(|| settings_button(Shown::Local(name.clone()), cx)),
            activity: activity.or(crash),
        }
    }

    /// The card of an instance without a modpack: a row, or the large one.
    pub fn own(
        &self,
        place: usize,
        info: &InstanceInfo,
        large: bool,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let item = own_item(info.instance.id());
        self.opening(item, |cx| self.draw_own(place, info, large, cx), cx)
    }

    fn own_parts(&self, at: At, info: &InstanceInfo, cx: &mut Context<ModpackList>) -> Parts {
        let facts = mismatch::facts(&info.instance);
        let runs = info.modpack.as_ref();
        let runs = runs.map(|pack| t_with("runsModsOf", &[("name", pack)]));
        let subject = Subject::Own(Box::new(info.clone()));
        let main = main_button::split(&subject, at, &self.prism, cx);
        let activity = play::activity_line(info, cx);
        let crash = matches!(at, At::OnTop(_)) && activity.is_none();
        let crash = crash.then(|| self.crash.note(&info.instance, cx)).flatten();
        Parts {
            facts: with_played(
                at,
                &facts,
                is_running(info),
                info.instance.last_played,
                Some(&info.instance),
                cx,
            ),
            lines: runs.into_iter().collect(),
            main: Some(main.into_any_element()),
            settings: matches!(at, At::OnTop(_)).then(|| {
                let shown = Shown::Own(info.instance.id().to_string());
                settings_button(shown, cx)
            }),
            activity: activity.or(crash),
        }
    }

    fn draw_own(
        &self,
        place: usize,
        info: &InstanceInfo,
        large: bool,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let (name, id) = (&info.instance.name, info.instance.id());
        let at = if large { At::OnTop } else { At::Row }(place);
        let parts = self.own_parts(at, info, cx);
        let menu = instance_menu(at, info, cx);
        let shown = Shown::Own(id.to_string());
        let open = move || OpenMods::Entry(shown.clone(), Tab::Worlds);
        if large {
            let details_of = open.clone();
            let details = widgets::pill_button("open-entry", Tone::Primary, t("details"), None, cx)
                .debug_selector(|| "open-entry".into())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(details_of())));
            let about = pack_ui::about(name, parts.facts, [], parts.lines);
            let icon = entry_icon(&EntryKey::own(id), name, Size::Large, cx);
            let card = large_card()
                .child(beside(icon, about, Size::Large))
                .children(parts.activity.map(|line| div().pt_3().child(line)))
                .child(
                    large_buttons()
                        .children(parts.main)
                        .child(details)
                        .children(parts.settings)
                        .child(menu),
                );
            let card = opens(card.id("large-card"), name, cx, open);
            return outlined("on-top", card);
        }
        let about = about(name, None, parts.facts).children(parts.lines.into_iter().map(muted));
        let about = with_icon(&EntryKey::own(id), name, about, cx);
        let row = row(
            own_item(id),
            about,
            buttons().children(parts.main).child(menu),
        )
        .debug_selector(move || format!("entry-{place}"));
        opens(row, name, cx, open)
            .children(parts.activity)
            .into_any_element()
    }

    /// The head of the page of a modpack, whose copy in Quadrant Sync is
    /// `cloud`.
    pub fn pack_head(
        &self,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        cx: &mut Context<ModpackList>,
    ) -> Head {
        let parts = self.shown_parts(At::Page, modpack, cx);
        let menu = self
            .local_menu(At::Page, modpack, cloud, cx)
            .into_any_element();
        let badge = cloud.map(|cloud| sync_badge(modpack, cloud));
        let dates = sync_dates(modpack, cloud.map(|cloud| cloud.record.synced_at()));
        let lines = dates.into_iter().chain(parts.lines);
        let about = pack_ui::about(&modpack.name, parts.facts, badge, lines);
        let key = EntryKey::pack(&modpack.name);
        let icon = entry_icon(&key, &modpack.name, Size::Large, cx);
        Head {
            about: beside(icon, about, Size::Large),
            buttons: parts.main.into_iter().chain([menu]).collect(),
            activity: parts.activity,
        }
    }

    pub fn own_head(&self, info: &InstanceInfo, cx: &mut Context<ModpackList>) -> Head {
        let parts = self.own_parts(At::Page, info, cx);
        let menu = instance_menu(At::Page, info, cx).into_any_element();
        let name = &info.instance.name;
        let about = pack_ui::about(name, parts.facts, [], parts.lines);
        let icon = entry_icon(&EntryKey::own(info.instance.id()), name, Size::Large, cx);
        Head {
            about: beside(icon, about, Size::Large),
            buttons: parts.main.into_iter().chain([menu]).collect(),
            activity: parts.activity,
        }
    }
}

/// Opens how the game of the entry `shown` starts.
fn settings_button(shown: Shown, cx: &mut Context<ModpackList>) -> AnyElement {
    let label = t("gameSettings");
    widgets::pill_button("open-game-settings", Tone::Neutral, label, None, cx)
        .debug_selector(|| "open-game-settings".into())
        .on_click(cx.listener(move |_, _, _, cx| {
            cx.emit(OpenMods::Entry(shown.clone(), Tab::GameSettings));
        }))
        .into_any_element()
}
