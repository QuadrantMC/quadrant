//! The app's snackbar: one message at a time, bottom left, replaced by the
//! next and hidden after a timeout or by its clear button. It leaves as it
//! came, and the next one comes in once it is gone, so that the words of two
//! are never over each other.
//!
//! A game's log has a window of its own, with a snackbar of its own ([`beside`]).
//! What is said goes to whichever of Quadrant's windows was used last.

use std::{rc::Rc, time::Duration};

use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, Global, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Rgba, SharedString, Styled as _, WeakEntity, Window,
    div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, h_flex};

use crate::{
    assets::MdIcon,
    motion::{Leaving, MAKE_WAY, PAGE, Play, Ramp},
    theme::{self, Palette, Tone},
    widgets::{self, Round},
};

mod history;

use history::History;
pub use history::HistoryEntry;

/// How long a snackbar stays up, unless its [`Snack`] says otherwise.
pub const TIMEOUT: Duration = Duration::from_millis(5000);

/// What a snackbar reports, which picks its colour and icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SnackbarKind {
    /// `bg-slate-700`, as for an export in progress.
    Neutral,
    /// `bg-emerald-600` with a check mark.
    Success,
    /// `bg-emerald-600` without one, as a saved modpack is confirmed.
    Saved,
    /// `bg-emerald-600` with a delete icon and no text, as a deleted
    /// modpack is confirmed.
    Deleted,
    /// `bg-red-700`, for a failure.
    Error,
    /// `bg-amber-600`, as for a sync update that was held back or couldn't be
    /// verified.
    Warning,
}

impl SnackbarKind {
    /// The icon drawn before the message.
    pub fn icon(self) -> Option<MdIcon> {
        match self {
            Self::Success => Some(MdIcon::Check),
            Self::Deleted => Some(MdIcon::Delete),
            Self::Saved | Self::Neutral | Self::Error | Self::Warning => None,
        }
    }

    /// The fill and the text's colour.
    fn colors(self, p: &Palette) -> (Rgba, Rgba) {
        match self {
            Self::Neutral => (p.control, p.text),
            Self::Success | Self::Saved | Self::Deleted => (p.positive, p.on_positive),
            Self::Error => (p.destructive_hover, p.on_danger),
            Self::Warning => (p.caution, p.on_accent),
        }
    }
}

/// What a snackbar says.
#[derive(Clone, PartialEq, Debug)]
pub enum Message {
    Text(SharedString),
    /// The export's "Export [archive] 42%", which carries its own icon in
    /// place of the kind's.
    Export {
        percent: u8,
    },
}

impl From<SharedString> for Message {
    fn from(text: SharedString) -> Self {
        Self::Text(text)
    }
}

impl From<&'static str> for Message {
    fn from(text: &'static str) -> Self {
        Self::Text(text.into())
    }
}

impl From<String> for Message {
    fn from(text: String) -> Self {
        Self::Text(text.into())
    }
}

/// The box a snackbar is drawn in, here and in the notifications panel's
/// history: `p-4 rounded-4xl font-bold` on the kind's colour.
pub fn surface(kind: SnackbarKind) -> gpui::Div {
    let (fill, text) = kind.colors(theme::palette());
    div()
        .p_4()
        .rounded(theme::radius_card())
        .bg(fill)
        .text_color(text)
        .font_weight(FontWeight::BOLD)
}

/// A snackbar's icon and words, as the snackbar and the notifications
/// panel's history both draw them.
pub fn content(kind: SnackbarKind, message: &Message) -> gpui::Div {
    let row = div().flex().min_w_0();
    match message {
        Message::Text(text) => row
            .when_some(kind.icon(), |this, icon| {
                this.child(Icon::new(icon).size_5().mx_2().flex_shrink_0())
            })
            .child(div().min_w_0().child(text.clone())),
        Message::Export { percent } => row
            .items_center()
            .child(crate::i18n::t("export"))
            .child(Icon::new(MdIcon::Archive).size_6().mx_2().flex_shrink_0())
            .child(format!("{percent}%")),
    }
}

/// One snackbar to put up.
#[derive(Clone, PartialEq, Debug)]
pub struct Snack {
    pub kind: SnackbarKind,
    pub message: Message,
    pub timeout: Duration,
    /// Whether the notifications panel lists it.
    pub remember: bool,
}

type Press = Rc<dyn Fn(&mut Window, &mut App)>;

/// A button on a snackbar, which sends it away and does something.
#[derive(Clone)]
pub struct Action {
    name: &'static str,
    label: SharedString,
    press: Press,
}

impl Action {
    /// `name` is also what the locales call it.
    pub fn new(name: &'static str, press: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            name,
            label: crate::i18n::t(name),
            press: Rc::new(press),
        }
    }
}

struct Shown {
    generation: u64,
    kind: SnackbarKind,
    message: Message,
    actions: Vec<Action>,
}

/// The window's snackbar. Every `show` starts a new generation, so the timer
/// of a replaced snackbar cannot hide the one that replaced it.
pub struct Snackbar {
    shown: Option<Shown>,
    /// How far `shown` has come in.
    up: Ramp,
    leaving: Leaving<Shown>,
    generation: u64,
    /// How far the export that runs was last.
    exported: Option<u8>,
    history: History,
}

impl Snackbar {
    fn new() -> Self {
        Self {
            shown: None,
            up: Ramp::default(),
            leaving: Leaving::default(),
            generation: 0,
            exported: None,
            history: History::default(),
        }
    }

    /// The snackbars shown lately, oldest first.
    pub fn history(&self) -> &[HistoryEntry] {
        self.history.entries()
    }

    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        cx.notify();
    }

    /// Lists `snackbars` as if they had been shown, for screenshots.
    #[cfg(feature = "screenshot")]
    pub fn preview_history(&mut self, snackbars: &[(SnackbarKind, &str)], cx: &mut Context<Self>) {
        self.history.clear();
        for (kind, message) in snackbars {
            self.history
                .record(*kind, Message::from(message.to_string()));
        }
        cx.notify();
    }

    /// Replaces whatever is up and returns the new snackbar's generation.
    fn replace(
        &mut self,
        kind: SnackbarKind,
        message: Message,
        actions: Vec<Action>,
        cx: &App,
    ) -> u64 {
        self.hide(MAKE_WAY, cx);
        self.generation += 1;
        self.shown = Some(Shown {
            generation: self.generation,
            kind,
            message,
            actions,
        });
        self.generation
    }

    /// Updates an export snackbar that is up with a newer percentage in place
    /// and returns whether it did. The generation stays, so the entrance
    /// doesn't play again and the timer already running still hides it.
    fn update_export(&mut self, kind: SnackbarKind, message: &Message) -> bool {
        match (&mut self.shown, message) {
            (
                Some(Shown {
                    kind: shown_kind,
                    message: shown @ Message::Export { .. },
                    ..
                }),
                Message::Export { .. },
            ) if *shown_kind == kind => {
                *shown = message.clone();
                true
            }
            _ => false,
        }
    }

    /// Whether `message` is of an export whose snackbar was sent away or made
    /// way for another since it started. An export can take minutes, and it
    /// comes back when it is done.
    fn is_unwanted(&mut self, kind: SnackbarKind, message: &Message) -> bool {
        let Message::Export { percent } = *message else {
            return false;
        };
        let runs = kind == SnackbarKind::Neutral;
        let before = std::mem::replace(&mut self.exported, runs.then_some(percent));
        // The one before can have failed anywhere.
        let is_new = percent == 0;
        runs && !is_new && before.is_some_and(|before| before <= percent)
    }

    /// Sends the snackbar that is up away.
    fn hide(&mut self, play: Play, cx: &App) {
        if let Some(shown) = self.shown.take() {
            let up = std::mem::take(&mut self.up);
            self.leaving.leave(shown, up, play, cx);
        }
    }

    /// Hides the snackbar if it is still the one from `generation`.
    fn expire(&mut self, generation: u64, cx: &mut Context<Self>) {
        if generation == self.generation {
            self.hide(PAGE, cx);
            cx.notify();
        }
    }

    /// Hides whatever is up, for screenshots.
    #[cfg(feature = "screenshot")]
    pub fn preview_gone(&mut self, cx: &mut Context<Self>) {
        self.hide(PAGE, cx);
        cx.notify();
    }
}

impl Shown {
    fn draw(&self, window: &Window, cx: &Context<Snackbar>) -> gpui::Div {
        let rem = window.rem_size();
        // `bottom-8 left-8 max-w-[min(36rem,calc(100vw-4rem))]`
        let max_width = (rems(36.) * rem).min(window.viewport_size().width - rems(4.) * rem);
        let generation = self.generation;
        let clear = widgets::round_button(
            ("snackbar-clear", generation),
            Tone::Scrim,
            MdIcon::Clear,
            Round::Window,
            cx,
        )
        .debug_selector(move || format!("snackbar-clear-{generation}"))
        .on_click(cx.listener(move |this, _, _, cx| this.expire(generation, cx)));
        let actions = self.actions.iter().map(|action| {
            let press = action.press.clone();
            let label = action.label.clone();
            widgets::small_pill_button(action.name, Tone::Scrim, label, None, cx)
                .debug_selector(|| format!("snackbar-{}", action.name))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.expire(generation, cx);
                    let press = press.clone();
                    // It may show a snackbar, and this one is being updated.
                    window.defer(cx, move |window, cx| press(window, cx));
                }))
        });
        let actions = (!self.actions.is_empty())
            .then(|| h_flex().flex_wrap().gap_2().occlude().children(actions));
        surface(self.kind)
            .absolute()
            .bottom_8()
            .left_8()
            .max_w(max_width)
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        h_flex()
                            .flex_wrap()
                            .min_w_0()
                            .gap_x_4()
                            .gap_y_2()
                            .child(content(self.kind, &self.message))
                            .children(actions),
                    )
                    // A click on it isn't one on the page under it as well.
                    .child(div().flex_shrink_0().occlude().child(clear)),
            )
    }
}

struct GlobalSnackbar {
    /// The main window's, which remembers what every other one said too.
    main: Entity<Snackbar>,
    /// That of another window, while it was used last.
    beside: Option<WeakEntity<Snackbar>>,
}

impl Global for GlobalSnackbar {}

/// Creates the app's snackbar. Call once at startup, before `show` or `view`.
pub fn install(cx: &mut App) {
    let snackbar = cx.new(|_| Snackbar::new());
    cx.set_global(GlobalSnackbar {
        main: snackbar,
        beside: None,
    });
}

/// The snackbar view, for the root to draw over the page.
pub fn view(cx: &App) -> Entity<Snackbar> {
    cx.global::<GlobalSnackbar>().main.clone()
}

/// The snackbar of a window beside the main one. It has what is said from the
/// time the window is used until the main one is ([`speak_in_main`]), or
/// another.
#[cfg(feature = "launcher")]
pub fn beside<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Entity<Snackbar> {
    let snackbar = cx.new(|_| Snackbar::new());
    let speaker = snackbar.downgrade();
    cx.observe_window_activation(window, move |_, window, cx| {
        if window.is_window_active() {
            cx.global_mut::<GlobalSnackbar>().beside = Some(speaker.clone());
        }
    })
    .detach();
    snackbar
}

/// Has the main window say what there is to say again, once it is used.
pub fn speak_in_main<V: 'static>(window: &mut Window, cx: &mut Context<V>) {
    cx.observe_window_activation(window, |_, window, cx| {
        if window.is_window_active() {
            cx.global_mut::<GlobalSnackbar>().beside = None;
        }
    })
    .detach();
}

/// What the snackbar that is up says.
#[cfg(test)]
pub fn text(cx: &App) -> Option<SharedString> {
    match &view(cx).read(cx).shown.as_ref()?.message {
        Message::Text(text) => Some(text.clone()),
        Message::Export { .. } => None,
    }
}

/// Presses the button `name` of the snackbar that is up, for the test of a page
/// that is shown without one.
#[cfg(test)]
pub fn press(name: &str, window: &mut Window, cx: &mut App) {
    let shown = view(cx).read(cx).shown.as_ref().expect("a snackbar");
    let action = shown.actions.iter().find(|action| action.name == name);
    let press = action.expect("the button").press.clone();
    press(window, cx);
}

/// Shows `message`, replacing the current snackbar, and hides it after the
/// timeout. The notifications panel remembers it.
pub fn show(cx: &mut App, kind: SnackbarKind, message: impl Into<SharedString>) {
    present(
        cx,
        Snack {
            kind,
            message: Message::Text(message.into()),
            timeout: TIMEOUT,
            remember: true,
        },
    );
}

/// An amber one that stays longer, for what the user may not have looked at.
pub fn warning(text: SharedString) -> Snack {
    Snack {
        kind: SnackbarKind::Warning,
        message: Message::Text(text),
        timeout: Duration::from_millis(15_000),
        remember: true,
    }
}

/// Says that something was done, with buttons for what the user may want next,
/// such as to undo it. It stays long enough to decide.
pub fn offer(
    cx: &mut App,
    kind: SnackbarKind,
    message: impl Into<SharedString>,
    actions: Vec<Action>,
) {
    let snack = Snack {
        kind,
        message: Message::Text(message.into()),
        timeout: Duration::from_millis(10_000),
        remember: true,
    };
    put_up(cx, snack, actions);
}

/// Only lists `snack` in the notifications panel, for what the user sees anyway.
#[cfg(feature = "launcher")]
pub fn remember(cx: &mut App, snack: Snack) {
    record(cx, snack.kind, snack.message);
}

fn record(cx: &mut App, kind: SnackbarKind, message: Message) {
    view(cx).update(cx, |snackbar, cx| {
        snackbar.history.record(kind, message);
        cx.notify();
    });
}

/// Puts `snack` up in place of the current snackbar until its timeout.
pub fn present(cx: &mut App, snack: Snack) {
    put_up(cx, snack, Vec::new());
}

/// A snackbar that was put up, for who may have to take it back.
#[cfg_attr(not(feature = "launcher"), expect(dead_code))]
pub struct PutUp {
    snackbar: Entity<Snackbar>,
    generation: u64,
}

impl PutUp {
    /// Sends it away, unless another one is up by now.
    #[cfg(feature = "launcher")]
    pub fn withdraw(self, cx: &mut App) {
        let snackbar = self.snackbar;
        snackbar.update(cx, |snackbar, cx| snackbar.expire(self.generation, cx));
    }
}

/// [`present`] with buttons. Give it time enough to press one.
pub fn put_up(cx: &mut App, snack: Snack, actions: Vec<Action>) -> Option<PutUp> {
    let Snack {
        kind,
        message,
        timeout,
        remember,
    } = snack;
    if remember {
        record(cx, kind, message.clone());
    }
    let main = view(cx);
    let beside = cx.global::<GlobalSnackbar>().beside.clone();
    let snackbar = match message {
        // It is told of again and again, and one window is to follow it.
        Message::Export { .. } => main,
        Message::Text(_) => beside.and_then(|it| it.upgrade()).unwrap_or(main),
    };
    let generation = snackbar.update(cx, |snackbar, cx| {
        cx.notify();
        let is_unwanted = snackbar.is_unwanted(kind, &message);
        let is_new = !snackbar.update_export(kind, &message) && !is_unwanted;
        is_new.then(|| snackbar.replace(kind, message, actions, cx))
    });
    let generation = generation?;
    let put_up = PutUp {
        snackbar: snackbar.clone(),
        generation,
    };
    cx.spawn(async move |cx| {
        cx.background_executor().timer(timeout).await;
        snackbar.update(cx, |snackbar, cx| {
            let is_up = snackbar.shown.as_ref().is_some_and(|shown| {
                let is_export = matches!(shown.message, Message::Export { .. });
                is_export && shown.generation == generation
            });
            if is_up {
                // Nobody sent it away, so it comes back with the next percent.
                snackbar.exported = None;
            }
            snackbar.expire(generation, cx)
        });
    })
    .detach();
    Some(put_up)
}

impl Render for Snackbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let leaving = self.leaving.frame(window, cx);
        let leaving = leaving.map(|(gone, placed)| placed.apply(gone.draw(window, cx)));
        let shown = self.shown.as_ref().filter(|_| leaving.is_none());
        let shown = shown.map(|shown| {
            let placed = PAGE.at(self.up.toward(true, PAGE, window, cx));
            placed.apply(shown.draw(window, cx))
        });
        div().absolute().inset_0().children(leaving).children(shown)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Modifiers, Pixels, Point, StatefulInteractiveElement as _, TestAppContext,
        VisualTestContext, px,
    };

    use quadrant_core::events::Progress;

    use super::*;
    use crate::test_app::{at_rest, frame};

    const MS: Duration = Duration::from_millis(1);

    /// The snackbar over a page that counts the clicks it gets.
    struct Page {
        snackbar: Entity<Snackbar>,
        clicks: usize,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = div()
                .id("page")
                .size_full()
                .on_click(cx.listener(|this, _, _, _| this.clicks += 1));
            div().size_full().child(page).child(self.snackbar.clone())
        }
    }

    fn page(cx: &mut TestAppContext) -> (Entity<Page>, &mut VisualTestContext) {
        cx.update(|cx| {
            gpui_component::init(cx);
            install(cx);
        });
        let (page, cx) = cx.add_window_view(|_, cx| Page {
            snackbar: view(cx),
            clicks: 0,
        });
        cx.run_until_parked();
        (page, cx)
    }

    fn put_up(message: &'static str, cx: &mut VisualTestContext) {
        cx.update(|_, cx| show(cx, SnackbarKind::Success, message));
        cx.run_until_parked();
    }

    /// Where the clear button of the snackbar put up as the `nth` is.
    fn clear(nth: usize, cx: &mut VisualTestContext) -> Option<Point<Pixels>> {
        let name = format!("snackbar-clear-{nth}");
        cx.debug_bounds(Box::leak(name.into_boxed_str()))
            .map(|bounds| bounds.center())
    }

    #[gpui::test]
    fn a_snackbar_leaves_as_it_came_and_the_next_one_comes_after_it(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        assert!(!frame(cx, MS), "nothing asks for frames");
        put_up("first", cx);
        let start = clear(1, cx).unwrap();
        assert!(frame(cx, 50 * MS));
        let midway = clear(1, cx).unwrap();
        assert!(midway.y < start.y);
        at_rest(cx);
        let rest = clear(1, cx).unwrap();
        assert_eq!(start.y - rest.y, px(24.));
        assert!(midway.y > rest.y);
        assert!(!frame(cx, 50 * MS), "nothing asks for frames");

        put_up("second", cx);
        assert_eq!(cx.update(|_, cx| text(cx)), Some("second".into()));
        assert_eq!((clear(1, cx), clear(2, cx)), (Some(rest), None));
        assert!(frame(cx, 50 * MS));
        let old = clear(1, cx).unwrap();
        assert!(old.y > rest.y && old.y < start.y);
        assert_eq!(clear(2, cx), None);
        assert!(frame(cx, 50 * MS));
        assert_eq!((clear(1, cx), clear(2, cx).unwrap().y), (None, start.y));
        at_rest(cx);
        assert_eq!(clear(2, cx).unwrap().y, rest.y);

        // Cleared, it lets through at once what is clicked where it was.
        let button = clear(2, cx).unwrap();
        cx.simulate_click(button, Modifiers::default());
        assert_eq!(cx.update(|_, cx| text(cx)), None);
        assert_eq!(page.read_with(cx, |page, _| page.clicks), 0);
        assert_eq!(clear(2, cx), Some(button));
        cx.simulate_click(button, Modifiers::default());
        assert_eq!(page.read_with(cx, |page, _| page.clicks), 1);
        assert!(frame(cx, 50 * MS));
        assert!(clear(2, cx).unwrap().y > button.y);
        at_rest(cx);
        assert_eq!(clear(2, cx), None);
        assert!(!frame(cx, 50 * MS), "nothing asks for frames");
    }

    #[gpui::test]
    fn a_snackbar_goes_when_its_own_time_is_over(cx: &mut TestAppContext) {
        let (_, cx) = page(cx);
        put_up("first", cx);
        cx.executor().advance_clock(TIMEOUT - 100 * MS);
        put_up("second", cx);
        cx.executor().advance_clock(TIMEOUT - 100 * MS);
        cx.run_until_parked();
        // The first one's timer left it up.
        assert_eq!(cx.update(|_, cx| text(cx)), Some("second".into()));
        cx.executor().advance_clock(100 * MS);
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| text(cx)), None);
        at_rest(cx);
        assert_eq!(clear(2, cx), None);

        // A timer after a dismissal changes nothing.
        put_up("third", cx);
        at_rest(cx);
        let button = clear(3, cx).unwrap();
        cx.simulate_click(button, Modifiers::default());
        at_rest(cx);
        cx.executor().advance_clock(TIMEOUT);
        assert!(!frame(cx, MS));
        assert_eq!(cx.update(|_, cx| text(cx)), None);
    }

    #[gpui::test]
    fn a_button_on_a_snackbar_does_its_thing_once_and_sends_it_away(cx: &mut TestAppContext) {
        let (page, cx) = page(cx);
        let done = Rc::new(std::cell::Cell::new(0));
        let undo = done.clone();
        cx.update(|_, cx| {
            let undo = Action::new("cancel", move |_, cx| {
                undo.set(undo.get() + 1);
                show(cx, SnackbarKind::Success, "Back");
            });
            offer(cx, SnackbarKind::Deleted, "Gone", vec![undo]);
        });
        at_rest(cx);
        cx.executor().advance_clock(TIMEOUT);
        cx.run_until_parked();
        assert_eq!(cx.update(|_, cx| text(cx)), Some("Gone".into()));
        let button = cx.debug_bounds("snackbar-cancel").unwrap();
        let clear = cx.debug_bounds("snackbar-clear-1").unwrap();
        assert!(clear.left() > button.right() && clear.top() < button.bottom());
        cx.simulate_click(button.center(), Modifiers::default());
        assert_eq!(cx.update(|_, cx| text(cx)), Some("Back".into()));
        assert_eq!(done.get(), 1);
        assert_eq!(page.read_with(cx, |page, _| page.clicks), 0);
    }

    #[gpui::test]
    fn a_snackbar_is_there_and_gone_at_once_under_reduce_motion(cx: &mut TestAppContext) {
        let (_, cx) = page(cx);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        put_up("first", cx);
        let rest = clear(1, cx).unwrap();
        assert!(!frame(cx, MS), "nothing asks for frames");
        put_up("second", cx);
        assert_eq!((clear(1, cx), clear(2, cx).unwrap().y), (None, rest.y));
        cx.simulate_click(rest, Modifiers::default());
        assert_eq!(clear(2, cx), None);
    }

    #[gpui::test]
    fn an_export_keeps_no_other_snackbar_from_being_read(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        let shown = |percent, cx: &mut gpui::VisualTestContext| {
            cx.update(|_, cx| {
                let progress = Progress::of(percent, 100);
                present(cx, crate::events::export_snack(progress));
                view(cx).read(cx).shown.as_ref().unwrap().message.clone()
            })
        };
        let export = |percent| Message::Export { percent };
        assert_eq!(shown(0, &mut cx), export(0));
        assert_eq!(shown(20, &mut cx), export(20));
        cx.update(|_, cx| show(cx, SnackbarKind::Error, "It failed"));
        assert_eq!(shown(21, &mut cx), Message::from("It failed"));
        assert_eq!(shown(100, &mut cx), export(100));
        assert_eq!(shown(1, &mut cx), export(1), "the next export");
        cx.update(|_, cx| show(cx, SnackbarKind::Error, "It failed"));
        assert_eq!(shown(0, &mut cx), export(0), "another try");
        cx.executor().advance_clock(Duration::from_secs(501));
        cx.run_until_parked();
        assert_eq!(shown(2, &mut cx), export(2), "after its time ran out");
    }

    #[gpui::test]
    fn export_progress_updates_the_snackbar_without_a_new_generation(cx: &mut TestAppContext) {
        let mut snackbar = Snackbar::new();
        let export = |percent| Message::Export { percent };
        let replace = |snackbar: &mut Snackbar, kind, message| {
            cx.update(|cx| snackbar.replace(kind, message, Vec::new(), cx))
        };
        let generation = replace(&mut snackbar, SnackbarKind::Neutral, export(10));
        assert!(snackbar.update_export(SnackbarKind::Neutral, &export(40)));
        assert_eq!(snackbar.generation, generation);
        assert_eq!(snackbar.shown.as_ref().unwrap().message, export(40));
        // Finishing is a snackbar of its own, and so is any other message.
        assert!(!snackbar.update_export(SnackbarKind::Success, &export(100)));
        assert!(!snackbar.update_export(SnackbarKind::Neutral, &Message::from("text")));
        replace(&mut snackbar, SnackbarKind::Error, Message::from("text"));
        assert!(!snackbar.update_export(SnackbarKind::Neutral, &export(50)));
    }

    #[test]
    fn snackbar_kinds_use_the_desktop_apps_colors() {
        let fill = |kind: SnackbarKind| kind.colors(&theme::QUADRANT).0;
        // bg-slate-700, bg-emerald-600, bg-red-700, bg-amber-600
        assert_eq!(fill(SnackbarKind::Neutral), gpui::rgb(0x334155));
        assert_eq!(fill(SnackbarKind::Success), gpui::rgb(0x059669));
        assert_eq!(fill(SnackbarKind::Error), gpui::rgb(0xb91c1c));
        assert_eq!(fill(SnackbarKind::Warning), gpui::rgb(0xd97706));
    }

    #[test]
    fn only_success_carries_a_check_mark_and_delete_its_own_icon() {
        assert_eq!(SnackbarKind::Success.icon(), Some(MdIcon::Check));
        assert_eq!(SnackbarKind::Error.icon(), None);
        assert_eq!(SnackbarKind::Saved.icon(), None);
        assert_eq!(SnackbarKind::Deleted.icon(), Some(MdIcon::Delete));
        assert_eq!(SnackbarKind::Neutral.icon(), None);
    }
}
