//! What is asked before something is done to a world or a server.

use gpui::{
    App, AppContext as _, Context, Div, Entity, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, rems,
};
use gpui_component::{WindowExt as _, input::InputState, v_flex};
use quadrant_core::launcher::{
    servers::{self, Server, ServerRow},
    worlds::{World, backups::Backup, fit::WorldFit},
};

use super::{
    backups,
    op::{Act, Op},
};
use crate::{
    backend::Backend,
    dialog::{self, Ask, Ready},
    i18n::{describe, t, t_count, t_with},
    instances::Instances,
    loadable::Loadable,
    ops::InFlight,
    pages::{
        entry_tabs::ui,
        pack_ui::{field, muted},
    },
    widgets::{self, Choice, Picker},
};

fn start(of: &str, act: Act, cx: &mut App) {
    let of = of.to_string();
    InFlight::start(Op { of, act }, cx);
}

pub fn rename_world(of: String, world: &World, window: &mut Window, cx: &mut App) {
    let folder = world.folder.clone();
    let input = cx.new(|cx| InputState::new(window, cx).default_value(world.name.clone()));
    let (typed, chosen) = (input.clone(), input.clone());
    Ask::new(t("renameWorld"), t("rename"))
        .of_launcher()
        .open_form(
            move |_, _| ui::text_field("world-name", t("name"), &input),
            move |cx| match ui::name(&typed.read(cx).value()) {
                Some(_) => Ready::Yes,
                None => Ready::No,
            },
            move |dialog, window, cx| {
                if let Some(name) = ui::name(&chosen.read(cx).value()) {
                    window.close_dialog_by_id(dialog, cx);
                    let world = folder.clone();
                    start(&of, Act::Rename { world, name }, cx);
                }
            },
            window,
            cx,
        );
}

pub fn delete_world(of: String, world: &World, window: &mut Window, cx: &mut App) {
    let title = t_with("deleteWorldTitle", &[("name", &world.name)]);
    let delete = Act::Delete {
        world: world.folder.clone(),
        called: world.name.clone(),
    };
    Ask::destructive(title, t("delete")).of_launcher().open(
        dialog::text(t("deleteWorldText")),
        move |_, cx| start(&of, delete, cx),
        window,
        cx,
    );
}

/// Asks what the world of a backup is called next to the one there is.
pub fn restore_as_new(of: String, backup: &Backup, window: &mut Window, cx: &mut App) {
    let file = backup.file.clone();
    let name = t_with("backupName", &[("name", &backup.name)]);
    let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
    let (typed, chosen) = (input.clone(), input.clone());
    Ask::new(t("restoreAsNewTitle"), t("restore"))
        .of_launcher()
        .open_form(
            move |_, _| ui::text_field("world-name", t("name"), &input),
            move |cx| match ui::name(&typed.read(cx).value()) {
                Some(_) => Ready::Yes,
                None => Ready::No,
            },
            move |dialog, window, cx| {
                if let Some(name) = ui::name(&chosen.read(cx).value()) {
                    window.close_dialog_by_id(dialog, cx);
                    let backup = file.clone();
                    start(&of, Act::RestoreAsNew { backup, name }, cx);
                }
            },
            window,
            cx,
        );
}

/// Says what becomes of the world there is before a backup takes its place.
pub fn restore_in_place(of: String, backup: &Backup, window: &mut Window, cx: &mut App) {
    let title = t_with("restoreInPlaceTitle", &[("name", &backup.name)]);
    let text = t_with("restoreInPlaceText", &[("date", &backups::made(backup))]);
    let act = Act::restore_in_place(backup);
    Ask::new(title, t("restore")).of_launcher().open(
        dialog::text(text),
        move |_, cx| start(&of, act, cx),
        window,
        cx,
    );
}

pub fn remove_server(
    of: String,
    server: &Server,
    row: ServerRow,
    window: &mut Window,
    cx: &mut App,
) {
    let title = t_with("removeServerTitle", &[("name", &server.name)]);
    Ask::destructive(title, t("removeServer"))
        .of_launcher()
        .open(
            dialog::text(t("removeServerText")),
            move |_, cx| start(&of, Act::RemoveServer(row), cx),
            window,
            cx,
        );
}

/// Asks for the name and the address of a new server, or of the one on this row.
pub fn describe_server(
    of: String,
    now: Option<(Server, ServerRow)>,
    window: &mut Window,
    cx: &mut App,
) {
    let (server, row) = now.unzip();
    let (title, confirm) = match row {
        Some(_) => (t("editServer"), t("saveServer")),
        None => (t("addServerTitle"), t("addServer")),
    };
    let (name, address) = server
        .map(|server| (server.name, server.address))
        .unwrap_or_default();
    let name = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(name)
            .placeholder(t("serverNamePlaceholder"))
    });
    let address = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(address)
            .placeholder("play.example.net")
    });
    let read = |input: &Entity<InputState>, cx: &App| input.read(cx).value().trim().to_string();
    let (typed_name, typed_address) = (name.clone(), address.clone());
    let checked = address.clone();
    Ask::new(title, confirm).of_launcher().open_form(
        move |_, cx| {
            let typed = read(&address, cx);
            let wrong = servers::check_address(&typed).err();
            let wrong = wrong.filter(|_| !typed.is_empty()).map(describe);
            let problem = div().min_h(rems(1.25)).children(wrong.map(widgets::note));
            v_flex()
                .gap_4()
                .child(ui::text_field("server-name", t("serverName"), &name))
                .child(
                    v_flex()
                        .gap_1()
                        .child(ui::text_field(
                            "server-address",
                            t("quickPlayAddress"),
                            &address,
                        ))
                        .child(problem),
                )
        },
        move |cx| match servers::check_address(&read(&checked, cx)) {
            Ok(()) => Ready::Yes,
            Err(_) => Ready::No,
        },
        move |dialog, window, cx| {
            window.close_dialog_by_id(dialog, cx);
            let (name, address) = (read(&typed_name, cx), read(&typed_address, cx));
            let act = match row.clone() {
                Some(row) => Act::EditServer { row, name, address },
                None => Act::AddServer { name, address },
            };
            start(&of, act, cx);
        },
        window,
        cx,
    );
}

/// Asks where to and as what a world is copied.
pub fn copy_world(
    of: String,
    world: &World,
    window: &mut Window,
    cx: &mut App,
) -> Entity<CopyForm> {
    let title = t_with("copyWorldTitle", &[("name", &world.name)]);
    let form = cx.new(|cx| CopyForm::new(of, world.clone(), window, cx));
    let (shown, asked, confirmed) = (form.clone(), form.clone(), form.clone());
    let noted = form.clone();
    let ask = Ask::new(title, t("copyWorld")).of_launcher();
    ask.notes(move |cx| noted.read(cx).notes(cx)).open_form(
        move |_, _| shown.clone(),
        move |cx| match asked.read(cx).act(cx) {
            Some(_) => Ready::Yes,
            None => Ready::No,
        },
        move |dialog, window, cx| {
            if let Some(act) = confirmed.read(cx).act(cx) {
                window.close_dialog_by_id(dialog, cx);
                start(&confirmed.read(cx).of.clone(), act, cx);
            }
        },
        window,
        cx,
    );
    form
}

/// Where a world is copied to and how the copy is called, with what it would
/// lose there.
pub struct CopyForm {
    instances: Entity<Instances>,
    of: String,
    world: World,
    to: String,
    target: Picker<String>,
    name: Entity<InputState>,
    /// What to warn of in another game.
    pub(super) fit: Loadable<WorldFit>,
    checking: gpui::Task<()>,
}

impl CopyForm {
    fn new(of: String, world: World, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        let mut choices = Vec::new();
        for info in instances.read(cx).all() {
            let id = info.instance.id().to_string();
            let is_here = id == of;
            let choice = Choice::new(info.instance.name.clone(), id);
            // This game stands first, the others as everywhere.
            match is_here {
                true => choices.insert(0, choice.noted("copyWorldHere")),
                false => choices.push(choice),
            }
        }
        let this = cx.weak_entity();
        let handle = window.window_handle();
        let pick = move |to, cx: &mut App| {
            let this = this.clone();
            // The window is being updated.
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| this.choose(to, window, cx));
                });
            });
        };
        let name = copy_name(&world.name);
        Self {
            instances,
            target: Picker::searchable(choices, &of, pick, window, cx),
            name: cx.new(|cx| InputState::new(window, cx).default_value(name)),
            to: of.clone(),
            of,
            world,
            fit: Loadable::Idle,
            checking: gpui::Task::ready(()),
        }
    }

    pub(super) fn choose(&mut self, to: String, window: &mut Window, cx: &mut Context<Self>) {
        // A name that the user wrote stays.
        let own = |to: &str| match to == self.of {
            true => copy_name(&self.world.name),
            false => self.world.name.clone(),
        };
        if self.name.read(cx).value() == own(&self.to) {
            let name = own(&to);
            self.name
                .update(cx, |input, cx| input.set_value(name, window, cx));
        }
        self.to = to;
        self.fit = Loadable::Idle;
        if self.to != self.of {
            self.check(cx);
        }
        cx.notify();
    }

    #[cfg(feature = "screenshot")]
    pub fn preview_choose(&mut self, to: String, window: &mut Window, cx: &mut Context<Self>) {
        self.target.select(&to, window, cx);
        self.choose(to, window, cx);
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        self.fit = Loadable::Loading;
        let (of, world, to) = (self.of.clone(), self.world.folder.clone(), self.to.clone());
        let task = Backend::global(cx).run(cx, |host| async move {
            host.launcher().world_fit(&of, &world, &to).await
        });
        self.checking = cx.spawn(async move |this, cx| {
            let fit = task.await;
            let _ = this.update(cx, |this, cx| {
                this.fit = Loadable::from_result(fit);
                cx.notify();
            });
        });
    }

    fn notes(&self, cx: &App) -> Vec<Div> {
        let there = self.instances.read(cx).get(&self.to);
        let there = there.map_or("", |info| &info.instance.name);
        let warnings = match &self.fit {
            Loadable::Ready(fit) => warnings(fit, there),
            // The copy can be made all the same.
            Loadable::Failed(error) => vec![error.clone()],
            Loadable::Idle | Loadable::Loading => Vec::new(),
        };
        // They hold names, which can look like the end of a sentence.
        let warnings = warnings.into_iter();
        warnings.map(widgets::note_of_names).collect()
    }

    fn act(&self, cx: &App) -> Option<Act> {
        Some(Act::Copy {
            world: self.world.folder.clone(),
            to: self.to.clone(),
            name: ui::name(&self.name.read(cx).value())?,
        })
    }
}

/// The name of a copy that is beside its original.
fn copy_name(name: &str) -> String {
    let name = t_with("copyOf", &[("name", name)]);
    name.chars().take(ui::MAX_NAME).collect()
}

/// How many mods are named before the rest is counted.
const NAMED_MODS: usize = 5;

/// What the copy loses in the game called `there`, if anything.
pub fn warnings(fit: &WorldFit, there: &str) -> Vec<SharedString> {
    let mut warnings = Vec::new();
    if let Some(version) = &fit.newer_world {
        let values = [("name", there), ("version", version.as_str())];
        warnings.push(t_with("copyWorldNewer", &values));
    }
    if let Some(version) = &fit.older_world {
        let values = [("name", there), ("version", version.as_str())];
        warnings.push(t_with("copyWorldOlder", &values));
    }
    if !fit.missing_mods.is_empty() {
        let named = fit.missing_mods.iter().take(NAMED_MODS).cloned();
        let mut mods = named.collect::<Vec<_>>().join(", ");
        if let Some(more @ 1..) = fit.missing_mods.len().checked_sub(NAMED_MODS) {
            mods.push(' ');
            mods.push_str(&t_count("andMore", more, &[]));
        }
        let values = [("name", there), ("mods", mods.as_str())];
        warnings.push(t_with("copyWorldMods", &values));
    }
    warnings
}

impl Render for CopyForm {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let stays = match &self.fit {
            Loadable::Loading => t("copyWorldChecking"),
            _ => t("copyWorldStays"),
        };
        v_flex()
            .gap_4()
            .child(field(t("copyWorldTo"), self.target.field().max_w_full()))
            .child(ui::text_field("copy-name", t("name"), &self.name))
            .child(muted(stays))
    }
}
