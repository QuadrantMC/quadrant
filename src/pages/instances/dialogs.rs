//! What is asked before an instance is deleted, and what its name may be.

use gpui::{App, InteractiveElement as _, ParentElement as _, SharedString, Styled as _, Window};
use gpui_component::{WindowExt as _, dialog::DialogId, v_flex};
use quadrant_core::error::ErrorCode;
use quadrant_host::launcher::InstanceInfo;

use super::{choose::players, ui};
use crate::{
    backend::Backend,
    dialog::Ask,
    i18n::{t, t_count, t_with},
    instances::{self, Instances, Op, Outcome},
    ops::InFlight,
    pages::modpacks::in_words,
    widgets,
};

/// How long a name may be, as the host has it.
const MAX_NAME: usize = 100;

/// `typed` as a name, if it can be one.
pub fn name(typed: &str) -> Option<String> {
    let name = typed.trim();
    let fits = !name.is_empty() && name.chars().count() <= MAX_NAME;
    (fits && !name.contains(char::is_control)).then(|| name.to_string())
}

/// How many worlds are named before the rest is counted.
const NAMED_WORLDS: usize = 5;

/// What is lost with `worlds`.
pub fn lost_worlds(worlds: &[String]) -> SharedString {
    let named: Vec<_> = worlds.iter().take(NAMED_WORLDS).cloned().collect();
    let mut names = named.join(", ");
    if let Some(more @ 1..) = worlds.len().checked_sub(NAMED_WORLDS) {
        names.push(' ');
        names.push_str(&t_count("andMore", more, &[]));
    }
    t_count("deleteInstanceWorlds", worlds.len(), &[("names", &names)])
}

/// Looks for the instance's worlds, then asks whether to delete it with them.
/// `pack` is the modpack whose worlds they are, if it is asked for that.
pub fn delete(info: &InstanceInfo, pack: Option<String>, window: &mut Window, cx: &mut App) {
    let id = info.instance.id().to_string();
    let task = Backend::global(cx).run(cx, {
        let id = id.clone();
        |host| async move { host.launcher().lost_worlds(&id) }
    });
    let deleted = Deleted::of(info, pack, cx);
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let worlds = task.await;
        let _ = handle.update(cx, |_, window, cx| match worlds {
            Ok(worlds) => deleted.ask(id, worlds, window, cx),
            Err(error) => instances::fail(error, cx),
        });
    })
    .detach();
}

/// What is said before an instance is deleted.
struct Deleted {
    title: SharedString,
    confirm: SharedString,
    text: SharedString,
    /// The modpack that stays.
    stays: Option<String>,
    /// The modpack whose worlds they are, and the others that lose them.
    asked_for: Option<String>,
    others: Vec<String>,
}

impl Deleted {
    fn of(info: &InstanceInfo, pack: Option<String>, cx: &mut App) -> Self {
        let instances = Instances::global(cx);
        let others = players(info.instance.id(), pack.as_deref(), instances.read(cx));
        let Some(pack) = pack else {
            return Self {
                title: t_with("deleteInstanceTitle", &[("name", &info.instance.name)]),
                confirm: t("delete"),
                text: t("deleteInstanceText"),
                stays: info.modpack.clone(),
                asked_for: None,
                others,
            };
        };
        Self {
            title: t_with("deleteWorldsTitle", &[("name", &pack)]),
            confirm: t("deleteWorlds"),
            text: t("deleteWorldsText"),
            stays: Some(pack.clone()),
            asked_for: Some(pack),
            others,
        }
    }

    /// `worlds` are those that are lost, if that is known.
    fn ask(self, id: String, worlds: Option<Vec<String>>, window: &mut Window, cx: &mut App) {
        let stays = self.stays;
        let stays = stays.map(|pack| t_with("deleteInstanceModpackStays", &[("name", &pack)]));
        let shared = in_words(&self.others);
        let shared = shared.map(|names| t_with("deleteWorldsShared", &[("names", &names)]));
        let packs: Vec<_> = self.asked_for.into_iter().chain(self.others).collect();
        let body = move |_: &mut Window, _: &mut App| {
            v_flex()
                .gap_3()
                .child(self.text.clone())
                .children(stays.clone().map(ui::hint))
        };
        let notes = move |_: &App| {
            let lost = match &worlds {
                None => Some(widgets::note(t("deleteInstanceWorldsUnread"))),
                Some(worlds) if worlds.is_empty() => None,
                Some(worlds) => Some(widgets::note_of_names(lost_worlds(worlds))),
            };
            let lost = lost.map(|lost| lost.debug_selector(|| "lost-worlds".into()));
            let shared = shared.clone().map(|shared| {
                widgets::note_of_names(shared).debug_selector(|| "lost-for-others".into())
            });
            lost.into_iter().chain(shared).collect()
        };
        Ask::destructive(self.title, self.confirm)
            .of_launcher()
            .notes(notes)
            .open(
                body,
                move |_, cx| {
                    if !InFlight::start(Op::Delete { id, packs }, cx) {
                        instances::fail(ErrorCode::Busy.into(), cx);
                    }
                },
                window,
                cx,
            );
    }
}

/// Closes `dialog` once the op it started worked.
pub fn close_when_done(
    dialog: DialogId,
    window: &Window,
    then: impl FnOnce(&Outcome, &mut Window, &mut App) + 'static,
) -> impl FnOnce(&Result<Outcome, SharedString>, &mut App) + 'static {
    let handle = window.window_handle();
    move |result, cx| {
        if let Ok(outcome) = result {
            let _ = handle.update(cx, |_, window, cx| {
                window.close_dialog_by_id(dialog, cx);
                then(outcome, window, cx);
            });
        }
    }
}
