//! What the Settings page offers for every game (feature `launcher`): the
//! graphics card, what Quadrant does meanwhile, and the programs that look
//! into a running game. An instance can differ in all but the last.

use gpui::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement as _, ParentElement as _,
    PathPromptOptions, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    launcher::graphics_cards::Card,
    models::{GraphicsCard, WhilePlaying},
    settings::{self, Values},
};
use quadrant_host::launcher::Profiler;

use super::{Op, Settings, SettingsPage, hint, setting, switch_row};
use crate::{
    backend::Backend,
    i18n::t,
    theme::{self, Tone},
    while_playing,
    widgets::{self, Choice, Picker},
};

/// What the page shows of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Games {
    card: GraphicsCard,
    while_playing: WhilePlaying,
    opens_log: bool,
    visualvm: Option<String>,
    jprofiler: Option<String>,
}

impl Games {
    pub fn read(values: &Values) -> Self {
        Self {
            card: settings::LAUNCHER_GRAPHICS_CARD.read(values),
            while_playing: settings::LAUNCHER_WHILE_PLAYING.read(values),
            opens_log: settings::LAUNCHER_OPEN_LOG.read(values),
            visualvm: settings::LAUNCHER_VISUALVM.read(values),
            jprofiler: settings::LAUNCHER_JPROFILER.read(values),
        }
    }

    pub fn show(&mut self, change: &Change) {
        match change.clone() {
            Change::Card(card) => self.card = card,
            Change::WhilePlaying(what) => self.while_playing = what,
            Change::OpensLog(on) => self.opens_log = on,
            Change::Program(Profiler::VisualVm, program) => self.visualvm = program,
            Change::Program(Profiler::JProfiler, program) => self.jprofiler = program,
        }
    }

    fn program(&self, profiler: Profiler) -> Option<&String> {
        match profiler {
            Profiler::VisualVm => self.visualvm.as_ref(),
            Profiler::JProfiler => self.jprofiler.as_ref(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Card(GraphicsCard),
    WhilePlaying(WhilePlaying),
    OpensLog(bool),
    /// Where the program is, or `None` for nowhere.
    Program(Profiler, Option<String>),
}

impl Change {
    pub fn key(&self) -> &'static str {
        match self {
            Self::Card(_) => settings::LAUNCHER_GRAPHICS_CARD.key,
            Self::WhilePlaying(_) => settings::LAUNCHER_WHILE_PLAYING.key,
            Self::OpensLog(_) => settings::LAUNCHER_OPEN_LOG.key,
            Self::Program(Profiler::VisualVm, _) => settings::LAUNCHER_VISUALVM.key,
            Self::Program(Profiler::JProfiler, _) => settings::LAUNCHER_JPROFILER.key,
        }
    }

    pub fn write(self, values: &mut Values) {
        match self {
            Self::Card(card) => settings::LAUNCHER_GRAPHICS_CARD.write(values, card),
            Self::WhilePlaying(what) => settings::LAUNCHER_WHILE_PLAYING.write(values, what),
            Self::OpensLog(on) => settings::LAUNCHER_OPEN_LOG.write(values, on),
            Self::Program(Profiler::VisualVm, program) => {
                settings::LAUNCHER_VISUALVM.write(values, program)
            }
            Self::Program(Profiler::JProfiler, program) => {
                settings::LAUNCHER_JPROFILER.write(values, program)
            }
        }
    }
}

/// The pickers, and what they pick from.
pub struct Controls {
    /// Empty until the system has said which there are.
    cards: Vec<Card>,
    card: Picker<GraphicsCard>,
    while_playing: Picker<WhilePlaying>,
}

impl Controls {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let mut meanwhile = vec![
            Choice::translated("whilePlayingStay", WhilePlaying::Stay),
            Choice::translated("whilePlayingTray", WhilePlaying::Tray),
        ];
        if !while_playing::is_flatpak() {
            meanwhile.push(Choice::translated("whilePlayingQuit", WhilePlaying::Quit));
        }
        let card = Picker::new(
            Vec::new(),
            &GraphicsCard::Automatic,
            pick(Change::Card, cx),
            window,
            cx,
        );
        let while_playing = Picker::new(
            meanwhile,
            &WhilePlaying::Stay,
            pick(Change::WhilePlaying, cx),
            window,
            cx,
        );
        let task = Backend::global(cx).run(cx, |host| async move {
            Ok(host.launcher().graphics_cards().await)
        });
        cx.spawn_in(window, async move |page, cx| {
            let Ok(cards) = task.await else { return };
            let _ = page.update_in(cx, |page, window, cx| page.offer_cards(cards, window, cx));
        })
        .detach();
        Self {
            cards: Vec::new(),
            card,
            while_playing,
        }
    }
}

fn pick<V: 'static>(
    change: fn(V) -> Change,
    cx: &Context<SettingsPage>,
) -> impl Fn(V, &mut App) + use<V> {
    let page = cx.weak_entity();
    move |value, cx| {
        let _ = page.update(cx, |page, cx| page.run(Op::Games(change(value)), cx));
    }
}

/// "The system's choice" and the fast card, by their names.
fn listed(cards: &[Card]) -> Vec<Choice<GraphicsCard>> {
    let named = |key, card: Option<&Card>| match card {
        Some(card) => SharedString::from(format!("{} ({})", t(key), card.name)),
        None => t(key),
    };
    let usual = cards.iter().find(|card| card.is_default);
    let fast = cards.iter().find(|card| card.is_fast);
    vec![
        Choice::new(
            named("graphicsCardAutomatic", usual),
            GraphicsCard::Automatic,
        ),
        Choice::new(named("graphicsCardFast", fast), GraphicsCard::Fast),
    ]
}

impl SettingsPage {
    fn offer_cards(&mut self, cards: Vec<Card>, window: &mut Window, cx: &mut Context<Self>) {
        self.games.cards = cards;
        self.show_games(window, cx);
        cx.notify();
    }

    /// Has the pickers show what is set, in the language in use.
    pub(super) fn show_games(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let super::Loadable::Ready(Settings { games, .. }) = &self.settings else {
            return;
        };
        let (card, meanwhile) = (games.card, games.while_playing);
        let listed = listed(&self.games.cards);
        self.games.card.offer(listed, &card, window, cx);
        self.games.while_playing.select(&meanwhile, window, cx);
    }

    /// Lets the user choose where `profiler` is.
    fn pick_profiler(&mut self, profiler: Profiler, cx: &mut Context<Self>) {
        let options = PathPromptOptions {
            // On macOS either is an app, which is a file to this dialog.
            files: profiler == Profiler::VisualVm || cfg!(target_os = "macos"),
            directories: profiler == Profiler::JProfiler,
            multiple: false,
            prompt: Some(profiler.name().into()),
        };
        self.pick_path(
            options,
            move |path| {
                let path = path.to_string_lossy().into_owned();
                Op::Games(Change::Program(profiler, Some(path)))
            },
            cx,
        );
    }

    fn render_profiler(
        &self,
        profiler: Profiler,
        games: &Games,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = profiler.name();
        let program = games.program(profiler);
        let key = match profiler {
            Profiler::VisualVm => "visualvmWhere",
            Profiler::JProfiler => "jprofilerWhere",
        };
        let place = program.map_or_else(|| t(key), |program| program.clone().into());
        let choose = widgets::pill_button(name, Tone::Control, t("browse"), None, cx)
            .debug_selector(move || format!("choose-{name}"))
            .on_click(cx.listener(move |this, _, _, cx| this.pick_profiler(profiler, cx)));
        let forget = program.is_some().then(|| {
            let id = SharedString::from(format!("forget-{name}"));
            widgets::pill_button(id, Tone::Control, t("profilerForget"), None, cx)
                .debug_selector(move || format!("forget-{name}"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.run(Op::Games(Change::Program(profiler, None)), cx)
                }))
        });
        h_flex()
            .flex_wrap()
            .gap_4()
            .child(
                v_flex()
                    .flex_1()
                    .flex_basis(rems(15.))
                    .min_w_0()
                    .child(name)
                    .child(hint(place)),
            )
            .child(choose)
            .children(forget)
            .into_any_element()
    }

    pub(super) fn render_games(&self, games: &Games, cx: &mut Context<Self>) -> AnyElement {
        // A choice made on this computer before it lost the card still shows.
        let has_choice = self.games.cards.len() > 1 || games.card != GraphicsCard::default();
        let card = has_choice.then(|| {
            let field = v_flex()
                .gap_2()
                .debug_selector(|| "graphics-card".into())
                .child(self.games.card.field())
                .child(hint(t("graphicsCardHint")));
            setting(t("graphicsCard"), field)
        });
        let meanwhile = v_flex()
            .gap_2()
            .child(self.games.while_playing.field())
            .when(games.while_playing == WhilePlaying::Quit, |this| {
                this.child(hint(t("whilePlayingQuitHint")))
            });
        let on = games.opens_log;
        let log = widgets::setting_switch(settings::LAUNCHER_OPEN_LOG.key, on)
            .debug_selector(|| "opens-log".into())
            .on_click(
                cx.listener(move |this, _, _, cx| this.run(Op::Games(Change::OpensLog(!on)), cx)),
            );
        // What is in the Flatpak can't reach either program.
        let profilers = (!while_playing::is_flatpak()).then(|| {
            let programs = Profiler::ALL.map(|profiler| self.render_profiler(profiler, games, cx));
            let field = v_flex()
                .gap_4()
                .p_4()
                .rounded(theme::radius_card())
                .bg(theme::palette().surface)
                .children(programs)
                .child(hint(t("profilersHint")));
            setting(t("profilers"), field)
        });
        div()
            .debug_selector(|| "games".into())
            .children(card)
            .child(setting(t("whilePlaying"), meanwhile))
            .child(switch_row(log, t("openLogOnStart")))
            .children(profilers)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{loadable::Loadable, test_app};

    fn open(
        shown: &[&str],
        dir: &std::path::Path,
        cx: &mut TestAppContext,
    ) -> (Entity<SettingsPage>, VisualTestContext) {
        let (page, mut cx) = test_app::open_showing(shown, dir, cx, SettingsPage::new);
        test_app::wait_for(&mut cx, "the settings", |cx| {
            page.read_with(cx, |page, _| matches!(page.settings, Loadable::Ready(_)))
        });
        cx.run_until_parked();
        (page, cx)
    }

    #[gpui::test]
    fn what_is_chosen_for_every_game_is_saved_and_shown(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open(&["launcher"], dir.path(), cx);
        // One card is no choice, as long as nobody has made it.
        page.update(&mut cx, |page, cx| {
            page.games.cards.clear();
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("graphics-card").is_none());
        assert!(cx.debug_bounds("forget-VisualVM").is_none());

        let changes = [
            Change::Card(GraphicsCard::Fast),
            Change::WhilePlaying(WhilePlaying::Tray),
            Change::OpensLog(true),
            Change::Program(Profiler::VisualVm, Some("/visualvm".to_string())),
            Change::Program(Profiler::JProfiler, Some("/jprofiler".to_string())),
        ];
        page.update(&mut cx, |page, cx| {
            for change in changes {
                page.run(Op::Games(change), cx);
            }
        });
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let expected = Games {
            card: GraphicsCard::Fast,
            while_playing: WhilePlaying::Tray,
            opens_log: true,
            visualvm: Some("/visualvm".to_string()),
            jprofiler: Some("/jprofiler".to_string()),
        };
        test_app::wait_for(&mut cx, "the choices to be saved", |_| {
            Games::read(&host.config_values().unwrap()) == expected
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("graphics-card").is_some());
        assert!(cx.debug_bounds("forget-VisualVM").is_some());
        let picked = page.read_with(&cx, |page, cx| {
            page.games.while_playing.selected(cx).copied()
        });
        assert_eq!(picked, Some(WhilePlaying::Tray));
    }

    #[gpui::test]
    fn a_hidden_launcher_leaves_only_the_proxy(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = open(&[], dir.path(), cx);
        assert!(cx.debug_bounds("network").is_some());
        assert!(cx.debug_bounds("games").is_none());
        assert!(cx.debug_bounds("games-folder").is_none());
    }
}
