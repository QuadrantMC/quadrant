//! The worlds and servers of a game, in one list. A world or a server is
//! started straight from here, for this one start.

use std::collections::{HashMap, HashSet};

use gpui::{
    AnyElement, AnyView, App, AppContext as _, Context, Div, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, SharedString, Styled as _, Window, div, list,
    px,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _};
use quadrant_core::{
    events::{HostEvent, InstanceChange},
    launcher::{
        servers::{Server, ping::ServerStatus},
        worlds::World,
    },
};

use super::ui;
use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::{describe, t},
    instances::{self, Instances},
    launcher,
    loadable::{Loadable, Reload},
    local_images::LocalImages,
    motion::{Coming, PART},
    ops::{Ended, InFlight},
    pages::{add_files, mod_grid::HintedList, recently_deleted},
    widgets,
};
pub use data_packs::DataPacks;

use backups::Backups;
use op::Op;

mod backups;
mod data_packs;
mod dialogs;
mod op;
#[cfg(feature = "screenshot")]
mod preview;
mod servers;
#[cfg(test)]
mod tests;
mod world;

/// About one row, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(72.);

/// How large the picture of a world or a server is made. The game's own are 64
/// pixels.
const PICTURE: u32 = 256;
/// How many pictures stay that aren't on screen.
const PICTURES: usize = 100;

/// What is open in place of the list.
enum Inside {
    /// The data packs of one world.
    Packs(Entity<DataPacks>),
    /// The backups of one world, or of all.
    Backups(Entity<Backups>),
}

/// The button back to the worlds was pressed in there.
pub struct Back;

/// An item of the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Row {
    /// The head of the page.
    Top,
    /// Stands for all of it while it is read, or when that failed.
    Status,
    Worlds,
    NoWorlds,
    World(usize),
    Servers,
    NoServers,
    Server(usize),
    /// What the page has to say of all of them.
    Whose,
}

impl Row {
    fn is_first(self) -> bool {
        matches!(self, Self::Worlds | Self::Servers | Self::Whose)
    }

    fn rows(game: &Loadable<Game>) -> Vec<Self> {
        let Loadable::Ready(game) = game else {
            return vec![Self::Status];
        };
        let mut rows = vec![Self::Worlds];
        match game.worlds.len() {
            0 => rows.push(Self::NoWorlds),
            worlds => rows.extend((0..worlds).map(Self::World)),
        }
        rows.push(Self::Servers);
        match &game.servers {
            Ok(servers) if !servers.is_empty() => {
                rows.extend((0..servers.len()).map(Self::Server));
            }
            _ => rows.push(Self::NoServers),
        }
        rows
    }
}

/// What was read of a game.
struct Game {
    worlds: Vec<World>,
    servers: Result<Vec<Server>, SharedString>,
}

/// How a server was when it was on screen.
enum Ping {
    Online(ServerStatus),
    Silent,
}

pub struct Worlds {
    /// The instance's.
    id: String,
    /// The modpack that is played with it on this page.
    pack: Option<String>,
    instances: Entity<Instances>,
    game: Loadable<Game>,
    reading: Reload,
    /// What the servers last answered, by their addresses.
    pings: HashMap<String, Ping>,
    /// Those that were asked since the tab was opened.
    asked: HashSet<String>,
    pictures: Entity<LocalImages>,
    list: HintedList,
    rows: Vec<Row>,
    inside: Option<Inside>,
    top: Option<AnyView>,
    whose: Option<AnyView>,
    coming: Coming<()>,
}

impl Worlds {
    pub fn new(id: String, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        cx.observe(&instances, |_, _, cx| cx.notify()).detach();
        InFlight::<instances::Op>::follow(cx);
        // Also after a failure, which can mean that it isn't as it was shown.
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe(&ops, |this, _, _: &Ended<Op>, cx| this.read_again(cx))
            .detach();
        let undone = InFlight::<recently_deleted::Op>::global(cx);
        cx.subscribe(&undone, |this, _, _: &Ended<recently_deleted::Op>, cx| {
            this.read_again(cx)
        })
        .detach();
        add_files::on_added(cx, Self::read_again);
        let events = HostEvents::global(cx);
        cx.subscribe(&events, |this: &mut Self, _, event: &HostEvent, cx| {
            this.heard(event, cx)
        })
        .detach();
        launcher::observe(cx, Self::revalidate);
        let pictures = cx.new(|cx| LocalImages::new(PICTURE, PICTURES, cx));
        cx.observe(&pictures, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            id,
            pack: None,
            instances,
            game: Loadable::Idle,
            reading: Reload::default(),
            pings: HashMap::new(),
            asked: HashSet::new(),
            pictures,
            list: HintedList::new(ROW_HINT),
            rows: Vec::new(),
            inside: None,
            top: None,
            whose: None,
            coming: Coming::default(),
        };
        this.read(cx);
        this
    }

    /// On the page of the modpack `pack` if it has one, whose mods the worlds are
    /// played with.
    pub fn of(mut self, pack: Option<String>) -> Self {
        self.pack = pack;
        self
    }

    /// Has `top`, the head of the page, scroll away over the list.
    pub fn below(mut self, top: AnyView) -> Self {
        self.top = Some(top);
        self
    }

    /// The list on the screen, for the page to have its head where the tab
    /// before had it.
    pub fn with_list<R>(&mut self, cx: &mut App, f: impl FnOnce(&mut HintedList) -> R) -> R {
        match &self.inside {
            Some(Inside::Packs(packs)) => packs.update(cx, |packs, _| f(packs.list())),
            Some(Inside::Backups(backups)) => backups.update(cx, |backups, _| f(backups.list())),
            None => f(&mut self.list),
        }
    }

    /// Has all but the head come in, as another tab was shown until now.
    pub fn come_in(&mut self) {
        self.coming.come((), PART);
    }

    /// Has the list end with `whose`, which says who else has these worlds.
    pub fn above(mut self, whose: AnyView) -> Self {
        self.whose = Some(whose);
        self
    }

    fn heard(&mut self, event: &HostEvent, cx: &mut Context<Self>) {
        let HostEvent::Instance(event) = event else {
            return;
        };
        if event.instance == self.id && matches!(event.change, InstanceChange::Ended(_)) {
            // The game makes a new picture of a world it leaves.
            self.pictures
                .update(cx, |pictures, cx| pictures.refresh(cx));
            self.read_again(cx);
        }
    }

    /// Reads the worlds and servers again, as whenever the tab is shown again.
    /// Those on screen are asked once more how they are.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.asked.clear();
        self.read_again(cx);
        match &self.inside {
            Some(Inside::Packs(packs)) => packs.update(cx, |packs, cx| packs.revalidate(cx)),
            Some(Inside::Backups(backups)) => {
                backups.update(cx, |backups, cx| backups.revalidate(cx))
            }
            None => {}
        }
    }

    fn read_again(&mut self, cx: &mut Context<Self>) {
        if self.reading.ask() {
            self.read(cx);
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        if !launcher::is_shown(cx) {
            return;
        }
        self.game.reload();
        let id = self.id.clone();
        let task = Backend::global(cx).run(cx, |host| async move {
            let launcher = host.launcher();
            let (worlds, servers) =
                futures::future::join(launcher.describe_worlds(&id), launcher.servers(&id)).await;
            Ok((worlds?, servers))
        });
        self.reading.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(this.game, Loadable::Ready(_)) {
                    this.coming.come((), PART);
                }
                let game = result.map(|(worlds, servers)| Game {
                    worlds,
                    servers: servers.map_err(describe),
                });
                this.game = Loadable::from_result(game);
                if this.reading.landed() {
                    this.read(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Closes the data packs or the backups, if they are open. The page's own way
    /// back asks this first.
    pub fn back(&mut self, cx: &mut Context<Self>) -> bool {
        let was_open = self.inside.take().is_some();
        if was_open {
            self.coming.come((), PART);
            cx.notify();
        }
        was_open
    }

    fn open_packs(&mut self, world: World, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id.clone();
        let top = self.top.clone();
        let packs = cx.new(|cx| DataPacks::new(id, world, window, cx).below(top));
        cx.subscribe(&packs, |this, _, _: &Back, cx| {
            this.back(cx);
        })
        .detach();
        self.inside = Some(Inside::Packs(packs));
        cx.notify();
    }

    /// Shows the backups of `world`, or of all.
    fn open_backups(&mut self, world: Option<World>, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id.clone();
        let top = self.top.clone();
        let backups = cx.new(|cx| Backups::new(id, world, window, cx).below(top));
        cx.subscribe(&backups, |this, _, _: &Back, cx| {
            this.back(cx);
        })
        .detach();
        self.inside = Some(Inside::Backups(backups));
        cx.notify();
    }

    /// Whether nothing can be changed now, with a game's worlds as they are.
    fn is_busy(&self, cx: &mut Context<Self>) -> bool {
        ui::is_busy(&self.id, cx) || op::is_any(&self.id, cx)
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(&row) = self.rows.get(ix) else {
            return div().into_any_element();
        };
        let last = self.rows.get(ix + 1).is_none_or(|next| next.is_first());
        if let (Row::Whose, Some(whose)) = (row, &self.whose) {
            return whose.clone().into_any_element();
        }
        if let Row::Top = row {
            return div().children(self.top.clone()).into_any_element();
        }
        let content: Div = match (row, &self.game) {
            (Row::Worlds, _) => self.render_worlds_head(cx),
            (Row::NoWorlds, _) => ui::nothing(t("noWorlds")).debug_selector(|| "no-worlds".into()),
            (Row::World(index), Loadable::Ready(game)) => {
                let world = game.worlds[index].clone();
                self.render_world(world, cx)
            }
            (Row::Servers, _) => self.render_servers_head(cx),
            (Row::NoServers, Loadable::Ready(game)) => match &game.servers {
                Ok(_) => ui::nothing(t("noServers")),
                Err(error) => widgets::note(error.clone()).py_3(),
            },
            (
                Row::Server(index),
                Loadable::Ready(Game {
                    servers: Ok(servers),
                    ..
                }),
            ) => {
                let (server, count) = (servers[index].clone(), servers.len());
                self.render_server(index, count, server, cx)
            }
            (_, Loadable::Failed(error)) => {
                let failed = div().pl_6().pr_8().child(widgets::failed_state(error));
                return self.coming.place(failed, |_| true).into_any_element();
            }
            _ => {
                return h_flex()
                    .p_8()
                    .justify_center()
                    .child(widgets::circular_progress("progress"))
                    .into_any_element();
            }
        };
        let slice = ui::slice(row.is_first(), last, content);
        self.coming.place(slice, |_| true).into_any_element()
    }
}

impl Render for Worlds {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.coming.frame(window, cx);
        let view = div()
            .debug_selector(|| "worlds".into())
            .size_full()
            .relative();
        match &self.inside {
            Some(Inside::Packs(packs)) => return view.child(packs.clone()),
            Some(Inside::Backups(backups)) => return view.child(backups.clone()),
            None => {}
        }
        self.pictures
            .update(cx, |pictures, cx| pictures.next_drawing(cx));
        let top = self.top.as_ref().map(|_| Row::Top);
        let mut rows: Vec<_> = top.into_iter().chain(Row::rows(&self.game)).collect();
        rows.extend(self.whose.as_ref().map(|_| Row::Whose));
        self.list.show(&mut self.rows, rows);
        view.child(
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
