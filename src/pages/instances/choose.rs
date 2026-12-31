//! The dialog that asks which worlds and settings a modpack is played with: its
//! own, or those of something else, which it then shares.

use gpui::{
    App, AppContext as _, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Window,
};
use gpui_component::v_flex;
use quadrant_core::error::ErrorCode;

use super::ui;
use crate::{
    dialog::Ask,
    i18n::{t, t_with},
    instances::{
        self, Instances, Op,
        entries::{Entry, PackEntry},
        mismatch,
    },
    ops::{InFlight, Op as _},
    pages::modpacks::in_words,
    snackbar::{self, SnackbarKind},
    widgets::{Choice, Picker},
};

#[derive(Clone, Debug, PartialEq)]
enum Worlds {
    /// Only for this modpack: those it has, or new ones if it shared them.
    Own,
    /// New ones, in place of its own or although some can't be read.
    New,
    /// Those of the instance with this id.
    Of(String),
}

struct Chooser {
    entry: PackEntry,
    worlds: Picker<Worlds>,
    chosen: Worlds,
}

/// The modpacks other than `but` that are played with the instance `id`.
fn players(id: &str, but: &str, instances: &Instances) -> Vec<String> {
    let entries = instances.entries().iter();
    let players = entries.filter_map(|entry| match entry {
        Entry::Pack(entry) if entry.plays.as_deref() == Some(id) && entry.pack != but => {
            Some(entry.pack.clone())
        }
        _ => None,
    });
    players.collect()
}

impl Chooser {
    fn new(entry: PackEntry, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let has_own = entry.plays.is_some() && entry.shared_with.is_empty();
        // Until it is known that it has none, Play makes none.
        let may_have = entry.plays.is_none() && instances.doubt().is_some();
        let new = (has_own || may_have).then(|| Choice::translated("newWorlds", Worlds::New));
        let others = instances.all().iter().map(|info| info.instance.clone());
        let others = others.filter(|instance| entry.plays.as_deref() != Some(instance.id()));
        let others = others.map(|instance| {
            let players = in_words(&players(instance.id(), &entry.pack, instances));
            let name = players.unwrap_or_else(|| instance.name.clone());
            let title = format!("{name} ({})", mismatch::facts(&instance));
            Choice::new(title, Worlds::Of(instance.id().to_string()))
        });
        let choices = std::iter::once(Choice::translated("onlyThisModpack", Worlds::Own))
            .chain(new)
            .chain(others)
            .collect();
        let this = cx.weak_entity();
        let choose = move |chosen, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.chosen = chosen;
                cx.notify();
            });
        };
        let chosen = Worlds::Own;
        Self {
            worlds: Picker::searchable(choices, &chosen, choose, window, cx),
            entry,
            chosen,
        }
    }

    /// What the choice does.
    fn hint(&self, cx: &mut App) -> SharedString {
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let pack = self.entry.pack.as_str();
        let shared = in_words(&self.entry.shared_with);
        // The worlds that nobody plays with any more have an entry of their own.
        let old = self.entry.plays.as_ref().filter(|_| shared.is_none());
        let old = old.and_then(|id| instances.get(id));
        let old = old.map(|info| t_with("oldWorldsStay", &[("name", &info.instance.name)]));
        let with_old = |text: SharedString| match &old {
            Some(old) => format!("{text} {old}").into(),
            None => text,
        };
        match &self.chosen {
            Worlds::Own => match shared {
                Some(names) => t_with("ownWorldsSharedHint", &[("name", pack), ("names", &names)]),
                None => {
                    let doubt = self.entry.plays.is_none().then(|| instances.doubt());
                    doubt.flatten().unwrap_or_else(|| t("ownWorldsHint"))
                }
            },
            Worlds::New => with_old(t("newWorldsHint")),
            Worlds::Of(id) => {
                let players = in_words(&players(id, pack, instances));
                with_old(match players {
                    Some(names) => t_with("takesWorldsHint", &[("name", pack), ("names", &names)]),
                    None => t_with("takesOwnWorldsHint", &[("name", pack)]),
                })
            }
        }
    }

    fn confirm(&self, cx: &mut App) {
        let pack = self.entry.pack.clone();
        let started = match &self.chosen {
            Worlds::Own if self.entry.shared_with.is_empty() => true,
            // Bound to none, it would be played with another that has its mods.
            Worlds::Own | Worlds::New => {
                let new = Op::PlaceModpack {
                    pack,
                    to: None,
                    take_game: false,
                    bind: Some(true),
                };
                InFlight::start(new, cx)
            }
            Worlds::Of(id) => share(pack, id.clone(), cx),
        };
        if !started {
            instances::fail(ErrorCode::Busy.into(), cx);
        }
    }
}

/// Has the modpack `pack` played with the instance `id`, as those are that are
/// played with it already. Answers whether that could start.
fn share(pack: String, id: String, cx: &mut App) -> bool {
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let players = players(&id, &pack, instances);
    let info = instances.get(&id);
    let keep = info.and_then(|info| {
        let mut players = players.iter();
        players.find(|player| !info.instance.is_bound_to(player))
    });
    let bind = Op::Bind {
        pack: pack.clone(),
        to: id,
        keep: keep.cloned(),
    };
    let then = move |result: &Result<_, SharedString>, cx: &mut App| {
        if result.is_ok()
            && let Some(names) = in_words(&players)
        {
            let text = t_with("sharesWorldsNow", &[("name", &pack), ("names", &names)]);
            snackbar::show(cx, SnackbarKind::Saved, text);
        }
    };
    InFlight::start_then(bind, then, cx)
}

/// Whether something that runs gives the modpack `pack` other worlds, so that
/// none can be chosen now.
pub fn is_changing(pack: &str, cx: &App) -> bool {
    let change = Op::PlaceModpack {
        pack: pack.to_string(),
        to: None,
        take_game: false,
        bind: Some(true),
    };
    InFlight::<Op>::is_any(cx, |running| change.waits_for(running))
}

impl Render for Chooser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hint = self.hint(cx);
        let picker = self.worlds.field();
        v_flex()
            .gap_2()
            .child(picker.debug_selector(|| "choose-worlds".into()))
            .child(ui::hint(hint).debug_selector(|| "worlds-hint".into()))
    }
}

/// Asks which worlds and settings the modpack `pack` is played with.
pub fn open(pack: String, window: &mut Window, cx: &mut App) {
    let instances = Instances::global(cx);
    let Entry::Pack(entry) = instances.read(cx).entry_for(&pack) else {
        return;
    };
    let title = t_with("changeWorldsTitle", &[("name", &pack)]);
    let form = cx.new(|cx| Chooser::new(entry, window, cx));
    let shown = form.clone();
    Ask::new(title, t("change")).of_launcher().open(
        move |_, _| shown.clone(),
        move |_, cx| form.update(cx, |form, cx| form.confirm(cx)),
        window,
        cx,
    );
}
