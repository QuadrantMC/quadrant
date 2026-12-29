//! The dialog that makes an instance.

use std::rc::Rc;

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window,
    div, rems,
};
use gpui_component::{input::InputState, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    launcher::{
        instance::{InstanceLoader, LoaderVersion, NewInstance},
        loaders::OFFERED,
        options::InstanceOptions,
    },
    models::{LocalModpack, ModLoader, stated_version},
};

use super::{
    dialogs::{self, close_when_done},
    game::{Game, GameForm},
    ui,
};
use crate::{
    app,
    dialog::{Ask, Ready},
    i18n::t,
    instances::{Op, Outcome},
    local_packs::LocalPacks,
    ops::InFlight,
    pages::Page,
    route::Route,
    widgets::{Choice, Picker},
};

pub struct CreateForm {
    name: Entity<InputState>,
    pub(super) game: Entity<GameForm>,
    modpack: Picker<Option<String>>,
    chosen_pack: Option<String>,
    scroll: ScrollHandle,
}

impl CreateForm {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let game = cx.new(|cx| GameForm::new(None, window, cx));
        // The name it gets by itself follows the version.
        cx.observe(&game, |_, _, cx| cx.notify()).detach();
        let packs = LocalPacks::global(cx);
        let packs = packs.read(cx).listed();
        let choices = std::iter::once(Choice::translated("noModpack", None))
            .chain(packs.map(|pack| Choice::new(pack.name.clone(), Some(pack.name.clone()))))
            .collect();
        let this = cx.weak_entity();
        let modpack = Picker::searchable(
            choices,
            &None,
            move |pack, cx| {
                let _ = this.update(cx, |this, cx| this.choose_pack(pack, cx));
            },
            window,
            cx,
        );
        Self {
            name: cx.new(|cx| InputState::new(window, cx)),
            game,
            modpack,
            chosen_pack: None,
            scroll: ScrollHandle::new(),
        }
    }

    /// The game the modpack is made for is chosen with it.
    fn choose_pack(&mut self, pack: Option<String>, cx: &mut Context<Self>) {
        let packs = LocalPacks::global(cx);
        let game = pack
            .as_ref()
            .and_then(|name| game_of(packs.read(cx).named(name)?));
        if let Some(game) = game {
            self.game.update(cx, |form, cx| form.choose(game, cx));
        }
        self.chosen_pack = pack;
        cx.notify();
    }

    /// The name it gets while none is typed.
    fn suggested_name(&self, cx: &App) -> String {
        let game = self.game.read(cx);
        self.chosen_pack
            .clone()
            .unwrap_or_else(|| game.suggested_name())
    }

    fn read(&self, cx: &App) -> Option<Op> {
        let typed = self.name.read(cx).value();
        let name = if typed.trim().is_empty() {
            dialogs::name(&self.suggested_name(cx))?
        } else {
            dialogs::name(&typed)?
        };
        let game = self.game.read(cx).chosen()?;
        Some(Op::Create {
            new: Box::new(NewInstance {
                name,
                minecraft_version: game.minecraft_version,
                loader: game.loader,
                options: InstanceOptions::default(),
            }),
            modpack: self.chosen_pack.clone(),
        })
    }
}

/// What `pack` is made for, unless it doesn't say or no loader for it can be
/// installed.
fn game_of(pack: &LocalModpack) -> Option<Game> {
    let loader = match pack.mod_loader {
        ModLoader::Unknown => None,
        kind if OFFERED.contains(&kind) => Some(InstanceLoader {
            kind,
            version: LoaderVersion::Latest,
        }),
        _ => return None,
    };
    Some(Game {
        minecraft_version: stated_version(&pack.version)?.to_string(),
        loader,
    })
}

impl Render for CreateForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let suggested = self.suggested_name(cx);
        self.name.update(cx, |name, cx| {
            name.set_placeholder(suggested, window, cx);
        });
        let modpack = self.modpack.field().debug_selector(|| "modpack".into());
        // The heading and the buttons stay in a small window.
        let room = window.viewport_size().height - rems(15.).to_pixels(window.rem_size());
        div()
            .relative()
            .child(
                div()
                    .id("create-form")
                    .max_h(room.max(rems(10.).to_pixels(window.rem_size())))
                    .track_scroll(&self.scroll)
                    .overflow_y_scroll()
                    .child(
                        v_flex()
                            .pr_3()
                            .gap_4()
                            .child(
                                v_flex()
                                    .gap_2()
                                    .child(
                                        ui::columns()
                                            .child(ui::text_field(
                                                "instance-name",
                                                "name",
                                                &self.name,
                                            ))
                                            .child(ui::field(t("modpackOptional"), modpack)),
                                    )
                                    .child(ui::hint(t("modpackOptionalHint"))),
                            )
                            .child(self.game.clone()),
                    ),
            )
            .vertical_scrollbar(&self.scroll)
    }
}

/// Opens the dialog, and the new instance once it is there.
pub fn open(window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| CreateForm::new(window, cx));
    open_with(form, window, cx);
}

fn open_with(form: Entity<CreateForm>, window: &mut Window, cx: &mut App) {
    let shown = form.clone();
    let read = Rc::new(move |cx: &App| form.read(cx).read(cx));
    let ready = {
        let read = read.clone();
        move |cx: &App| {
            if InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Create { .. })) {
                Ready::Working
            } else if read(cx).is_some() {
                Ready::Yes
            } else {
                Ready::No
            }
        }
    };
    let create = move |dialog, window: &mut Window, cx: &mut App| {
        let Some(op) = read(cx) else { return };
        let done = close_when_done(dialog, window, |outcome, window, cx| {
            if let Outcome::Made(id) = outcome {
                show(id.clone(), window, cx);
            }
        });
        InFlight::start_then(op, done, cx);
    };
    Ask::new(t("createInstanceTitle"), t("createInstanceConfirm")).open_form(
        move |_, _| shown.clone(),
        ready,
        create,
        window,
        cx,
    );
}

/// Opens the instance's own part of the page.
fn show(id: String, window: &mut Window, cx: &mut App) {
    window.defer(cx, move |window, cx| {
        let Some(app) = app::in_window(window, cx) else {
            return;
        };
        app.update(cx, |app, cx| {
            if let Page::Instances(page) = app.page(Route::Instances, window, cx) {
                page.update(cx, |page, cx| page.open(id, window, cx));
            }
        });
    });
}
