//! How the game of an instance starts, and how long it was played: a tab of its
//! entry's page.

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, EventEmitter, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div,
};
use gpui_component::{
    h_flex,
    input::{InputEvent, InputState},
};
use quadrant_core::launcher::{instance::Instance, options::InstanceOptions};
use quadrant_host::launcher::{InstanceInfo, InstanceState};

use super::{
    game::{Game, GameForm},
    options::{OptionsForm, Subject, words},
    performance::Performance,
    player::PlayerChoice,
    ui::{self, last_played, time_played},
};
use crate::{
    assets::MdIcon,
    i18n::t,
    instances::{Change, Group, Instances, Op, Players, mismatch},
    ops::InFlight,
    pages::{
        pack_ui::{clear_field, find_field},
        setting_rows::{Query, Row},
    },
    prefs::Prefs,
    theme::{self, Tone},
    widgets::{self, Inside},
};

const OPTIONS: [Group; 5] = [
    Group::Java,
    Group::Memory,
    Group::Graphics,
    Group::WhilePlaying,
    Group::Backups,
];

/// The options that few people change, which are folded.
const LAUNCH_OPTIONS: [Group; 5] = [
    Group::QuickPlay,
    Group::Window,
    Group::Arguments,
    Group::Environment,
    Group::Commands,
];

pub struct GamePage {
    id: String,
    instances: Entity<Instances>,
    /// The instance as it was when this was last told of a change, once it is
    /// in the list.
    known: Option<InstanceInfo>,
    game: Entity<GameForm>,
    options: Entity<OptionsForm>,
    /// The options as they were when no change of them was under way.
    settled: Option<InstanceOptions>,
    player: Entity<PlayerChoice>,
    performance: Entity<Performance>,
    /// Whether the [`LAUNCH_OPTIONS`] are unfolded.
    is_open: bool,
    /// Finds cards. The page draws it, as it stays there while they scroll.
    search: Entity<InputState>,
}

/// Something else is looked for, so other cards are shown.
pub struct Searched;

impl EventEmitter<Searched> for GamePage {}

impl GamePage {
    /// Of the instance `id`, on the page of the modpack `pack` if it has one.
    pub fn new(
        id: String,
        pack: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let instances = Instances::global(cx);
        cx.observe_in(&instances, window, |this, _, window, cx| {
            this.follow(window, cx)
        })
        .detach();
        InFlight::<Op>::follow(cx);
        let known = instances.read(cx).get(&id).cloned();
        let game = known.as_ref().map(|info| Game::of(&info.instance));
        let game = cx.new(|cx| GameForm::new(game, window, cx).in_rows());
        cx.observe(&game, |_, _, cx| cx.notify()).detach();
        let settled = known.as_ref().map(|info| info.instance.options.clone());
        let own = settled.clone().unwrap_or_default();
        let subject = Subject::Instance(id.clone());
        let options = cx.new(|cx| OptionsForm::new(subject, own, window, cx));
        let account = known.as_ref().and_then(|info| info.instance.account);
        let player = cx.new(|cx| PlayerChoice::new(id.clone(), account, window, cx));
        let performance = cx.new(|cx| Performance::of_game(id.clone(), pack, cx));
        cx.observe(&player, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("settingsSearch")));
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.emit(Searched);
                cx.notify();
            }
        })
        .detach();
        // It follows a language change.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.search.update(cx, |search, cx| {
                search.set_placeholder(t("settingsSearch"), window, cx)
            })
        })
        .detach();
        let mut this = Self {
            id,
            instances,
            known,
            game,
            options,
            settled,
            player,
            performance,
            is_open: false,
            search,
        };
        this.read_worlds(cx);
        this
    }

    /// The game makes worlds, and so does whoever copies them there.
    fn read_worlds(&mut self, cx: &mut Context<Self>) {
        self.options
            .update(cx, |options, cx| options.read_worlds(cx));
    }

    /// The page is shown again. Meanwhile there can be other worlds, accounts to
    /// play with and recordings.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        self.options
            .update(cx, |options, cx| options.revalidate_java(cx));
        self.read_worlds(cx);
        Players::changed(cx);
        self.performance.update(cx, |it, cx| it.read(cx));
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    pub fn search_bar(&self, cx: &App) -> Div {
        let search = self.search.clone();
        let clear = move |window: &mut Window, cx: &mut App| clear_field(&search, window, cx);
        let field = find_field(t("settingsSearch"), &self.search, clear, cx);
        // As the cards under it.
        h_flex()
            .debug_selector(|| "find-setting".into())
            .pl_6()
            .pr_8()
            .pb_4()
            .child(field)
    }

    fn render_nothing(&self, cx: &App) -> AnyElement {
        let search = self.search.clone();
        let clear = widgets::pill_button("clear-search", Tone::Control, t("clearSearch"), None, cx)
            .debug_selector(|| "clear-search".into())
            .on_click(move |_, window, cx| clear_field(&search, window, cx));
        widgets::empty_state(MdIcon::Search, t("settingsNotFound"), "".into())
            .debug_selector(|| "settings-not-found".into())
            .child(div().mt_4().child(clear))
            .into_any_element()
    }

    pub fn toggle_launch_options(&mut self, cx: &mut Context<Self>) {
        self.is_open = !self.is_open;
        cx.notify();
    }

    #[cfg(feature = "screenshot")]
    pub fn find(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.set_value(text.to_string(), window, cx)
        });
    }

    /// Unfolds everything.
    #[cfg(feature = "screenshot")]
    pub fn preview(&mut self, cx: &mut Context<Self>) {
        self.is_open = true;
        self.performance.update(cx, |it, cx| it.toggle(cx));
        cx.notify();
    }

    /// Has the forms show what the instance is now, which may have been changed
    /// elsewhere, such as by what its modpack needs.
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
        let account = |info: &InstanceInfo| info.instance.account;
        if before.as_ref().map(account) != Some(account(&now)) {
            self.player
                .update(cx, |player, cx| player.show(account(&now), cx));
        }
        let instances = self.instances.read(cx);
        let is_settled = instances.is_known() && !instances.is_editing(&self.id, cx);
        let own = &now.instance.options;
        if (self.settled.is_none() || is_settled) && self.settled.as_ref() != Some(own) {
            self.settled = Some(own.clone());
            self.options
                .update(cx, |options, cx| options.follow(own.clone(), window, cx));
        }
        if before.is_some_and(|before| is_running(&before)) && !is_running(&now) {
            self.read_worlds(cx);
            self.performance.update(cx, |it, cx| it.read(cx));
        }
    }

    fn render_version(&self, info: &InstanceInfo, cx: &mut Context<Self>) -> AnyElement {
        let instance = &info.instance;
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
                    let change = Op::Edit {
                        id: id.clone(),
                        change,
                    };
                    Instances::settle(&id, |cx| Instances::change(change, cx), cx);
                });
            h_flex().justify_end().child(save)
        });
        let notes = [
            older.then(mismatch::older_warning),
            is_running(info).then(|| widgets::note(t("changesNextStart"))),
        ];
        ui::section(t("tabVersion"))
            .child(self.game.clone())
            .children(save)
            .children(widgets::strip_below(
                notes.into_iter().flatten(),
                Inside::all(1.25),
                theme::radius_card(),
            ))
            .into_any_element()
    }

    /// The parts of the form about these options, as far as `query` finds them,
    /// also by the `name` of them all.
    fn render_options(
        &self,
        groups: &[Group],
        name: Option<&SharedString>,
        query: &Query,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Row> {
        self.options.update(cx, |options, cx| {
            let rows = groups.iter().map(|group| {
                let words = words(*group).into_iter().chain(name.cloned());
                Row::new(words, options.section(*group, window, cx))
            });
            rows.filter(|row| row.is_found(query)).collect()
        })
    }
}

fn is_running(info: &InstanceInfo) -> bool {
    matches!(info.state, InstanceState::Running { .. })
}

fn render_play_time(instance: &Instance) -> AnyElement {
    let mut parts = vec![last_played(instance.last_played)];
    parts.extend(time_played(instance.seconds_played));
    ui::section_with(t("played"), widgets::hint(parts.join(" · "))).into_any_element()
}

impl Render for GamePage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(info) = self.instances.read(cx).get(&self.id).cloned() else {
            // Until the list is read, or the page has noticed that it is gone.
            return div().into_any_element();
        };
        let query = Query::new(&self.search.read(cx).value());
        let version = [
            t("tabVersion"),
            t("minecraftVersion"),
            t("loader"),
            t("showSnapshots"),
            "Fabric Quilt Forge NeoForge".into(),
        ];
        let mut rows = vec![Row::new(version, self.render_version(&info, cx))];
        rows.extend(self.render_options(&OPTIONS, None, &query, window, cx));
        if self.player.read(cx).is_a_question(cx) {
            rows.push(Row::new([t("minecraftAccount")], self.player.clone()));
        }
        let (title, hint) = (t("tabLaunchOptions"), t("launchOptionsHint"));
        // What is found shows without unfolding it first.
        let launch = (self.is_open || !query.is_empty())
            .then(|| self.render_options(&LAUNCH_OPTIONS, Some(&title), &query, window, cx));
        if query.is_empty() {
            let fold = ui::fold("launch-options", title, hint, self.is_open)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_launch_options(cx)));
            rows.push(Row::new([], fold));
        }
        rows.extend(launch.into_iter().flatten());
        let performance = [
            t("profilers"),
            t("performanceHint"),
            "Flight Recorder VisualVM JProfiler".into(),
        ];
        rows.push(Row::new(performance, self.performance.clone()));
        rows.push(Row::new([t("played")], render_play_time(&info.instance)));
        let rows = rows.into_iter().filter(|row| row.is_found(&query));
        let mut cards: Vec<_> = rows.map(|row| row.element).collect();
        if cards.is_empty() {
            cards.push(self.render_nothing(cx));
        }
        ui::cards("game-settings", cards).into_any_element()
    }
}
