//! The dialog that lists what several files are, or one that there is something
//! to say about, and adds those that stay ticked.

use std::{cell::Cell, path::PathBuf};

use gpui::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Context, Div, Entity, FocusHandle,
    FontWeight, InteractiveElement as _, IntoElement, ListAlignment, ListState, ParentElement as _,
    Pixels, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    Window, accesskit::Toggled, div, list, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Icon, WindowExt as _, h_flex,
    scroll::{Scrollbar, ScrollbarMode},
    v_flex,
};
use quadrant_core::{events::HostEvent, give_up::GiveUp, identify::FileKind};

use super::{
    look::{Becomes, Item, Looked, Place, is_without_game},
    op::{Add, Chosen, NewPack},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask, Ready},
    events::HostEvents,
    i18n::{describe, t, t_count},
    ops::InFlight,
    pages::{mod_ui, pack_ui, target::Target},
    prefs::Prefs,
    snackbar::{self, SnackbarKind},
    theme, widgets,
    widgets::{Choice, Picker},
};

/// The most rows that are laid out at once. Longer lists only have those that
/// are in view.
const LAID_OUT: usize = 40;

/// From how many files on all of them can be ticked at once.
const MANY: usize = 6;

pub struct Found {
    window: AnyWindowHandle,
    paths: Vec<PathBuf>,
    place: Place,
    /// Where they go, unless they were dropped on that.
    targets: Option<Picker<Target>>,
    items: Vec<Item>,
    ticked: Vec<bool>,
    worlds: Option<Picker<String>>,
    /// While they are looked at for another place.
    looking: Option<Task<()>>,
    /// While they are added.
    adding: Option<GiveUp>,
    /// Of the import that runs, in percent.
    progress: Option<u8>,
    /// Of the dialog, which has it at first: on a tick or on Cancel, Enter would
    /// press that one instead of confirming.
    focus: FocusHandle,
    rows: Vec<FocusHandle>,
    /// The row the keyboard was last on.
    reached: Option<usize>,
    scroll: ScrollHandle,
    list: ListState,
}

/// Asks which of the files to add. `asks_where` lets the user choose where to.
pub fn open(
    paths: Vec<PathBuf>,
    place: Place,
    asks_where: bool,
    looked: Looked,
    window: &mut Window,
    cx: &mut App,
) {
    let count = paths.len();
    let title = match &place.target {
        Some(target) if !asks_where => t_count("filesTitle", count, &[("name", target.name())]),
        _ => t("filesAdd"),
    };
    let found = cx.new(|cx| Found::new(paths, place, asks_where, looked, window, cx));
    open_with(title, found, window, cx);
}

pub fn open_with(title: SharedString, found: Entity<Found>, window: &mut Window, cx: &mut App) {
    let (shown, labelled, asked, cancelled) =
        (found.clone(), found.clone(), found.clone(), found.clone());
    let opening = Cell::new(true);
    Ask::new(title, "")
        .confirm_with(move |cx| match labelled.read(cx).chosen_count() {
            0 => t("filesAddNone"),
            count => t_count("filesAddCount", count, &[]),
        })
        .on_cancel(move |_, cx| cancelled.read(cx).stop())
        .open_form(
            move |window, cx| {
                if opening.take() {
                    let focus = shown.read(cx).focus.clone();
                    focus.focus(window, cx);
                }
                shown.clone()
            },
            move |cx| asked.read(cx).ready(),
            move |dialog, window, cx| {
                let started = found.update(cx, |found, cx| found.op(window, cx));
                let (Some(op), window, found) = (started, window.window_handle(), found.clone())
                else {
                    return;
                };
                let waiting = found.clone();
                let then = move |result: &Result<super::op::Report, SharedString>, cx: &mut App| {
                    let nothing = result.as_ref().map_or(true, |report| report.is_empty());
                    let _ = window.update(cx, |_, window, cx| {
                        if nothing {
                            found.update(cx, |found, cx| found.stay(cx));
                        } else {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    });
                };
                if !InFlight::start_then(op, then, cx) {
                    waiting.update(cx, |found, cx| found.stay(cx));
                }
            },
            window,
            cx,
        );
}

impl Found {
    pub fn new(
        paths: Vec<PathBuf>,
        place: Place,
        asks_where: bool,
        looked: Looked,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            this.heard(event, cx)
        })
        .detach();
        let targets = asks_where.then(|| place.target.clone()).flatten();
        let targets = targets.map(|target| Self::target_picker(&target, window, cx));
        let mut this = Self {
            window: window.window_handle(),
            paths,
            place,
            targets,
            items: Vec::new(),
            ticked: Vec::new(),
            worlds: None,
            looking: None,
            adding: None,
            progress: None,
            focus: cx.focus_handle(),
            rows: Vec::new(),
            reached: None,
            scroll: ScrollHandle::new(),
            list: ListState::new(0, ListAlignment::Top, px(400.)),
        };
        this.show(looked, window, cx);
        this
    }

    fn target_picker(
        target: &Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Picker<Target> {
        let choices = Target::all(cx);
        let choices = choices
            .into_iter()
            .map(|target| Choice::new(target.name().to_string(), target));
        let choices = choices.collect();
        let view = cx.entity().downgrade();
        let on_pick = move |target, cx: &mut App| {
            let _ = view.update(cx, |this, cx| this.look_again(target, cx));
        };
        Picker::new(choices, target, on_pick, window, cx)
    }

    fn show(&mut self, looked: Looked, window: &mut Window, cx: &mut Context<Self>) {
        let Looked { items, worlds } = looked;
        self.ticked = items.iter().map(Item::is_wanted).collect();
        self.rows = items
            .iter()
            .map(|item| cx.focus_handle().tab_stop(item.can_be_added()))
            .collect();
        self.list.reset(0);
        self.list
            .splice_focusable(0..0, self.rows.iter().map(|row| Some(row.clone())));
        self.items = items;
        self.worlds = worlds.first().cloned().map(|first| {
            let choices = worlds.into_iter();
            let choices = choices.map(|world| Choice::new(world.clone(), world));
            Picker::new(choices.collect(), &first, |_, _| {}, window, cx)
        });
        cx.notify();
    }

    fn look_again(&mut self, target: Target, cx: &mut Context<Self>) {
        self.place = Place::new(Some(target), cx);
        let (place, paths) = (self.place.clone(), self.paths.clone());
        let task = Backend::global(cx).run(cx, |host| place.look(host, paths));
        let window = self.window;
        self.looking = Some(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.looking = None;
                    match result {
                        Ok(looked) => this.show(looked, window, cx),
                        Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }

    fn heard(&mut self, event: &HostEvent, cx: &mut Context<Self>) {
        if self.adding.is_none() {
            return;
        }
        let progress = match event {
            HostEvent::ModpackDownloadProgress { progress, .. } => *progress,
            #[cfg(feature = "launcher")]
            HostEvent::PrismImport(event) => event.progress(),
            _ => return,
        };
        self.progress = Some(progress.percent());
        cx.notify();
    }

    pub fn chosen_count(&self) -> usize {
        self.ticked.iter().filter(|ticked| **ticked).count()
    }

    fn ready(&self) -> Ready {
        if self.adding.is_some() {
            Ready::Working
        } else if self.looking.is_none() && self.chosen_count() > 0 {
            Ready::Yes
        } else {
            Ready::No
        }
    }

    fn tick(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.ready() != Ready::Working {
            self.ticked[ix] = !self.ticked[ix];
            cx.notify();
        }
    }

    fn tick_all(&mut self, cx: &mut Context<Self>) {
        if self.ready() == Ready::Working {
            return;
        }
        let on = self.chosen_count() < self.addable();
        for (ticked, item) in self.ticked.iter_mut().zip(&self.items) {
            *ticked = on && item.can_be_added();
        }
        cx.notify();
    }

    fn addable(&self) -> usize {
        let items = self.items.iter();
        items.filter(|item| item.can_be_added()).count()
    }

    fn chosen(&self) -> impl Iterator<Item = &Item> {
        let items = self.items.iter().zip(&self.ticked);
        items.filter(|(_, ticked)| **ticked).map(|(item, _)| item)
    }

    fn op(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<Add> {
        if self.ready() != Ready::Yes {
            return None;
        }
        let mut chosen = Chosen::default();
        for item in self.chosen() {
            let file = item.file.clone();
            match &item.becomes {
                Becomes::Part => chosen.parts.push(file),
                Becomes::World => chosen.worlds.push(file),
                Becomes::DataPack => chosen.data_packs.push(file),
                Becomes::Instance => chosen.instances.push(file),
                Becomes::Modpack(pack) => chosen.modpacks.push(NewPack::usual(pack)),
                Becomes::Nothing => {}
            }
        }
        let world = self.worlds.as_ref();
        chosen.world = world.and_then(|worlds| worlds.selected(cx).cloned());
        let give_up = GiveUp::default();
        self.adding = Some(give_up.clone());
        self.progress = None;
        cx.notify();
        let target = self.place.target.clone();
        Some(Add::new(target, chosen, give_up, window))
    }

    /// Nothing was added, so that the user can choose again.
    fn stay(&mut self, cx: &mut Context<Self>) {
        self.adding = None;
        self.progress = None;
        cx.notify();
    }

    fn stop(&self) {
        if let Some(adding) = &self.adding {
            adding.now();
        }
    }

    fn render_row(&self, ix: usize, clips: bool, cx: &Context<Self>) -> AnyElement {
        let p = theme::palette();
        let item = &self.items[ix];
        let can_be_added = item.can_be_added();
        let warns = can_be_added && !item.is_wanted();
        let name: SharedString = item.file.name.clone().into();
        let about = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                h_flex()
                    .gap_2()
                    .min_w_0()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .child(name.clone()),
                    )
                    .children(item.tag.clone().map(|tag| {
                        widgets::badge(tag, None, p.warning_fill, p.warning_text).flex_shrink_0()
                    })),
            )
            .child(
                pack_ui::muted(item.note.clone())
                    .when(warns, |note| note.text_color(p.warning_text)),
            );
        if can_be_added {
            let state = Toggled::from(self.ticked[ix]);
            widgets::tick_row(("file", ix), name, state)
                .on_click(cx.listener(move |this, _, _, cx| this.tick(ix, cx)))
                .debug_selector(move || format!("file-{ix}"))
                .track_focus(&self.rows[ix])
                .child(icon(item, clips))
                .child(about)
                .into_any_element()
        } else {
            let mark = Icon::new(MdIcon::InfoOutline).size_5().flex_shrink_0();
            h_flex()
                .debug_selector(move || format!("file-{ix}"))
                .w_full()
                .gap_3()
                .px_2()
                .py_2()
                .text_color(p.text_muted)
                .child(mark)
                .child(icon(item, clips))
                .child(about)
                .into_any_element()
        }
    }

    fn render_every(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let addable = self.addable();
        (addable >= MANY).then(|| {
            let state = match self.chosen_count() {
                0 => Toggled::False,
                chosen if chosen < addable => Toggled::Mixed,
                _ => Toggled::True,
            };
            let label = t("installedContentSelectAll");
            widgets::tick_row("every", label.clone(), state)
                .on_click(cx.listener(|this, _, _, cx| this.tick_all(cx)))
                .debug_selector(|| "file-every".into())
                .child(div().flex_1().font_weight(FontWeight::BOLD).child(label))
        })
    }

    fn render_files(&self, room: Pixels, cx: &Context<Self>) -> Div {
        let clips = Prefs::global(cx).clip_icons;
        let count = self.items.len();
        let bar = |bar: Scrollbar| {
            let bar = bar.mode(ScrollbarMode::Always).viewport_from_layout();
            div().absolute().inset_0().child(bar)
        };
        let rows = if count > LAID_OUT {
            let row = cx.processor(move |this: &mut Self, ix, _, cx| {
                let row = this.render_row(ix, clips, cx);
                div().pr_3().child(row).into_any_element()
            });
            let rows = list(self.list.clone(), row);
            let rows = div().h(room).child(rows.size_full());
            div()
                .relative()
                .child(rows)
                .child(bar(Scrollbar::vertical(&self.list).id("files-scrollbar")))
        } else {
            let rows = (0..count).map(|ix| self.render_row(ix, clips, cx));
            let rows = v_flex()
                .id("files")
                .max_h(room)
                .track_scroll(&self.scroll)
                .overflow_y_scroll()
                .pr_3()
                .children(rows);
            div()
                .relative()
                .child(rows)
                .child(bar(Scrollbar::vertical(&self.scroll).id("files-scrollbar")))
        };
        rows.debug_selector(|| "files".into())
    }

    /// Goes on to rows that are out of view as Tab does.
    fn follow_focus(&mut self, window: &Window) {
        let reached = self.rows.iter().position(|row| row.is_focused(window));
        if std::mem::replace(&mut self.reached, reached) != reached
            && let Some(row) = reached
        {
            self.scroll.scroll_to_item(row);
            self.list.scroll_to_reveal_item(row);
        }
    }
}

impl NewPack {
    /// As it says itself.
    fn usual(pack: &quadrant_core::pack_file::PackFile) -> Self {
        Self {
            pack: pack.clone(),
            name: None,
            memory: None,
            turn_on_optional: false,
        }
    }
}

/// A picker after its label. The files get the room.
fn line(label: SharedString, picker: impl IntoElement) -> Div {
    h_flex()
        .gap_4()
        .child(
            div()
                .flex_shrink_0()
                .text_sm()
                .font_weight(FontWeight::BOLD)
                .child(label),
        )
        .child(div().flex_1().min_w_0().child(picker))
}

/// The picture a website has of the mod, or what kind of file it is.
fn icon(item: &Item, clips: bool) -> AnyElement {
    let file = &item.file;
    let size = rems(2.5);
    if let Some(known) = file.known.as_ref().filter(|it| !it.mod_icon_url.is_empty()) {
        return mod_ui::mod_icon(&known.mod_icon_url, &file.name, size, clips).into_any_element();
    }
    let icon = match file.kind {
        FileKind::Mod => MdIcon::Extension,
        FileKind::ResourcePack => MdIcon::GridView,
        FileKind::ShaderPack => MdIcon::WbSunny,
        FileKind::DataPack => MdIcon::Description,
        FileKind::World => MdIcon::Folder,
        FileKind::ModrinthPack | FileKind::CurseForgePack | FileKind::QuadrantPack => {
            MdIcon::Archive
        }
        FileKind::PrismInstance => MdIcon::ViewList,
        FileKind::Unknown => MdIcon::Close,
    };
    let p = theme::palette();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(size)
        .rounded(theme::radius_tile())
        .bg(p.control)
        .text_color(p.text_soft)
        .child(Icon::new(icon).size_5())
        .into_any_element()
}

impl Render for Found {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_focus(window);
        let rem = window.rem_size();
        let needs_world = self
            .chosen()
            .any(|item| matches!(item.becomes, Becomes::DataPack));
        let world = self.worlds.as_ref().filter(|_| needs_world);
        let every = self.render_every(cx);
        let without_game = self.chosen().any(
            |item| matches!(&item.becomes, Becomes::Modpack(pack) if is_without_game(pack, cx)),
        );
        // The fields stay in a small window too.
        let fields = usize::from(world.is_some()) + usize::from(self.targets.is_some());
        let around = 3.5 * fields as f32
            + 3. * f32::from(u8::from(every.is_some()))
            + 4. * f32::from(u8::from(without_game));
        let room = dialog::room(window) - rems(around).to_pixels(rem);
        let room = room.clamp(rems(5.).to_pixels(rem), rems(26.).to_pixels(rem));
        let files = v_flex()
            // The ticks line up with the title.
            .mx(rems(-0.5))
            .children(every.map(|every| div().pr_3().child(every)))
            .child(self.render_files(room, cx))
            .when(self.looking.is_some(), |this| this.opacity(0.5));
        v_flex()
            .track_focus(&self.focus)
            .gap_4()
            .children(self.targets.as_ref().map(|targets| {
                line(t("filesAddTo"), targets.field().max_w_full())
                    .debug_selector(|| "files-to".into())
            }))
            .child(files)
            .when(without_game, |this| {
                let hint = widgets::hint(t("packWithoutGame"));
                this.child(hint.debug_selector(|| "without-game".into()))
            })
            .children(world.map(|worlds| {
                line(t("filesInWorld"), worlds.field().max_w_full())
                    .debug_selector(|| "files-world".into())
            }))
            .children(
                self.progress
                    .map(|percent| widgets::progress_bar("files-progress", percent.into())),
            )
    }
}
