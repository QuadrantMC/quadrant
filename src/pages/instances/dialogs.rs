//! What is asked before an instance is renamed, duplicated, deleted or given
//! a modpack.

use gpui::{
    App, AppContext as _, Entity, InteractiveElement as _, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{WindowExt as _, dialog::DialogId, input::InputState, v_flex};
use quadrant_core::{launcher::instance::Instance, models::LocalModpack};
use quadrant_host::launcher::InstanceInfo;

use super::ui;
use crate::{
    backend::Backend,
    dialog::{Ask, Ready},
    i18n::{t, t_count, t_with},
    instances::{self, Change, Instances, Op, Outcome, entries::Entry, mismatch},
    ops::InFlight,
    pages::{modpacks::in_words, pack_ui::local_facts},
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

/// Asks for a name, with `now` typed already, and hands it to `then`.
fn ask_name(
    ask: Ask,
    now: String,
    then: impl Fn(String, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let input = cx.new(|cx| InputState::new(window, cx).default_value(now));
    let (typed, chosen) = (input.clone(), input.clone());
    let read = |input: &Entity<InputState>, cx: &App| name(&input.read(cx).value());
    ask.open_form(
        move |_, _| ui::text_field("instance-name", "name", &input),
        move |cx| match read(&typed, cx) {
            Some(_) => Ready::Yes,
            None => Ready::No,
        },
        move |dialog, window, cx| {
            if let Some(name) = read(&chosen, cx) {
                window.close_dialog_by_id(dialog, cx);
                then(name, cx);
            }
        },
        window,
        cx,
    );
}

pub fn rename(instance: &Instance, window: &mut Window, cx: &mut App) {
    let id = instance.id().to_string();
    let rename = move |name, cx: &mut App| {
        let change = Change::Name(name);
        let id = id.clone();
        Instances::change(Op::Edit { id, change }, cx);
    };
    let ask = Ask::new(t("renameInstance"), t("rename")).of_launcher();
    ask_name(ask, instance.name.clone(), rename, window, cx);
}

pub fn duplicate(instance: &Instance, window: &mut Window, cx: &mut App) {
    let id = instance.id().to_string();
    let duplicate = move |name, cx: &mut App| {
        let id = id.clone();
        InFlight::start(Op::Duplicate { id, name }, cx);
    };
    let name = t_with("copyOf", &[("name", &instance.name)]);
    let name = name.chars().take(MAX_NAME).collect();
    let ask = Ask::new(t("duplicateInstance"), t("duplicate")).of_launcher();
    ask_name(ask, name, duplicate, window, cx);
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
        |host| async move { host.launcher().worlds(&id) }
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
    /// The other modpacks that lose the worlds too.
    shared: Option<String>,
}

impl Deleted {
    fn of(info: &InstanceInfo, pack: Option<String>, cx: &mut App) -> Self {
        let Some(pack) = pack else {
            return Self {
                title: t_with("deleteInstanceTitle", &[("name", &info.instance.name)]),
                confirm: t("deleteInstance"),
                text: t("deleteInstanceText"),
                stays: info.modpack.clone(),
                shared: None,
            };
        };
        let instances = Instances::global(cx);
        let shared = match instances.read(cx).entry_for(&pack) {
            Entry::Pack(entry) => in_words(&entry.shared_with),
            Entry::Own(_) => None,
        };
        Self {
            title: t_with("deleteWorldsTitle", &[("name", &pack)]),
            confirm: t("deleteWorlds"),
            text: t("deleteWorldsText"),
            stays: Some(pack),
            shared,
        }
    }

    fn ask(self, id: String, worlds: Vec<String>, window: &mut Window, cx: &mut App) {
        let stays = self.stays;
        let stays = stays.map(|pack| t_with("deleteInstanceModpackStays", &[("name", &pack)]));
        let shared = self.shared;
        let shared = shared.map(|names| t_with("deleteWorldsShared", &[("names", &names)]));
        let body = move |_: &mut Window, _: &mut App| {
            v_flex()
                .gap_4()
                .when(!worlds.is_empty(), |this| {
                    this.child(
                        div()
                            .debug_selector(|| "lost-worlds".into())
                            .child(widgets::warning_box(lost_worlds(&worlds))),
                    )
                })
                .children(shared.clone().map(|shared| {
                    div()
                        .debug_selector(|| "lost-for-others".into())
                        .child(widgets::warning_box(shared))
                }))
                .child(self.text.clone())
                .children(stays.clone().map(ui::hint))
        };
        Ask::destructive(self.title, self.confirm)
            .of_launcher()
            .open(
                body,
                move |_, cx| {
                    InFlight::start(Op::Delete(id), cx);
                },
                window,
                cx,
            );
    }
}

/// Gives the instance the modpack `pack`. When that is made for another game,
/// asks whether to change the instance's to it.
pub fn apply_modpack(instance: &Instance, pack: &LocalModpack, window: &mut Window, cx: &mut App) {
    let op = |take_game| Op::ApplyModpack {
        id: instance.id().to_string(),
        pack: pack.name.clone(),
        take_game,
    };
    let loader = instance.loader.as_ref().map(|loader| loader.kind);
    let same = pack.version == instance.minecraft_version && Some(pack.mod_loader) == loader;
    if same {
        InFlight::start(op(false), cx);
        return;
    }
    let text = mismatch::text(&pack.name, &local_facts(pack), instance);
    let (take, keep) = (op(true), op(false));
    let then = move |takes, _: &mut Window, cx: &mut App| {
        let op = if takes { &take } else { &keep };
        InFlight::start(op.clone(), cx);
    };
    mismatch::ask(text, &pack.version, instance, then, window, cx);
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
