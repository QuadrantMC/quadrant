//! The backups of one world or of all of a game, the worlds that are gone too,
//! and how one comes back.

use gpui::{
    AnyElement, AnyView, Context, Div, EventEmitter, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, Window, div, list,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _};
use quadrant_core::{
    events::{HostEvent, InstanceChange},
    launcher::worlds::{World, backups::Backup},
};

use super::{
    Back, dialogs,
    op::{self, Act, Op},
    world::tile,
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    events::HostEvents,
    i18n::{t, t_with},
    instances::{self, Instances},
    loadable::{Loadable, Reload},
    motion::{Coming, PART},
    ops::{Ended, InFlight},
    pages::{
        entry_tabs::{dates, ui},
        installed_content::format_size,
        mod_grid::HintedList,
        pack_ui::muted,
        recently_deleted,
    },
    theme::Tone,
    widgets::{self, Round},
};

/// About one row, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(72.);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    /// The head of the page.
    Top,
    Head,
    Status,
    Nothing,
    Backup(usize),
    /// Which of them stay.
    Note,
}

/// What was read of a game.
struct Found {
    backups: Vec<Backup>,
    /// The folders of the worlds there are now.
    worlds: Vec<String>,
}

pub struct Backups {
    /// The instance's id.
    of: String,
    /// The one they are of, or `None` for all.
    world: Option<World>,
    found: Loadable<Found>,
    reading: Reload,
    list: HintedList,
    rows: Vec<Row>,
    top: Option<AnyView>,
    coming: Coming<()>,
}

impl EventEmitter<Back> for Backups {}

impl Backups {
    pub fn new(of: String, world: Option<World>, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        cx.observe(&instances, |_, _, cx| cx.notify()).detach();
        InFlight::<instances::Op>::follow(cx);
        InFlight::<super::data_packs::Op>::follow(cx);
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe(&ops, |this, _, _: &Ended<Op>, cx| this.revalidate(cx))
            .detach();
        let undone = InFlight::<recently_deleted::Op>::global(cx);
        cx.subscribe(&undone, |this, _, _: &Ended<recently_deleted::Op>, cx| {
            this.revalidate(cx)
        })
        .detach();
        let events = HostEvents::global(cx);
        cx.subscribe(&events, |this: &mut Self, _, event: &HostEvent, cx| {
            // As it starts there can be new ones, and Minecraft makes some too.
            if let HostEvent::Instance(event) = event
                && event.instance == this.of
                && matches!(
                    event.change,
                    InstanceChange::Started(_) | InstanceChange::Ended(_)
                )
            {
                this.revalidate(cx);
            }
        })
        .detach();
        let mut this = Self {
            of,
            world,
            found: Loadable::Idle,
            reading: Reload::default(),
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
        if self.reading.ask() {
            self.read(cx);
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.found.reload();
        let id = self.of.clone();
        let world = self.world.as_ref().map(|world| world.folder.clone());
        let task = Backend::global(cx).run(cx, |host| async move {
            let launcher = host.launcher();
            Ok(Found {
                backups: launcher.world_backups(&id, world.as_deref()).await?,
                worlds: launcher.worlds(&id)?,
            })
        });
        self.reading.start(cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                this.found = Loadable::from_result(found);
                if this.reading.landed() {
                    this.read(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Whether nothing can be changed now.
    fn is_busy(&self, cx: &mut Context<Self>) -> bool {
        ui::is_busy(&self.of, cx)
            || op::is_any(&self.of, cx)
            || super::data_packs::is_any(&self.of, cx)
    }

    fn rows(&self) -> Vec<Row> {
        let mut rows: Vec<_> = self.top.iter().map(|_| Row::Top).collect();
        rows.push(Row::Head);
        match &self.found {
            Loadable::Ready(found) if found.backups.is_empty() => rows.push(Row::Nothing),
            Loadable::Ready(found) => {
                rows.extend((0..found.backups.len()).map(Row::Backup));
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
        let content = match (row, &self.found) {
            (Row::Top, _) => return div().children(self.top.clone()).into_any_element(),
            (Row::Head, _) => {
                let slice = ui::slice(true, true, self.render_head(cx));
                return self.coming.place(slice, |_| true).into_any_element();
            }
            (Row::Nothing, _) => ui::nothing(t("noBackups")).debug_selector(|| "no-backups".into()),
            (Row::Backup(index), Loadable::Ready(found)) => {
                let backup = found.backups[index].clone();
                let is_there = found.worlds.contains(&backup.world);
                self.render_backup(backup, is_there, cx)
            }
            (Row::Note, _) => {
                let note = match ui::is_running(&self.of, cx) {
                    true => "worldsWhileRunning",
                    false => "backupsKept",
                };
                muted(t(note)).w_full().pt_2()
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
            "backups-back",
            Tone::Control,
            MdIcon::ArrowBack,
            Round::Toolbar,
            cx,
        )
        .debug_selector(|| "backups-back".into())
        .accessibility_label(t("backToWorlds"))
        .tooltip(t("backToWorlds"))
        .on_click(cx.listener(|_, _, _, cx| cx.emit(Back)));
        let has_any = matches!(&self.found, Loadable::Ready(found) if !found.backups.is_empty());
        let id = self.of.clone();
        let folder = widgets::round_button(
            "backups-folder",
            Tone::Control,
            MdIcon::Folder,
            Round::Toolbar,
            cx,
        )
        .debug_selector(|| "backups-folder".into())
        .accessibility_label(t("openGameFolder"))
        .tooltip(t("openGameFolder"))
        .on_click(move |_, _, cx| {
            ui::open_folder(id.clone(), |game| Ok(game.join("backups")), cx);
        });
        let (name, whose) = match &self.world {
            Some(world) => (world.name.clone().into(), t("backupsOfWorld")),
            None => (t("backups"), t("backupsOfAll")),
        };
        let name = widgets::heading(name)
            .w_full()
            .truncate()
            .text_lg()
            .font_weight(gpui::FontWeight::EXTRA_BOLD);
        h_flex()
            .w_full()
            .gap_3()
            .child(back)
            .child(div().flex_1().min_w_0().child(name).child(muted(whose)))
            .children(has_any.then_some(folder))
    }

    /// `is_there` is whether the world still is.
    fn render_backup(&self, backup: Backup, is_there: bool, cx: &mut Context<Self>) -> Div {
        let made = made(&backup);
        let name = match &self.world {
            Some(_) => made.clone(),
            None => backup.name.clone().into(),
        };
        let mut facts = Vec::new();
        facts.extend(self.world.is_none().then_some(made));
        facts.extend(backup.is_automatic.then(|| t("backupAutomatic")));
        let version = backup.version.as_ref();
        facts.extend(version.map(|version| format!("Minecraft {version}").into()));
        facts.push(format_size(backup.size).into());

        let restores = InFlight::<Op>::is_any(cx, |op| {
            op.of == self.of && op.act.backup() == Some(&backup.file)
        });
        let busy = self.is_busy(cx);
        let selector = format!("restore-{}", backup.file);
        let button = widgets::wide_button(
            SharedString::from(selector.clone()),
            Tone::Control,
            t("restore"),
            MdIcon::History,
            cx,
        )
        .debug_selector(move || selector)
        .accessibility_label(t_with("restoreLabel", &[("name", &name)]))
        .loading(restores)
        .map(widgets::disabled_when(busy && !restores));
        let id = self.of.clone();
        let button = match is_there {
            true => {
                let backup = backup.clone();
                let menu = button.with_menu(move |menu, _, _| {
                    let (new, old) = ((id.clone(), backup.clone()), (id.clone(), backup.clone()));
                    menu.item(ui::entry(
                        "restore-as-new",
                        t("restoreAsNew"),
                        Some(t("restoreAsNewHint")),
                        MdIcon::Add,
                        move |window, cx| {
                            dialogs::restore_as_new(new.0.clone(), &new.1, window, cx);
                        },
                    ))
                    .item(ui::entry(
                        "restore-in-place",
                        t("restoreInPlace"),
                        None,
                        MdIcon::History,
                        move |window, cx| {
                            dialogs::restore_in_place(old.0.clone(), &old.1, window, cx);
                        },
                    ))
                });
                menu.into_any_element()
            }
            // Nothing makes room for it.
            false => {
                let op = Op {
                    of: id,
                    act: Act::restore_in_place(&backup),
                };
                button
                    .on_click(move |_, _, cx| {
                        InFlight::start(op.clone(), cx);
                    })
                    .into_any_element()
            }
        };
        ui::row(format!("backup-{}", backup.file))
            .child(tile(MdIcon::Archive))
            .child(ui::about(name, ui::line(facts.join(" · "))).min_w(rems(8.)))
            .child(h_flex().flex_none().child(button))
    }
}

/// "Today, 11:21".
pub fn made(backup: &Backup) -> SharedString {
    let day = dates::day(dates::day_of(backup.made));
    format!("{day}, {}", dates::time(backup.made)).into()
}

impl Render for Backups {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.coming.frame(window, cx);
        let rows = self.rows();
        self.list.show(&mut self.rows, rows);
        div()
            .debug_selector(|| "backups".into())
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
