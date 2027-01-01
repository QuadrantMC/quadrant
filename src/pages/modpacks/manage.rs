//! The Manage tab of a modpack: what is known of it and what can be done with
//! all of it, in one place. Its parts are cards, side by side where there is
//! room. Most rows open the dialog that the list's ⋯ menu has for the same, and
//! are off for the same reasons, which they say.
//!
//! The note (`note`), the tags (`tags`) and the group (`about`) are changed right
//! here. Without the launcher there is nothing about a server.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, accesskit::Role, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    events::HostEvent,
    models::{LocalModpack, ModLoader, stated_version},
    modpacks::history::PastChange,
};
use quadrant_host::NotesPlace;

#[cfg(feature = "launcher")]
use super::server;
use super::{
    cloud::CloudList,
    compare, duplicate, form,
    look::Of,
    menu::{self, as_it_is_now, is_held, is_playing},
    moving,
    op::Op,
};
use crate::{
    arrangement::Arrangement,
    backend::Backend,
    events::HostEvents,
    i18n::{t, t_with},
    loadable::Reload,
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{
        Target, entry_icon, export,
        mod_grid::WidthProbe,
        pack_history,
        pack_ui::{changeable, muted},
    },
    session::Session,
    theme::{self, Tone},
    widgets,
};
#[cfg(feature = "launcher")]
use crate::{
    instances::{self, Instances},
    launcher,
    pages::pack_server,
};

mod about;
mod note;
mod tags;
#[cfg(test)]
mod tests;

use note::NoteEditor;
pub use note::renamed;
use tags::TagEditor;

/// What is asked of the host for the page, until something changes.
struct Asked<T> {
    known: Option<T>,
    asking: Reload,
}

impl<T> Default for Asked<T> {
    fn default() -> Self {
        Self {
            known: None,
            asking: Reload::default(),
        }
    }
}

pub struct Manage {
    name: String,
    /// What there is in Quadrant Sync to compare the modpack with.
    cloud: Entity<CloudList>,
    note: Entity<NoteEditor>,
    tags: Entity<TagEditor>,
    place: Asked<NotesPlace>,
    /// The last thing that was changed in the modpack, if anything was.
    last: Asked<Option<PastChange>>,
    width: WidthProbe,
}

/// How many cards fit side by side into this `width`.
fn columns(width: Pixels) -> usize {
    match width >= rems(44.).to_pixels(theme::rem()) {
        true => 2,
        false => 1,
    }
}

/// Why something can't be done with the modpack now.
#[derive(Clone, Copy, PartialEq)]
enum Off {
    Unreadable,
    Playing,
    WorldsBusy,
    NothingToMove,
    /// Something else is done with it, which is over in a moment.
    Busy,
}

impl Off {
    fn words(self) -> SharedString {
        t(match self {
            Self::Unreadable => "manageUnreadable",
            Self::Playing => "managePlaying",
            Self::WorldsBusy => "manageWorldsBusy",
            Self::NothingToMove => "manageNothingToMove",
            Self::Busy => "manageBusy",
        })
    }
}

/// What stands in the way of changing the modpack.
struct State {
    is_broken: bool,
    is_playing: bool,
    /// Something is done with its worlds.
    is_held: bool,
    is_empty: bool,
    /// What the page or a menu started with it.
    runs: Option<Runs>,
}

#[derive(Clone, Copy, PartialEq)]
enum Runs {
    Update,
    Duplicate,
    Delete,
    Share,
    #[cfg(feature = "launcher")]
    Server,
    Other,
}

impl State {
    fn of(modpack: &LocalModpack, cx: &mut App) -> Self {
        let name = &modpack.name;
        let runs = InFlight::<Op>::global(cx);
        let runs = runs.read(cx).iter().find_map(|op| match op {
            Op::Update { from, .. } if from == name => Some(Runs::Update),
            Op::Duplicate { of, .. } if of == name => Some(Runs::Duplicate),
            Op::Delete(running) if running == name => Some(Runs::Delete),
            Op::Share { name: running, .. } if running == name => Some(Runs::Share),
            #[cfg(feature = "launcher")]
            Op::SetServer { modpack, .. } if modpack == name => Some(Runs::Server),
            Op::Sync { modpack, .. } if modpack.name == *name => Some(Runs::Other),
            Op::Install { modpack, .. } if modpack.name == *name => Some(Runs::Other),
            Op::Apply(running) if running == name => Some(Runs::Other),
            _ => None,
        });
        Self {
            is_broken: !changeable(modpack),
            is_playing: is_playing(name, cx),
            is_held: is_held(name, cx),
            is_empty: modpack.mods.is_empty(),
            runs,
        }
    }

    fn busy(&self) -> Option<Off> {
        self.runs.map(|_| Off::Busy)
    }

    /// For what changes its manifest or reads it.
    fn changes(&self) -> Option<Off> {
        match self.is_broken {
            true => Some(Off::Unreadable),
            false => self.busy(),
        }
    }

    /// For what copies its files with its worlds.
    fn copies(&self) -> Option<Off> {
        match (self.is_broken, self.is_playing, self.is_held) {
            (true, ..) => Some(Off::Unreadable),
            (_, true, _) => Some(Off::Playing),
            (_, _, true) => Some(Off::WorldsBusy),
            _ => self.busy(),
        }
    }

    fn moves(&self) -> Option<Off> {
        match self.is_empty && !self.is_broken {
            true => Some(Off::NothingToMove),
            false => self.copies(),
        }
    }

    fn deletes(&self) -> Option<Off> {
        match self.is_playing {
            true => Some(Off::Playing),
            false => self.busy(),
        }
    }
}

/// Something to do with the modpack: what it is, what there is to know of it, and
/// a button.
struct Action {
    /// For the tests.
    name: &'static str,
    title: SharedString,
    hint: SharedString,
    label: SharedString,
    tone: Tone,
    off: Option<Off>,
    /// Whether it is done right now.
    runs: bool,
}

impl Action {
    fn new(
        name: &'static str,
        title: &'static str,
        hint: &'static str,
        label: &'static str,
    ) -> Self {
        Self {
            name,
            title: t(title),
            hint: t(hint),
            label: t(label),
            tone: Tone::Control,
            off: None,
            runs: false,
        }
    }

    fn unless(self, off: Option<Off>) -> Self {
        Self { off, ..self }
    }

    fn while_it(self, runs: bool) -> Self {
        Self { runs, ..self }
    }

    fn row(self, press: impl Fn(&mut Window, &mut App) + 'static, cx: &App) -> AnyElement {
        let Self { name, title, .. } = self;
        // "Open" alone doesn't say what.
        let label = SharedString::from(format!("{title}: {}", self.label));
        let is_off = self.off.is_some() && !self.runs;
        let button = widgets::small_pill_button(name, self.tone, self.label, None, cx)
            .debug_selector(move || name.into())
            .accessibility_label(label)
            .loading(self.runs)
            .when_some(self.off.filter(|_| is_off), |this, off| {
                this.tooltip(off.words())
            })
            .map(widgets::disabled_when(is_off))
            .on_click(move |_, window, cx| press(window, cx));
        // What is over in a moment is only said by the button, or the rows would
        // jump.
        let hint = match self.off {
            Some(off) if off != Off::Busy => off.words(),
            _ => self.hint,
        };
        row(title, muted(hint), button).into_any_element()
    }
}

/// A line of a card: what it is about, and at its end the `control`. That moves
/// below the words where both don't fit.
fn row(title: SharedString, hint: Div, control: impl IntoElement) -> Div {
    let words = v_flex()
        .flex_1()
        .flex_basis(rems(9.))
        .min_w_0()
        .child(div().font_weight(FontWeight::BOLD).child(title))
        .child(hint);
    h_flex()
        .w_full()
        .min_h_10()
        .flex_wrap()
        .gap_x_4()
        .gap_y_2()
        .child(words)
        .child(div().flex_none().max_w_full().child(control))
}

/// One part of the page under its heading, if it needs one.
fn section(
    name: &'static str,
    title: Option<&'static str>,
    rows: impl IntoIterator<Item = AnyElement>,
) -> AnyElement {
    let heading = title.map(|title| {
        widgets::heading(t(title))
            .text_lg()
            .font_weight(FontWeight::EXTRA_BOLD)
    });
    v_flex()
        .id(name)
        .debug_selector(move || name.into())
        .role(Role::Group)
        .when_some(title, |this, title| this.aria_label(t(title)))
        .w_full()
        .p_5()
        .gap_4()
        .rounded(theme::radius_card())
        .map(theme::card)
        .bg(theme::palette().surface)
        .children(heading)
        .children(rows)
        .into_any_element()
}

impl Manage {
    /// About the modpack `name`, for as long as it has that name. Without the
    /// `cloud` of a list beside it, it has its own.
    pub fn new(
        name: String,
        cloud: Option<Entity<CloudList>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let packs = LocalPacks::global(cx);
        cx.observe(&packs, |this, _, cx| this.ask(cx)).detach();
        let arrangement = Arrangement::global(cx);
        cx.observe(&arrangement, |_, _, cx| cx.notify()).detach();
        let session = Session::global(cx);
        cx.observe(&session, |this, _, cx| this.ask_place(cx))
            .detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            if let HostEvent::SettingChanged(_) | HostEvent::LibraryChanged = event {
                this.ask_place(cx);
            }
        })
        .detach();
        InFlight::<Op>::follow(cx);
        #[cfg(feature = "launcher")]
        {
            InFlight::<instances::Op>::follow(cx);
            let instances = Instances::global(cx);
            cx.observe(&instances, |_, _, cx| cx.notify()).detach();
            launcher::observe(cx, |_, cx| cx.notify());
        }
        entry_icon::follow(cx);
        // A page that starts over is dropped without being left first.
        cx.on_release(|this, cx| this.leave(cx)).detach();
        let note = NoteEditor::of(&name, window, cx);
        cx.observe(&note, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            tags: cx.new(|cx| TagEditor::new(name.clone(), window, cx)),
            name,
            cloud: cloud.unwrap_or_else(|| cx.new(CloudList::new)),
            note,
            place: Asked::default(),
            last: Asked::default(),
            width: WidthProbe::default(),
        };
        this.ask(cx);
        this
    }

    /// The page isn't seen any more.
    pub fn hidden(&self, cx: &mut Context<Self>) {
        self.leave(cx);
    }

    fn leave(&self, cx: &mut App) {
        self.tags.update(cx, |tags, cx| tags.hidden(cx));
        self.note.update(cx, |note, cx| note.hidden(cx));
    }

    fn ask(&mut self, cx: &mut Context<Self>) {
        self.ask_place(cx);
        self.ask_last(cx);
        cx.notify();
    }

    fn ask_place(&mut self, cx: &mut Context<Self>) {
        if !self.place.asking.ask() {
            return;
        }
        let name = self.name.clone();
        let place =
            Backend::global(cx).run(
                cx,
                move |host| async move { host.place_of_notes(&name, None) },
            );
        self.place.asking.start(cx.spawn(async move |this, cx| {
            let place = place.await;
            let _ = this.update(cx, |this, cx| {
                this.place.known = Some(place.unwrap_or(NotesPlace::OnlyHere));
                cx.notify();
                if this.place.asking.landed() {
                    this.ask_place(cx);
                }
            });
        }));
    }

    fn ask_last(&mut self, cx: &mut Context<Self>) {
        if !self.last.asking.ask() {
            return;
        }
        let name = self.name.clone();
        let changes =
            Backend::global(cx).run(cx, |host| async move { host.modpack_history(&name).await });
        self.last.asking.start(cx.spawn(async move |this, cx| {
            let changes = changes.await;
            let _ = this.update(cx, |this, cx| {
                // The dialog says why it can't be read.
                this.last.known = changes.ok().map(|changes| changes.into_iter().next());
                cx.notify();
                if this.last.asking.landed() {
                    this.ask_last(cx);
                }
            });
        }));
    }

    fn version(
        &self,
        modpack: &Arc<LocalModpack>,
        state: &State,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (moved, edited, name) = (modpack.clone(), modpack.clone(), self.name.clone());
        let version = match (stated_version(&modpack.version), modpack.mod_loader) {
            (None, _) => t("manageNoVersion"),
            (Some(version), ModLoader::Unknown) => format!("Minecraft {version}").into(),
            (Some(version), loader) => t_with(
                "minecraftWithLoader",
                &[("version", version), ("loader", &loader.to_string())],
            ),
        };
        let moves = Action {
            title: version,
            tone: Tone::Positive,
            ..Action::new(
                "manage-move",
                "manageVersion",
                "manageMoveHint",
                "moveEllipsis",
            )
        };
        let history = Action::new("manage-history", "historyMenu", "historyEmpty", "open");
        let history = Action {
            hint: match &self.last.known {
                Some(Some(last)) => {
                    let change = pack_history::in_words(last);
                    t_with("lastChange", &[("change", &change)])
                }
                Some(None) => t("historyEmpty"),
                None => t("manageHistoryHint"),
            },
            ..history
        };
        section(
            "manage-version",
            Some("manageVersion"),
            [
                moves.unless(state.moves()).row(
                    move |window, cx| {
                        moving::open(as_it_is_now(&moved, cx), None, window, cx);
                    },
                    cx,
                ),
                Action::new(
                    "manage-edit",
                    "manageCorrect",
                    "manageCorrectHint",
                    "editEllipsis",
                )
                .unless(state.changes())
                .while_it(state.runs == Some(Runs::Update))
                .row(
                    move |window, cx| form::edit(as_it_is_now(&edited, cx), window, cx),
                    cx,
                ),
                history.row(
                    move |window, cx| pack_history::open(name.clone(), window, cx),
                    cx,
                ),
            ],
        )
    }

    #[cfg(feature = "launcher")]
    fn server(
        &self,
        modpack: &Arc<LocalModpack>,
        state: &State,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !launcher::is_shown(cx) {
            return None;
        }
        let (of, name) = (modpack.clone(), self.name.clone());
        let server = pack_server::of(modpack, cx);
        let label = match server {
            Some(_) => "changeEllipsis",
            None => "setEllipsis",
        };
        let choose = Action::new("manage-server", "packServerTitle", "manageNoServer", label);
        let choose = Action {
            hint: server.map_or(choose.hint, pack_server::in_words),
            ..choose
        };
        Some(section(
            "manage-servers",
            Some("manageServer"),
            [
                choose
                    .unless(state.changes())
                    .while_it(state.runs == Some(Runs::Server))
                    .row(
                        move |window, cx| server::choose(&as_it_is_now(&of, cx), window, cx),
                        cx,
                    ),
                Action::new(
                    "manage-make-server",
                    "manageMakeServer",
                    "manageMakeServerHint",
                    "makeEllipsis",
                )
                .unless(state.changes())
                .row(
                    move |window, cx| {
                        export::open_server(&name, window, cx);
                    },
                    cx,
                ),
            ],
        ))
    }

    #[cfg(not(feature = "launcher"))]
    fn server(
        &self,
        _: &Arc<LocalModpack>,
        _: &State,
        _: &mut Context<Self>,
    ) -> Option<AnyElement> {
        None
    }

    fn copies(
        &self,
        modpack: &Arc<LocalModpack>,
        state: &State,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (shared, copied) = (modpack.clone(), modpack.clone());
        let (exported, compared) = (self.name.clone(), self.name.clone());
        let cloud = self.cloud.clone();
        section(
            "manage-copies",
            Some("manageCopies"),
            [
                Action::new("manage-share", "share", "manageShareHint", "share")
                    .unless(state.changes())
                    .while_it(state.runs == Some(Runs::Share))
                    .row(
                        move |window, cx| menu::share(&as_it_is_now(&shared, cx), window, cx),
                        cx,
                    ),
                Action::new("manage-export", "export", "manageExportHint", "exportMenu")
                    .unless(state.busy())
                    .row(
                        move |window, cx| {
                            export::open(Target::of_modpack(&exported, cx), window, cx);
                        },
                        cx,
                    ),
                Action::new(
                    "manage-duplicate",
                    "duplicate",
                    "manageDuplicateHint",
                    "duplicateMenu",
                )
                .unless(state.copies())
                .while_it(state.runs == Some(Runs::Duplicate))
                .row(
                    move |window, cx| {
                        duplicate::open(Of::Pack(as_it_is_now(&copied, cx)), window, cx);
                    },
                    cx,
                ),
                Action::new(
                    "manage-compare",
                    "compare",
                    "manageCompareHint",
                    "compareMenu",
                )
                .unless(state.changes())
                .row(
                    move |window, cx| {
                        let synced = cloud.read(cx).packs().to_vec();
                        compare::open(compared.clone(), &synced, window, cx);
                    },
                    cx,
                ),
            ],
        )
    }

    fn deletion(&self, state: &State, cx: &mut Context<Self>) -> AnyElement {
        let name = self.name.clone();
        let action = Action::new(
            "manage-delete",
            "deleteFromComputer",
            "manageDeleteHint",
            "deleteEllipsis",
        );
        let hint = action.hint.clone();
        #[cfg(feature = "launcher")]
        let hint = match menu::worlds_stay(&self.name, cx) {
            Some(stay) => format!("{stay} {hint}").into(),
            None => hint,
        };
        let action = Action {
            hint,
            tone: Tone::DestructiveControl,
            ..action
        };
        section(
            "manage-deletion",
            None,
            [action
                .unless(state.deletes())
                .while_it(state.runs == Some(Runs::Delete))
                .row(move |window, cx| menu::delete(name.clone(), window, cx), cx)],
        )
    }

    /// The note as it is typed.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn note(&self) -> Entity<NoteEditor> {
        self.note.clone()
    }

    #[cfg(feature = "screenshot")]
    pub fn tags(&self) -> Entity<TagEditor> {
        self.tags.clone()
    }

    /// As if the notes were at this `place`.
    #[cfg(feature = "screenshot")]
    pub fn preview_place(&mut self, place: NotesPlace, cx: &mut Context<Self>) {
        self.place.known = Some(place);
        cx.notify();
    }
}

impl Render for Manage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let packs = LocalPacks::global(cx);
        let page = v_flex()
            .debug_selector(|| "manage".into())
            .relative()
            .w_full()
            // As far from the edges as the mods.
            .pl_6()
            .pr_8()
            .pb_6();
        let Some(modpack) = packs.read(cx).named(&self.name).cloned() else {
            return page;
        };
        self.note.update(cx, |note, _| note.shown());
        let state = State::of(&modpack, cx);
        let about = self.about(&modpack, &state, cx);
        let version = self.version(&modpack, &state, cx);
        let server = self.server(&modpack, &state, cx);
        let copies = self.copies(&modpack, &state, cx);
        let deletion = self.deletion(&state, cx);
        let column = |parts: Vec<AnyElement>| v_flex().flex_1().min_w_0().gap_4().children(parts);
        let cards = match columns(self.width.width()) {
            1 => {
                let parts = [
                    Some(about),
                    Some(version),
                    server,
                    Some(copies),
                    Some(deletion),
                ];
                column(parts.into_iter().flatten().collect())
            }
            _ => h_flex()
                .items_start()
                .gap_4()
                .child(column(
                    [Some(about), server].into_iter().flatten().collect(),
                ))
                .child(column(vec![version, copies, deletion])),
        };
        let probe = self.width.element(cx.entity_id(), columns);
        // Measured without the edges.
        page.child(v_flex().relative().w_full().child(probe).child(cards))
    }
}
