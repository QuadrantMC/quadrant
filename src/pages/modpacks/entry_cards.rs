//! What the cards have while the launcher is shown: when each entry was played,
//! everywhere it is applied, and the main button that plays it. A Minecraft
//! without a modpack only has a card then.

use std::sync::Arc;

use chrono::{DateTime, Utc};
use gpui::{
    Anchor, AnyElement, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, div,
};
use quadrant_core::models::LocalModpack;
use quadrant_host::launcher::{InstanceInfo, InstanceState};

use super::{
    cards::{Cards, OpenMods, Parts, about, buttons, id, large_buttons, large_card, opens},
    cards::{outlined, row},
    list::ModpackList,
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
        pack_ui::{self, local_facts, muted},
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

fn anchor(large: bool) -> Anchor {
    match large {
        true => Anchor::TopLeft,
        false => Anchor::TopRight,
    }
}

impl Cards {
    pub(super) fn shown_parts(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        large: bool,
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
        // Another modpack that shares the instance may have been played last.
        let plays = instances.played_with(name);
        let plays = plays.filter(|info| info.modpack.as_ref() == Some(name));
        let played = plays.and_then(|info| info.instance.last_played);
        let facts = with_played(&local_facts(modpack), here.is_some_and(is_running), played);
        let activity = here.and_then(play::activity_line);
        let shared = match &entry {
            Entry::Pack(entry) => in_words(&entry.shared_with),
            Entry::Own(_) => None,
        };
        let shared = shared.map(|names| t_with("sharedWith", &[("names", &names)]));
        let applied = places::applied_line(modpack, self.prism.read(cx));
        let subject = Subject::Pack(modpack.clone());
        let main = main_button::split(&subject, place, &self.prism, anchor(large), cx);
        Parts {
            facts,
            lines: applied.into_iter().chain(shared).collect(),
            main: Some(main.into_any_element()),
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

    fn draw_own(
        &self,
        place: usize,
        info: &InstanceInfo,
        large: bool,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let (name, id) = (&info.instance.name, info.instance.id().to_string());
        let facts = mismatch::facts(&info.instance);
        let facts = with_played(&facts, is_running(info), info.instance.last_played);
        let runs = info.modpack.as_ref();
        let runs = runs.map(|pack| t_with("runsModsOf", &[("name", pack)]));
        let subject = Subject::Own(Box::new(info.clone()));
        let main = main_button::split(&subject, place, &self.prism, anchor(large), cx);
        let menu = instance_menu(place, info, large, cx);
        let activity = play::activity_line(info);
        if large {
            let details = {
                let id = id.clone();
                widgets::pill_button("open-entry", Tone::Primary, t("details"), None, cx)
                    .debug_selector(|| "open-entry".into())
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(OpenMods::Instance(id.clone()))),
                    )
            };
            let card = large_card()
                .child(pack_ui::about(name, facts, [], runs))
                .children(activity.map(|line| div().pt_3().child(line)))
                .child(large_buttons().child(main).child(details).child(menu));
            return outlined("on-top", card);
        }
        let about = about(name, None, facts).children(runs.map(muted));
        let row = row(own_item(&id), about, buttons().child(main).child(menu))
            .debug_selector(move || format!("entry-{place}"));
        opens(row, name, cx, move || OpenMods::Instance(id.clone()))
            .children(activity)
            .into_any_element()
    }
}
