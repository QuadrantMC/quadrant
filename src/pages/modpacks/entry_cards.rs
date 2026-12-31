//! What the cards have while the launcher is shown: when each entry was played,
//! everywhere it is applied, and the main button that plays it. A Minecraft
//! without a modpack only has a card then.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use gpui::{
    AnyElement, Context, Div, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, div,
};
use quadrant_core::models::LocalModpack;
use quadrant_host::launcher::{InstanceInfo, InstanceState};

use super::{
    cards::{At, Cards, OpenMods, Parts, about, buttons, id, large_buttons, large_card, opens},
    cards::{outlined, row, sync_badge},
    cloud::CloudPack,
    entry::Tab,
    list::{ModpackList, Shown},
    main_button::{self, Subject},
    menu::instance_menu,
    places::{self, in_words},
};
use crate::{
    i18n::{t, t_with},
    instances::{
        Instances,
        entries::{Doing, Entry, doing},
        mismatch, play,
    },
    pages::{
        last_played,
        pack_ui::{self, local_facts, muted, sync_dates},
    },
    theme::Tone,
    widgets,
};

/// The facts of an entry, then when it was played.
fn with_played(facts: &str, plays: bool, at: Option<DateTime<Utc>>) -> String {
    let played = if plays {
        t("playingNow")
    } else {
        last_played(at)
    };
    format!("{facts} · {played}")
}

fn is_running(info: &InstanceInfo) -> bool {
    matches!(info.state, InstanceState::Running { .. })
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
        let played = plays.and_then(|info| info.instance.last_played);
        let facts = with_played(&local_facts(modpack), here.is_some_and(is_running), played);
        let activity = here.and_then(|info| play::activity_line(info, cx));
        let shared = match &entry {
            Entry::Pack(entry) => in_words(&entry.shared_with),
            Entry::Own(_) => None,
        };
        let shared = shared.map(|names| t_with("sharedWith", &[("names", &names)]));
        let applied = places::applied_line(modpack, self.prism.read(cx));
        let subject = Subject::Pack(modpack.clone());
        let main = main_button::split(&subject, at, &self.prism, cx);
        Parts {
            facts,
            lines: applied.into_iter().chain(shared).collect(),
            main: Some(main.into_any_element()),
            settings: has_settings.then(|| settings_button(Shown::Local(name.clone()), cx)),
            activity,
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
        Parts {
            facts: with_played(&facts, is_running(info), info.instance.last_played),
            lines: runs.into_iter().collect(),
            main: Some(main.into_any_element()),
            settings: matches!(at, At::OnTop(_)).then(|| {
                let shown = Shown::Own(info.instance.id().to_string());
                settings_button(shown, cx)
            }),
            activity: play::activity_line(info, cx),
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
            let card = large_card()
                .child(pack_ui::about(name, parts.facts, [], parts.lines))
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
        Head {
            about: pack_ui::about(&modpack.name, parts.facts, badge, lines),
            buttons: parts.main.into_iter().chain([menu]).collect(),
            activity: parts.activity,
        }
    }

    pub fn own_head(&self, info: &InstanceInfo, cx: &mut Context<ModpackList>) -> Head {
        let parts = self.own_parts(At::Page, info, cx);
        let menu = instance_menu(At::Page, info, cx).into_any_element();
        Head {
            about: pack_ui::about(&info.instance.name, parts.facts, [], parts.lines),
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
