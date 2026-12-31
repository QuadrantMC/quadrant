//! The page of resource packs and shaders: those of Quadrant's own instances,
//! of the Minecraft folder and of each Prism Launcher instance.

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Rems, Render, Styled as _, Window, div, list,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    GlobalState, h_flex,
    input::{InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};
use quadrant_core::{content::ContentLocation, loose::LooseFile, settings};

use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask},
    i18n::{describe, t, t_count, t_with},
    loadable::{Loadable, Reload},
    motion::{Coming, PART},
    ops::{Ended, InFlight},
    pages::{add_files, mod_grid::HintedList, recently_deleted},
    prefs::Prefs,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets,
};
use known::{Known, can_update};
use model::{
    Row, SectionFiles, SectionRef, Selection, Shown, all_files, count_files, files_in, rows,
};
use op::Op;

mod bar;
mod changelog;
mod known;
pub mod model;
pub mod op;
mod places;
#[cfg(feature = "screenshot")]
mod preview;
mod row;
#[cfg(test)]
mod tests;
mod versions;

pub use model::{format_date, format_size, location_title};

/// What just came into the list.
#[derive(PartialEq)]
enum New {
    /// The games, in place of the spinner.
    All,
    /// The packs in the location of this id, which was unfolded.
    Game(String),
}

/// The page of a window narrower than this leaves words out, so that names have
/// room.
const ROOMY: Rems = rems(52.);

/// About one pack's row, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(76.);

pub struct InstalledContentPage {
    locations: Loadable<Vec<ContentLocation>>,
    /// The newest listing request; replacing it drops a stale one's answer.
    listing: Reload,
    search: Entity<InputState>,
    shown: Shown,
    known: Known,
    /// How many packs Quadrant can update.
    updates: usize,
    /// Whether betas and alphas are offered where nothing else was decided.
    prereleases: bool,
    /// The ticked packs, while several are being chosen.
    selection: Option<Selection>,
    /// Something changed since `rows` was made.
    stale: bool,
    rows: Vec<Row>,
    list: HintedList,
    coming: Coming<New>,
    /// A menu was open when the mouse was pressed last, so that press closes it
    /// and does nothing to the row under it.
    closes_a_menu: bool,
}

impl InstalledContentPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("packsSearch")));
        cx.subscribe(&search, |this, search, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.shown.search = search.read(cx).value().trim().to_lowercase();
                this.relist(cx);
            }
        })
        .detach();
        // The search field's placeholder follows a language change.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.search.update(cx, |search, cx| {
                search.set_placeholder(t("packsSearch"), window, cx)
            })
        })
        .detach();
        let ops = InFlight::follow(cx);
        cx.subscribe(&ops, |this: &mut Self, _, ended: &Ended<Op>, cx| {
            if let Ok(done) = &ended.result {
                for (section, found) in &done.told {
                    let partial = found.provider_check_failed;
                    this.known.learn(section, found.files.clone(), partial);
                }
            }
            this.relist(cx);
            // Also after a failure: something may already have moved.
            if !matches!(ended.op, Op::Check(_) | Op::Rule { .. }) {
                this.reload(cx);
            }
        })
        .detach();
        let deleted = InFlight::global(cx);
        cx.subscribe(
            &deleted,
            |this: &mut Self, _, _: &Ended<recently_deleted::Op>, cx| this.reload(cx),
        )
        .detach();
        add_files::on_added(cx, Self::reload);
        #[cfg(feature = "launcher")]
        {
            crate::launcher::observe(cx, |this: &mut Self, cx| this.revalidate(cx));
            // A game that runs holds its packs.
            let instances = crate::instances::Instances::global(cx);
            cx.observe(&instances, |_, _, cx| cx.notify()).detach();
        }
        let mut page = Self {
            locations: Loadable::Idle,
            listing: Reload::default(),
            search,
            shown: Shown::default(),
            known: Known::default(),
            updates: 0,
            prereleases: false,
            selection: None,
            stale: true,
            rows: Vec::new(),
            list: HintedList::new(ROW_HINT),
            coming: Coming::default(),
            closes_a_menu: false,
        };
        page.reload(cx);
        page
    }

    /// Has the next frame make the rows again.
    fn relist(&mut self, cx: &mut Context<Self>) {
        self.stale = true;
        cx.notify();
    }

    /// Lists the packs again. What is shown stays until the answer.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.locations.reload();
        let task = Backend::global(cx).run(cx, |host| async move {
            let prereleases = host.setting(&settings::MOD_PRERELEASES)?;
            Ok((host.get_installed_content(true)?, prereleases))
        });
        self.listing.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(this.locations, Loadable::Ready(_)) {
                    this.coming.come(New::All, PART);
                }
                this.locations = Loadable::from_result(result.map(|(locations, prereleases)| {
                    this.prereleases = prereleases;
                    this.known.compare(&locations);
                    if let Some(selection) = &mut this.selection
                        && !selection.is_empty()
                    {
                        selection.keep_listed(&locations);
                        // What was chosen is dealt with.
                        if selection.is_empty() {
                            this.selection = None;
                        }
                    }
                    locations
                }));
                if this.listing.landed() {
                    this.reload(cx);
                }
                this.relist(cx);
            });
        }));
        cx.notify();
    }

    /// Lists the content again as the page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        if self.listing.ask() {
            self.reload(cx);
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        if self.selection.is_none() {
            self.search
                .update(cx, |search, cx| search.focus(window, cx));
        }
    }

    /// Ends choosing several packs; false when that isn't going on.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        cx.notify();
        self.selection.take().is_some()
    }

    /// The games, or none while they aren't loaded.
    fn listed(&self) -> &[ContentLocation] {
        match &self.locations {
            Loadable::Ready(locations) => locations,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        }
    }

    fn is_empty(&self) -> bool {
        let mut sections = self.listed().iter().flat_map(|game| &game.sections);
        sections.all(|section| section.files.is_empty())
    }

    /// Those of `files` that Quadrant can update, in their order.
    fn updates_of(&self, files: &[SectionFiles]) -> Vec<(SectionRef, LooseFile)> {
        let mut found = self.known_of(files);
        found.retain(|(_, file)| can_update(file));
        found
    }

    /// Those of `files` that the modpack didn't bring, which are the ones that
    /// can be deleted and updated here.
    fn without_modpacks(&self, files: &[SectionFiles]) -> Vec<SectionFiles> {
        let mut own = files.to_vec();
        for group in &mut own {
            let listed = files_in(self.listed(), &group.section);
            let of_modpack: Vec<_> = listed.filter(|file| file.is_of_modpack).collect();
            group
                .file_names
                .retain(|name| !of_modpack.iter().any(|file| file.file_name == *name));
        }
        own.retain(|group| !group.file_names.is_empty());
        own
    }

    /// What the websites said about `files`, without those that nobody knows and
    /// those of the modpack.
    fn known_of(&self, files: &[SectionFiles]) -> Vec<(SectionRef, LooseFile)> {
        let files = self.without_modpacks(files);
        let files = files.into_iter().flat_map(|group| {
            let names = group.file_names.into_iter();
            names.map(move |name| (group.section.clone(), name))
        });
        files
            .filter_map(|(section, name)| {
                let file = self.known.of(&section, &name)?;
                file.project.as_ref()?;
                Some((section, file.clone()))
            })
            .collect()
    }

    /// What the user calls the pack.
    fn name_of(&self, section: &SectionRef, file_name: &str) -> String {
        match self.known.project(section, file_name) {
            Some(project) => project.name.clone(),
            None => file_name.to_string(),
        }
    }

    /// The version of Minecraft that a location's game is.
    fn minecraft_of(&self, location: &str) -> Option<&str> {
        let mut listed = self.listed().iter();
        let location = listed.find(|it| it.id == location)?;
        location.minecraft_version.as_deref()
    }

    /// Whether nothing can be changed in this location now: something is being
    /// done there, or its game runs.
    fn is_held(location: &str, cx: &mut App) -> bool {
        #[cfg(feature = "launcher")]
        if is_playing(location, cx) {
            return true;
        }
        let ops = InFlight::<Op>::global(cx);
        let ops = ops.read(cx);
        ops.any(|op| {
            !matches!(op, Op::Rule { .. }) && op.changes().iter().any(|changed| changed == location)
        })
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        InFlight::start(Op::Check(all_files(self.listed())), cx);
    }

    fn ask_delete(&mut self, chosen: Vec<SectionFiles>, window: &mut Window, cx: &mut App) {
        let files = self.without_modpacks(&chosen);
        let text = match files == chosen {
            true => "packDeleteText",
            false => "packsOfModpackStay",
        };
        let title = match &files[..] {
            [only] if only.file_names.len() == 1 => {
                let name = self.name_of(&only.section, &only.file_names[0]);
                t_with("packDeleteTitle", &[("name", &name)])
            }
            _ => t_count("packsDeleteTitle", count_files(&files), &[]),
        };
        Ask::destructive(title, t("delete")).open(
            dialog::text(t(text)),
            move |_, cx| {
                InFlight::start(Op::Delete(files), cx);
            },
            window,
            cx,
        );
    }

    fn open_folder(section: SectionRef, cx: &mut App) {
        let task = Backend::global(cx).run(cx, move |host| async move {
            let folder = host.content_folder(&section.location, section.mod_type)?;
            std::fs::create_dir_all(&folder)?;
            Ok(folder)
        });
        cx.spawn(async move |cx| match task.await {
            Ok(folder) => cx.update(|cx| cx.open_with_system(&folder)),
            Err(error) => cx.update(|cx| snackbar::show(cx, SnackbarKind::Error, describe(error))),
        })
        .detach();
    }

    fn show_file(section: SectionRef, file_name: String, cx: &mut App) {
        let task = Backend::global(cx).run(cx, move |host| async move {
            let folder = host.content_folder(&section.location, section.mod_type)?;
            let there = quadrant_core::on_off::find_file(&folder, &file_name);
            Ok(there.map_or(folder, |there| there.path))
        });
        cx.spawn(async move |cx| match task.await {
            Ok(path) => cx.update(|cx| cx.reveal_path(&path)),
            Err(error) => cx.update(|cx| snackbar::show(cx, SnackbarKind::Error, describe(error))),
        })
        .detach();
    }

    fn toggle_game(&mut self, location: String, cx: &mut Context<Self>) {
        let folded = &mut self.shown.folded;
        if folded.remove(&location) {
            self.coming.come(New::Game(location), PART);
        } else {
            folded.insert(location);
        }
        self.relist(cx);
    }

    /// Points the list at this frame's items, keeping the scroll position.
    fn prepare(&mut self) {
        if !self.stale && !self.list.stale() {
            return;
        }
        let rows = if std::mem::take(&mut self.stale) {
            self.updates = self.updates_of(&all_files(self.listed())).len();
            rows(self.listed(), &self.shown, &self.known)
        } else {
            self.rows.clone()
        };
        self.list.show(&mut self.rows, rows);
    }

    /// The item at `ix` as a slice of the panel around all of them.
    fn render_row(&self, ix: usize, is_roomy: bool, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).copied() else {
            return div().into_any_element();
        };
        let (Row::Game { location, .. } | Row::Pack { location, .. }) = row;
        let Some(game) = self.listed().get(location) else {
            return div().into_any_element();
        };
        let content = match row {
            Row::Game { count, .. } => div()
                .when(ix > 0, |this| this.pt_4())
                .child(self.render_game(game, count, cx)),
            Row::Pack { section, file, .. } => {
                let section = &game.sections[section];
                let file = &section.files[file];
                let of = SectionRef::new(game, section);
                div()
                    .px_5()
                    .pt_2()
                    .child(self.render_pack(of, file, is_roomy, cx))
            }
        };
        let content = self.coming.place(content, |new| match new {
            New::All => true,
            New::Game(id) => matches!(row, Row::Pack { .. }) && *id == game.id,
        });
        let (first, last) = (ix == 0, ix + 1 == self.rows.len());
        div()
            .when(last, |this| this.pb_4())
            .child(
                div()
                    .mx_6()
                    .bg(theme::palette().surface)
                    .when(first, |this| this.pt_4().rounded_t(theme::radius_card()))
                    .when(last, |this| this.pb_5().rounded_b(theme::radius_card()))
                    .child(content),
            )
            .into_any_element()
    }

    /// What stands in place of the list while there is nothing to list.
    fn render_status(&self, cx: &mut Context<Self>) -> AnyElement {
        let centered = |child: AnyElement| h_flex().p_8().justify_center().child(child);
        let muted = |text: Div| text.text_color(theme::palette().text_muted);
        let content = match &self.locations {
            Loadable::Idle | Loadable::Loading => {
                centered(widgets::circular_progress("progress").into_any_element())
            }
            Loadable::Failed(error) => {
                let retry = widgets::pill_button(
                    "retry",
                    Tone::Control,
                    t("tryAgain"),
                    Some(MdIcon::Refresh),
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.reload(cx)));
                let text = muted(div().child(error.clone()));
                let column = v_flex().items_center().gap_2().child(text).child(retry);
                centered(column.into_any_element())
            }
            Loadable::Ready(_) if self.shown.search.is_empty() => {
                let nothing =
                    widgets::empty_state(MdIcon::Folder, t("packsNone"), t("packsNoneHint"));
                nothing.debug_selector(|| "no-packs".into())
            }
            Loadable::Ready(_) => {
                let query = self.search.read(cx).value();
                let text = t_with("packsNoMatch", &[("query", query.trim())]);
                let text = muted(div().child(text)).debug_selector(|| "no-match".into());
                centered(text.into_any_element())
            }
        };
        div()
            .mx_6()
            .rounded(theme::radius_card())
            .bg(theme::palette().surface)
            .child(content)
            .into_any_element()
    }
}

/// Whether the instance at this location runs or is being installed.
#[cfg(feature = "launcher")]
fn is_playing(location: &str, cx: &mut App) -> bool {
    use quadrant_core::content::{LocationRef, parse_location_id};
    use quadrant_host::launcher::InstanceState;

    let Some(LocationRef::Instance(id)) = parse_location_id(location) else {
        return false;
    };
    let instances = crate::instances::Instances::global(cx);
    let instances = instances.read(cx);
    let state = instances.get(id).map(|info| &info.state);
    state.is_some_and(|state| !matches!(state, InstanceState::Idle))
}

impl Render for InstalledContentPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prepare();
        self.coming.frame(window, cx);
        let is_roomy = window.viewport_size().width >= ROOMY.to_pixels(window.rem_size());
        let content = if self.rows.is_empty() {
            div().child(self.render_status(cx))
        } else {
            let rows = list(
                self.list.state.clone(),
                cx.processor(move |this, ix, _, cx| this.render_row(ix, is_roomy, cx)),
            );
            div()
                .relative()
                .child(rows.size_full())
                .child(self.list.probe(cx.entity_id()))
                .vertical_scrollbar(&self.list.state)
        };
        v_flex()
            .size_full()
            // Before the open menu hears of the press and closes.
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                this.closes_a_menu = GlobalState::is_in_deferred_context(cx);
            }))
            .child(self.render_bar(is_roomy, cx))
            .child(self.render_tabs(cx))
            .child(content.flex_1().min_h_0())
    }
}
