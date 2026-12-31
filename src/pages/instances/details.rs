//! One instance: what it is, how it starts, and what its game prints, each on
//! a tab.

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::launcher::instance::Instance;
use quadrant_host::launcher::{InstanceInfo, InstanceState};

use super::{
    dialogs,
    game::{Game, GameForm},
    log_view::LogView,
    menu,
    options::{OptionsForm, Subject},
    ui::{self, last_played, time_played},
};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    instances::{
        Change, Group, Instances, Op,
        mismatch::{self, facts},
        play,
    },
    local_packs::LocalPacks,
    motion,
    ops::InFlight,
    pages::{pack_ui::about, search::controls::option_chip},
    theme::{self, Tone},
    widgets::{self, Choice, Picker, Round},
};

/// The button back to the list was pressed.
pub struct Back;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Overview,
    Version,
    Java,
    LaunchOptions,
    Graphics,
    Log,
}

impl Tab {
    const ALL: [Self; 6] = [
        Self::Overview,
        Self::Version,
        Self::Java,
        Self::LaunchOptions,
        Self::Graphics,
        Self::Log,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Overview => "tabOverview",
            Self::Version => "tabVersion",
            Self::Java => "tabJava",
            Self::LaunchOptions => "tabLaunchOptions",
            Self::Graphics => "tabGraphics",
            Self::Log => "tabLog",
        }
    }

    /// The options on this tab.
    fn groups(self) -> &'static [Group] {
        match self {
            Self::Java => &[Group::Java, Group::Memory],
            Self::LaunchOptions => &[
                Group::QuickPlay,
                Group::Window,
                Group::Arguments,
                Group::Environment,
                Group::Commands,
            ],
            Self::Graphics => &[Group::Graphics],
            Self::Overview | Self::Version | Self::Log => &[],
        }
    }
}

pub struct Details {
    id: String,
    instances: Entity<Instances>,
    /// The instance as it was when this was last told of a change, once it is
    /// in the list.
    known: Option<InstanceInfo>,
    tab: Tab,
    /// Whether another tab was chosen, so that this one comes in. The first one
    /// comes with the page.
    changed_tab: bool,
    game: Entity<GameForm>,
    options: Entity<OptionsForm>,
    log: Entity<LogView>,
    modpack: Picker<Option<String>>,
}

impl EventEmitter<Back> for Details {}

impl Details {
    pub fn new(id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        cx.observe_in(&instances, window, |this, _, window, cx| {
            this.follow(window, cx)
        })
        .detach();
        InFlight::<Op>::follow(cx);
        let known = instances.read(cx).get(&id).cloned();
        let game = known.as_ref().map(|info| Game::of(&info.instance));
        let game = cx.new(|cx| GameForm::new(game, window, cx));
        cx.observe(&game, |_, _, cx| cx.notify()).detach();
        let own = known.as_ref().map(|info| info.instance.options.clone());
        let subject = Subject::Instance(id.clone());
        let options = cx.new(|cx| OptionsForm::new(subject, own.unwrap_or_default(), window, cx));
        let handle = window.window_handle();
        let this = cx.weak_entity();
        let modpack = Picker::searchable(
            Vec::new(),
            &None,
            move |pack, cx| {
                // It may ask, which needs the window that is being updated.
                let this = this.clone();
                cx.defer(move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        let _ = this.update(cx, |this, cx| this.choose_modpack(pack, window, cx));
                    });
                });
            },
            window,
            cx,
        );
        Self {
            log: cx.new(|cx| LogView::new(id.clone(), cx)),
            id,
            instances,
            known,
            tab: Tab::Overview,
            changed_tab: false,
            game,
            options,
            modpack,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn name(&self, cx: &App) -> Option<SharedString> {
        let info = self.instances.read(cx).get(&self.id)?;
        Some(info.instance.name.clone().into())
    }

    /// Whether the instance was in the list, so that it is gone if it isn't
    /// any more.
    pub fn was_seen(&self) -> bool {
        self.known.is_some()
    }

    pub fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.changed_tab |= self.tab != tab;
        self.tab = tab;
        if tab == Tab::LaunchOptions {
            self.read_worlds(cx);
        }
        cx.notify();
    }

    /// The game makes worlds, and so does whoever copies them there.
    fn read_worlds(&self, cx: &mut Context<Self>) {
        self.options
            .update(cx, |options, cx| options.read_worlds(cx));
    }

    /// Has the forms show what the instance is now, which may have been changed
    /// elsewhere, such as by the choice of a modpack.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(now) = self.instances.read(cx).get(&self.id).cloned() else {
            return;
        };
        let before = self.known.replace(now.clone());
        let game = Game::of(&now.instance);
        if before.as_ref().map(|info| Game::of(&info.instance)) != Some(game.clone()) {
            self.game.update(cx, |form, cx| form.choose(game, cx));
        }
        let runs = |info: &InstanceInfo| matches!(info.state, InstanceState::Running { .. });
        match before {
            None => {
                let own = now.instance.options;
                self.options
                    .update(cx, |options, cx| options.show_own(own, window, cx));
            }
            Some(before) if runs(&before) && !runs(&now) => self.read_worlds(cx),
            Some(_) => {}
        }
    }

    fn choose_modpack(
        &mut self,
        pack: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(info) = self.instances.read(cx).get(&self.id).cloned() else {
            return;
        };
        let packs = LocalPacks::global(cx);
        let found = pack.and_then(|name| packs.read(cx).named(&name).cloned());
        match found {
            Some(pack) => dialogs::apply_modpack(&info.instance, &pack, window, cx),
            None => {
                InFlight::start(Op::DetachModpack(self.id.clone()), cx);
            }
        }
        // The picker shows what the instance has until that changed.
        cx.notify();
    }

    fn render_header(&self, info: &InstanceInfo, cx: &mut Context<Self>) -> impl IntoElement {
        let instance = &info.instance;
        let size = Round::Toolbar;
        let back = widgets::round_button("back", Tone::Control, MdIcon::ArrowBack, size, cx)
            .debug_selector(|| "back".into())
            .accessibility_label(t("backToList"))
            .tooltip(t("backToList"))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Back)));
        let play = play::button("open", self.id.clone(), cx).px_6();
        let pack = info.modpack.as_ref();
        let pack = pack.map(|pack| t_with("instanceModpack", &[("name", pack)]));
        let name = about(&instance.name, facts(instance).to_string(), [], pack);
        v_flex()
            .mx_4()
            .my_4()
            .p_5()
            .rounded(theme::radius_card())
            .map(theme::card)
            .bg(theme::palette().surface)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_x_4()
                    .gap_y_3()
                    .child(
                        h_flex()
                            .flex_1()
                            .flex_basis(rems(14.))
                            .min_w_0()
                            .gap_4()
                            .child(back)
                            .child(div().flex_1().min_w_0().child(name)),
                    )
                    .child(h_flex().gap_2().child(play).child(menu::button(info, cx))),
            )
            .child(play::activity(info, |line| line.pt_3()))
    }

    /// `tab`, under the row of tabs, coming in if it was chosen there.
    fn arrive(&self, tab: Div) -> AnyElement {
        let tab = tab.flex_1().min_h_0();
        if !self.changed_tab {
            return tab.into_any_element();
        }
        motion::entering(tab, ("tab", self.tab as usize), motion::PART).into_any_element()
    }

    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tabs = Tab::ALL.map(|tab| {
            option_chip(tab.label(), t(tab.label()), None, tab == self.tab, false)
                .debug_selector(move || tab.label().into())
                .on_click(cx.listener(move |this, _, _, cx| this.show_tab(tab, cx)))
        });
        h_flex().px_4().pb_4().flex_wrap().gap_2().children(tabs)
    }

    /// What is wrong with the instance's mods, and how to mend it.
    fn render_note(&self, info: &InstanceInfo, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (name, text, button, label, op) = match mismatch::note(info) {
            Some(text) => {
                let op = mismatch::take_game(info);
                ("other-game", text, "take-game", "modpackTakeGame", op)
            }
            None => {
                let stray = info.stray_mods.as_ref()?;
                let text = if stray.is_there {
                    let path = stray.target.display().to_string();
                    t_with("instanceModpackElsewhere", &[("path", &path)])
                } else {
                    let name = stray.target.file_name().unwrap_or_default();
                    let name = name.to_string_lossy();
                    t_with("instanceModpackGone", &[("name", &name)])
                };
                let op = Op::DetachModpack(self.id.clone());
                ("stray-mods", text, "own-mods", "instanceOwnMods", op)
            }
        };
        let busy = InFlight::<Op>::global(cx).read(cx).waits(&op);
        let info = info.clone();
        let button = widgets::pill_button(button, Tone::Control, t(label), None, cx)
            .debug_selector(move || button.into())
            .loading(busy)
            .on_click(move |_, window, cx| {
                if info.made_for.is_none() {
                    InFlight::start(op.clone(), cx);
                    return;
                }
                let op = op.clone();
                let then = move |take, _: &mut Window, cx: &mut App| {
                    if take {
                        InFlight::start(op.clone(), cx);
                    }
                };
                mismatch::ask_about(&info, then, window, cx);
            });
        let note = v_flex()
            .debug_selector(move || name.into())
            .gap_3()
            .child(widgets::warning_box(text))
            .child(h_flex().child(button));
        Some(note.into_any_element())
    }

    /// Whether the instance's modpack is always played with it, and which other
    /// ones are.
    fn render_bound(&self, info: &InstanceInfo) -> impl IntoIterator<Item = AnyElement> + use<> {
        let switch = info.modpack.clone().map(|pack| {
            let is_bound = info.instance.is_bound_to(&pack);
            let to = (!is_bound).then(|| self.id.clone());
            let switch = widgets::setting_switch("bound", is_bound)
                .debug_selector(|| "bound".into())
                .on_click(move |_, _, cx| {
                    let bind = Op::Bind {
                        pack: pack.clone(),
                        to: to.clone(),
                        keep: None,
                    };
                    InFlight::start(bind, cx);
                });
            ui::switch_row(switch, t("modpackAlwaysWithIt")).into_any_element()
        });
        let others = info.instance.bound_modpacks().iter();
        let others: Vec<_> = others
            .filter(|bound| info.modpack.as_ref() != Some(bound))
            .cloned()
            .collect();
        let others = (!others.is_empty()).then(|| {
            let names = others.join(", ");
            ui::hint(t_with("instanceAlsoBound", &[("names", &names)])).into_any_element()
        });
        switch.into_iter().chain(others)
    }

    fn render_overview(
        &mut self,
        info: &InstanceInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let instance = &info.instance;
        let mut lines = vec![last_played(instance.last_played)];
        lines.extend(time_played(instance.seconds_played));
        let played = ui::section(t("played")).child(
            v_flex()
                .gap_1()
                .children(lines.into_iter().map(|line| div().child(line))),
        );

        let packs = LocalPacks::global(cx);
        let packs = packs.read(cx).listed();
        let mut choices: Vec<_> = std::iter::once(Choice::translated("noModpack", None))
            .chain(packs.map(|pack| Choice::new(pack.name.clone(), Some(pack.name.clone()))))
            .collect();
        if !choices.iter().any(|choice| choice.value == info.modpack) {
            let name = info.modpack.clone().unwrap_or_default();
            choices.push(Choice::new(name.clone(), Some(name)));
        }
        self.modpack.offer(choices, &info.modpack, window, cx);
        let modpack = ui::section(t("modpack"))
            .child(ui::hint(t("instanceModpackHint")))
            .child(
                self.modpack
                    .field()
                    .debug_selector(|| "instance-modpack".into()),
            )
            .children(self.render_bound(info));

        let id = self.id.clone();
        let label = t("openGameFolder");
        let icon = Some(MdIcon::Folder);
        let open = widgets::pill_button("open-folder", Tone::Control, label, icon, cx)
            .on_click(move |_, _, cx| menu::open_folder(id.clone(), cx));
        let folder = ui::section(t("gameFolder"))
            .child(ui::hint(t("gameFolderHint")))
            .child(h_flex().child(open));
        let notes = self.render_note(info, cx).into_iter();
        notes
            .chain([played, modpack, folder].map(section))
            .collect()
    }

    fn render_version(&self, instance: &Instance, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let form = self.game.read(cx);
        let chosen = form.chosen();
        let now = Game::of(instance);
        let changed = chosen.filter(|chosen| *chosen != now);
        let older = changed.is_some() && form.is_before(&instance.minecraft_version);
        let id = self.id.clone();
        let save = changed.map(|game| {
            let label = t("useVersion");
            let save = widgets::pill_button("save-game", Tone::Positive, label, None, cx)
                .debug_selector(|| "save-game".into())
                .on_click(move |_, _, cx| {
                    let game = game.clone();
                    let change = Change::Game {
                        minecraft_version: game.minecraft_version,
                        loader: game.loader,
                    };
                    let id = id.clone();
                    Instances::change(Op::Edit { id, change }, cx);
                });
            h_flex().child(save)
        });
        let card = ui::section(t("tabVersion"))
            .child(self.game.clone())
            .children(older.then(mismatch::older_warning))
            .children(save);
        vec![section(card)]
    }
}

fn section(section: Div) -> AnyElement {
    section.into_any_element()
}

impl Render for Details {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(info) = self.instances.read(cx).get(&self.id).cloned() else {
            // Until the list is read, or the page has noticed that it is gone.
            return div().into_any_element();
        };
        let page = v_flex()
            .size_full()
            .min_h_0()
            .child(self.render_header(&info, cx))
            .child(self.render_tabs(cx));
        if self.tab == Tab::Log {
            let log = div().px_4().pb_4().child(self.log.clone());
            return page.child(self.arrive(log)).into_any_element();
        }
        let cards = match self.tab {
            Tab::Overview => self.render_overview(&info, window, cx),
            Tab::Version => self.render_version(&info.instance, cx),
            tab => {
                let running = matches!(info.state, InstanceState::Running { .. });
                let note = running
                    .then(|| widgets::warning_note(t("changesNextStart")).into_any_element());
                let groups = self.options.update(cx, |options, cx| {
                    let groups = tab.groups().iter();
                    groups
                        .map(|group| options.section(*group, window, cx))
                        .collect::<Vec<_>>()
                });
                note.into_iter().chain(groups).collect()
            }
        };
        let cards = div()
            .id(self.tab.label())
            .size_full()
            .overflow_y_scrollbar()
            .child(v_flex().px_4().pb_6().gap(px(16.)).children(cards));
        page.child(self.arrive(div().relative().child(cards)))
            .into_any_element()
    }
}
