//! The data packs of one world: which are on, which have an update, and where
//! more come from.

use std::{collections::HashMap, path::Path};

use gpui::{
    Anchor, AnyElement, AnyView, App, AppContext as _, Context, Div, Entity, EventEmitter,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Pixels, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, accesskit::Role, div, list,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, h_flex, menu::DropdownMenu as _, scroll::ScrollableElement as _};
use quadrant_core::{
    content::ContentFile,
    error::ErrorCode,
    events::{HostEvent, InstanceChange},
    launcher::worlds::World,
    loose::{LooseFile, LooseFiles, LooseProject},
    models::ModSource,
    rules::Rules,
};

use crate::{
    assets::MdIcon,
    backend::Backend,
    events::HostEvents,
    i18n::{t, t_with},
    instances::{self, Instances},
    loadable::{Loadable, Reload},
    local_images::LocalImages,
    motion::{Coming, PART},
    ops::{Ended, InFlight},
    pages::{
        add_files, dialog_choice,
        entry_tabs::ui,
        installed_content::format_size,
        mod_grid::HintedList,
        mod_ui::{mod_icon, source_label},
        pack_ui::muted,
        recently_deleted,
    },
    prefs::Prefs,
    theme::Tone,
    web::open_external,
    widgets::{self, Round},
};
use finder::Finder;
use op::Act;
pub use op::Op;

mod finder;
mod op;
#[cfg(feature = "screenshot")]
mod preview;

/// The button back to the worlds was pressed.
pub struct Back;

/// About one row, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(72.);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    /// The head of the page.
    Top,
    Head,
    Status,
    Nothing,
    Pack(usize),
    /// When a change counts.
    Note,
}

pub struct DataPacks {
    /// The instance's id.
    of: String,
    world: World,
    packs: Loadable<Vec<ContentFile>>,
    reading: Reload,
    /// What the providers know of the files. The last answer stays until the
    /// next one.
    known: HashMap<String, LooseFile>,
    checking: Reload,
    /// Whether a provider that was asked didn't answer.
    is_unsure: bool,
    was_checked: bool,
    /// Whether they are asked once the packs are read.
    wants_check: bool,
    pictures: Entity<LocalImages>,
    list: HintedList,
    rows: Vec<Row>,
    top: Option<AnyView>,
    coming: Coming<()>,
}

impl EventEmitter<Back> for DataPacks {}

impl DataPacks {
    pub fn new(of: String, world: World, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        cx.observe(&instances, |_, _, cx| cx.notify()).detach();
        InFlight::<instances::Op>::follow(cx);
        InFlight::<super::Op>::follow(cx);
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
            // A switch says nothing new about the files.
            match ended.op.act {
                Act::Switch { .. } => this.read_again(cx),
                _ => this.revalidate(cx),
            }
        })
        .detach();
        let undone = InFlight::<recently_deleted::Op>::global(cx);
        cx.subscribe(&undone, |this, _, _: &Ended<recently_deleted::Op>, cx| {
            this.revalidate(cx)
        })
        .detach();
        add_files::on_added(cx, Self::revalidate);
        let events = HostEvents::global(cx);
        cx.subscribe(&events, |this: &mut Self, _, event: &HostEvent, cx| {
            // The game writes down which are on when it leaves the world.
            if let HostEvent::Instance(event) = event
                && event.instance == this.of
                && matches!(event.change, InstanceChange::Ended(_))
            {
                this.revalidate(cx);
            }
        })
        .detach();
        let pictures = cx.new(|cx| LocalImages::new(super::PICTURE, 0, cx));
        cx.observe(&pictures, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            of,
            world,
            packs: Loadable::Idle,
            reading: Reload::default(),
            known: HashMap::new(),
            checking: Reload::default(),
            is_unsure: false,
            was_checked: false,
            wants_check: true,
            pictures,
            list: HintedList::new(ROW_HINT),
            rows: Vec::new(),
            top: None,
            coming: Coming::default(),
        };
        this.coming.come((), PART);
        this.read(cx);
        this
    }

    /// Has `top`, the head of the page, scroll away over the list.
    pub fn below(mut self, top: Option<AnyView>) -> Self {
        self.top = top;
        self
    }

    pub fn list(&mut self) -> &mut HintedList {
        &mut self.list
    }

    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.wants_check = true;
        self.read_again(cx);
    }

    fn read_again(&mut self, cx: &mut Context<Self>) {
        if self.reading.ask() {
            self.read(cx);
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.packs.reload();
        let (id, world) = (self.of.clone(), self.world.folder.clone());
        let task = Backend::global(cx).run(cx, |host| async move {
            host.launcher().data_packs(&id, &world).await
        });
        self.reading.start(cx.spawn(async move |this, cx| {
            let packs = task.await;
            let _ = this.update(cx, |this, cx| {
                this.packs = Loadable::from_result(packs);
                if this.reading.landed() {
                    this.read(cx);
                } else if std::mem::take(&mut this.wants_check) && this.checking.ask() {
                    this.check(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Asks the providers what the files are and whether there are newer ones.
    fn check(&mut self, cx: &mut Context<Self>) {
        let Loadable::Ready(packs) = &self.packs else {
            return;
        };
        let files: Vec<_> = packs.iter().map(|pack| pack.file_name.clone()).collect();
        let (id, world) = (self.of.clone(), self.world.folder.clone());
        let task = Backend::global(cx).run(cx, |host| async move {
            host.launcher().check_data_packs(&id, &world, files).await
        });
        self.checking.start(cx.spawn(async move |this, cx| {
            let checked = task.await;
            let _ = this.update(cx, |this, cx| {
                match checked {
                    Ok(checked) => this.learn(checked),
                    Err(error) => {
                        log::warn!("Can't check the data packs: {error:#}");
                        this.is_unsure = true;
                    }
                }
                if this.checking.landed() {
                    this.check(cx);
                }
                cx.notify();
            });
        }));
    }

    fn learn(&mut self, checked: LooseFiles) {
        self.was_checked = true;
        self.is_unsure = checked.provider_check_failed;
        let files = checked.files.into_iter();
        self.known = files.map(|file| (file.file_name.clone(), file)).collect();
    }

    /// Whether the world has a pack of this project.
    fn has(&self, source: &ModSource, id: &str) -> bool {
        let mut projects = self.known.values().filter_map(|file| file.project.as_ref());
        projects.any(|project| project.source == *source && project.id == id)
    }

    fn act(&self, act: Act) -> Op {
        Op {
            of: self.of.clone(),
            world: self.world.folder.clone(),
            act,
        }
    }

    /// Whether nothing can be changed now.
    fn is_busy(&self, cx: &mut App) -> bool {
        ui::is_busy(&self.of, cx) || op::is_any(&self.of, cx) || super::op::is_any(&self.of, cx)
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<_> = self.top.iter().map(|_| Row::Top).collect();
        rows.push(Row::Head);
        match &self.packs {
            Loadable::Ready(packs) if packs.is_empty() => rows.push(Row::Nothing),
            Loadable::Ready(packs) => {
                rows.extend((0..packs.len()).map(Row::Pack));
                rows.push(Row::Note);
            }
            _ => rows.push(Row::Status),
        }
        rows
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(&row) = self.rows.get(ix) else {
            return div().into_any_element();
        };
        let first = matches!(self.rows.get(ix.wrapping_sub(1)), None | Some(Row::Head));
        let last = ix + 1 == self.rows.len();
        let content = match (row, &self.packs) {
            (Row::Top, _) => return div().children(self.top.clone()).into_any_element(),
            (Row::Head, _) => {
                let head = self.render_head(cx);
                let slice = ui::slice(true, true, head);
                return self.coming.place(slice, |_| true).into_any_element();
            }
            (Row::Nothing, _) => ui::nothing(t("noDataPacks")),
            (Row::Pack(index), Loadable::Ready(packs)) => {
                let pack = packs[index].clone();
                self.render_pack(pack, cx)
            }
            (Row::Note, _) => {
                let runs = ui::is_running(&self.of, cx);
                let note = match runs {
                    true => "worldsWhileRunning",
                    false => "dataPacksWhen",
                };
                let mut note = t(note).to_string();
                if self.is_unsure {
                    note = format!("{} {note}", t("dataPacksUnsure"));
                }
                muted(SharedString::from(note)).w_full().pt_2()
            }
            (_, Loadable::Failed(error)) => widgets::note(error.clone()).py_3(),
            _ => h_flex()
                .w_full()
                .py_8()
                .justify_center()
                .child(widgets::circular_progress("progress")),
        };
        let slice = ui::slice(first, last, content);
        self.coming.place(slice, |_| true).into_any_element()
    }

    fn render_head(&self, cx: &mut Context<Self>) -> Div {
        let back = widgets::round_button(
            "worlds-back",
            Tone::Control,
            MdIcon::ArrowBack,
            Round::Toolbar,
            cx,
        )
        .debug_selector(|| "worlds-back".into())
        .accessibility_label(t("backToWorlds"))
        .tooltip(t("backToWorlds"))
        .on_click(cx.listener(|_, _, _, cx| cx.emit(Back)));
        let busy = self.is_busy(cx);
        let adds = InFlight::<Op>::is_any(cx, |op| {
            op.of == self.of && matches!(op.act, Act::Add(_) | Act::Install { .. })
        });
        let add = widgets::wide_button(
            "add-data-pack",
            Tone::Positive,
            t("addDataPack"),
            MdIcon::Add,
            cx,
        )
        .debug_selector(|| "add-data-pack".into())
        .loading(adds)
        .map(widgets::disabled_when(busy && !adds));
        let view = cx.entity();
        let add = add.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let (found, picked) = (view.clone(), view.clone());
            menu.item(ui::entry(
                "data-pack-search",
                t("searchDataPacks"),
                None,
                MdIcon::Search,
                move |window, cx| drop(Finder::open(&found, window, cx)),
            ))
            .item(ui::entry(
                "data-pack-file",
                t("addModsFromDisk"),
                None,
                MdIcon::Folder,
                move |_, cx| picked.read(cx).pick_file().ask(cx),
            ))
        });
        let name = widgets::heading(self.world.name.clone())
            .w_full()
            .truncate()
            .text_lg()
            .font_weight(gpui::FontWeight::EXTRA_BOLD);
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_3()
            .child(
                h_flex()
                    .flex_1()
                    .flex_basis(rems(14.))
                    .min_w_0()
                    .gap_3()
                    .child(back)
                    .child(super::world::picture(&self.world, &self.pictures, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(name)
                            .child(muted(t("dataPacksOf"))),
                    ),
            )
            .child(add)
    }

    fn render_pack(&self, pack: ContentFile, cx: &mut Context<Self>) -> Div {
        let file = pack.file_name.clone();
        let known = self.known.get(&file);
        let project = known.and_then(|known| known.project.as_ref());
        let name = pack_name(&file, project);
        let running = InFlight::<Op>::global(cx);
        let running = running.read(cx).iter().find(|op| {
            op.of == self.of && op.world == self.world.folder && op.act.file() == Some(&file)
        });
        let running = running.map(|op| op.act.clone());
        // The switch goes over at once and comes back if that fails.
        let is_on = match &running {
            Some(Act::Switch { on, .. }) => *on,
            _ => pack.is_on,
        };
        let busy = self.is_busy(cx);

        let update = known.filter(|known| known.update.is_some());
        let update = update.map(|known| self.update_button(known, project, &running, busy, cx));
        let switch = {
            let act = self.act(Act::Switch {
                file: file.clone(),
                on: !is_on,
            });
            widgets::setting_switch(SharedString::from(format!("switch-{file}")), is_on)
                .debug_selector({
                    let file = file.clone();
                    move || format!("switch-{file}")
                })
                .role(Role::Switch)
                .aria_label(SharedString::from(name.clone()))
                .aria_toggled(is_on.into())
                .when(!busy, |this| {
                    this.tab_index(0).on_click(move |_, _, cx| {
                        InFlight::start(act.clone(), cx);
                    })
                })
                .when(busy, |this| this.cursor_default().opacity(0.6))
        };
        let more = self.pack_menu(&file, &name, known, running.as_ref(), busy, cx);
        let icon = project.map_or("", |project| &project.icon_url);
        let round = Prefs::global(cx).clip_icons;
        let icon = mod_icon(icon, &name, rems(3.), round);
        ui::row(format!("data-pack-{file}"))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_3()
                    .when(!is_on, |this| this.opacity(0.6))
                    .child(icon)
                    .child(ui::about(
                        name.into(),
                        ui::line(self.describe(&pack, project)),
                    )),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .children(update)
                    .child(switch)
                    .child(more),
            )
    }

    /// "Terralith_1.21.zip · Modrinth", or what is known of one that nobody else
    /// has.
    fn describe(&self, pack: &ContentFile, project: Option<&LooseProject>) -> String {
        match project {
            Some(project) => {
                format!("{} · {}", pack.file_name, source_label(&project.source))
            }
            None if self.was_checked && !self.is_unsure => t("onlyHere").to_string(),
            None if pack.is_directory => t("installedContentFolderEntry").to_string(),
            None => format_size(pack.size),
        }
    }

    fn update_button(
        &self,
        known: &LooseFile,
        project: Option<&LooseProject>,
        running: &Option<Act>,
        busy: bool,
        cx: &App,
    ) -> widgets::Button {
        let file = &known.file_name;
        let selector = format!("update-{file}");
        let runs = matches!(running, Some(Act::Update(_)));
        let to = known.update.as_ref();
        let tooltip = to.map_or("", |to| &to.file_name).to_string();
        // Its author has it downloaded from its page only.
        let page = project
            .filter(|_| to.is_some_and(|to| !to.distributable))
            .map(|project| project.url.clone());
        let act = self.act(Act::Update(Box::new(known.clone())));
        widgets::filled(SharedString::from(selector.clone()), Tone::Primary, cx)
            .debug_selector(move || selector)
            .h_8()
            .px_3()
            .font_weight(gpui::FontWeight::EXTRA_BOLD)
            .child(div().text_sm().child(t("update")))
            .children(
                page.is_some()
                    .then(|| Icon::new(MdIcon::OpenInNew).size_4()),
            )
            .tooltip(tooltip)
            .loading(runs)
            .map(widgets::disabled_when(busy && !runs && page.is_none()))
            .on_click(move |_, _, cx| match &page {
                Some(page) => open_external(page, cx),
                None => {
                    InFlight::start(act.clone(), cx);
                }
            })
    }

    fn pack_menu(
        &self,
        file: &str,
        name: &str,
        known: Option<&LooseFile>,
        running: Option<&Act>,
        busy: bool,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let selector = format!("more-data-pack-{file}");
        let works = matches!(running, Some(Act::Delete { .. }));
        let more = ui::menu_button(
            SharedString::from(selector.clone()),
            Tone::Control,
            Some(name),
            works,
            cx,
        )
        .debug_selector(move || selector);
        let delete = self.act(Act::Delete {
            file: file.to_string(),
            called: name.to_string(),
        });
        let project = known.and_then(|known| Some((known.project.clone()?, known.rules)));
        let rule = project.as_ref().map(|(project, rules)| {
            let locked = !rules.locked;
            self.act(Act::SetRules {
                project: (project.source.clone(), project.id.clone()),
                rules: Rules { locked, ..*rules },
            })
        });
        more.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let delete = delete.clone();
            menu.when_some(project.clone().zip(rule.clone()), |menu, (known, rule)| {
                let (project, rules) = known;
                let (label, page) = (source_label(&project.source), project.url.clone());
                let label = t_with("openAt", &[("name", &label)]);
                menu.item(
                    ui::entry(
                        "data-pack-lock",
                        t(if rules.locked {
                            "packUnlock"
                        } else {
                            "dontOfferUpdates"
                        }),
                        None,
                        MdIcon::Update,
                        move |_, cx| {
                            InFlight::start(rule.clone(), cx);
                        },
                    )
                    .disabled(busy),
                )
                .item(ui::entry(
                    "data-pack-page",
                    label,
                    None,
                    MdIcon::OpenInNew,
                    move |_, cx| open_external(&page, cx),
                ))
                .separator()
            })
            .item(ui::danger_entry_unless(
                busy,
                "data-pack-delete",
                "delete",
                move |_, cx| {
                    InFlight::start(delete.clone(), cx);
                },
            ))
        })
    }

    fn pick_file(&self) -> PickFile {
        PickFile {
            of: self.of.clone(),
            world: self.world.folder.clone(),
        }
    }
}

/// The question for a data pack on this computer.
struct PickFile {
    of: String,
    world: String,
}

impl PickFile {
    fn ask(self, cx: &App) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("addDataPack")),
        });
        cx.spawn(async move |cx| {
            let chosen = dialog_choice(chosen.await);
            cx.update(|cx| match chosen {
                Ok(paths) => {
                    if let Some(file) = paths.into_iter().flatten().next() {
                        let Self { of, world } = self;
                        let act = Act::Add(file);
                        // The game can have been started while it was chosen.
                        if !InFlight::start(Op { of, world, act }, cx) {
                            instances::fail(ErrorCode::Busy.into(), cx);
                        }
                    }
                }
                Err(error) => instances::fail(error, cx),
            });
        })
        .detach();
    }
}

/// What the project calls itself, or else the file without its ending.
fn pack_name(file: &str, project: Option<&LooseProject>) -> String {
    let stem = || match Path::new(file).extension() {
        Some(ending) if ending.eq_ignore_ascii_case("zip") => {
            file[..file.len() - ".zip".len()].to_string()
        }
        _ => file.to_string(),
    };
    project.map_or_else(stem, |project| project.name.clone())
}

impl Render for DataPacks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.coming.frame(window, cx);
        self.pictures
            .update(cx, |pictures, cx| pictures.next_drawing(cx));
        let rows = self.rows();
        self.list.show(&mut self.rows, rows);
        div()
            .size_full()
            .relative()
            .child(
                list(
                    self.list.state.clone(),
                    cx.processor(|this, ix, _, cx| this.render_row(ix, cx)),
                )
                .size_full(),
            )
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(&self.list.state)
    }
}
