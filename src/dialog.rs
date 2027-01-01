//! The app's dialogs: a heading, a body, and Cancel before a confirm button, in
//! the middle of the window and no larger than they have to be.
//!
//! The keyboard works alike in all of them. Enter confirms, from a text field
//! too, unless the focused control takes it: Cancel cancels, a select opens.
//! Escape and a press outside the dialog cancel.
//!
//! An [`Ask`] owns its frame and its keyboard. [`Ask::open_form`] is for one that
//! stays open while what it asked for runs.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Div, FontWeight, InteractiveElement as _, IntoElement, List, ListState,
    ParentElement as _, Pixels, Rems, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Subscription, Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    WindowExt as _,
    dialog::{Dialog, DialogFooter, DialogId},
    scroll::{Scrollbar, ScrollbarMode},
    v_flex,
};

#[cfg(feature = "launcher")]
use crate::launcher;
use crate::{
    i18n::t,
    social,
    theme::{self, Tone, mix},
    widgets,
};

/// Whether a form can be confirmed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ready {
    Yes,
    /// Something is missing or wrong in it.
    No,
    /// It was confirmed, and what that started still runs.
    Working,
}

/// What the confirm button says now.
type Confirm = Box<dyn Fn(&App) -> SharedString>;
type Notes = Box<dyn Fn(&App) -> Vec<Div>>;
type OnCancel = Box<dyn FnOnce(&mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Plain,
    Destructive,
    /// Only closes.
    Reading,
}

/// What a dialog is about that can be hidden while it is open.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum About {
    Anything,
    #[cfg(feature = "launcher")]
    Launcher,
    Friends,
    #[cfg(feature = "launcher")]
    PlayingTogether,
}

impl About {
    fn is_shown(self, cx: &App) -> bool {
        match self {
            Self::Anything => true,
            #[cfg(feature = "launcher")]
            Self::Launcher => launcher::is_shown(cx),
            Self::Friends => social::is_shown(cx),
            #[cfg(feature = "launcher")]
            Self::PlayingTogether => social::can_play_together(cx),
        }
    }

    fn on_hidden(
        self,
        window: &mut Window,
        cx: &mut App,
        hidden: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Option<Subscription> {
        Some(match self {
            Self::Anything => return None,
            #[cfg(feature = "launcher")]
            Self::Launcher => launcher::on_hidden(window, cx, hidden),
            Self::Friends => social::on_hidden(social::is_shown, window, cx, hidden),
            #[cfg(feature = "launcher")]
            Self::PlayingTogether => {
                social::on_hidden(social::can_play_together, window, cx, hidden)
            }
        })
    }
}

/// A dialog to open: what it asks and what its confirm button says.
pub struct Ask {
    title: SharedString,
    confirm: Confirm,
    kind: Kind,
    about: About,
    /// How wide it is, if not as wide as the others.
    wide: Option<Rems>,
    /// Whether nothing is left to cancel.
    is_over: Box<dyn Fn(&App) -> bool>,
    notes: Notes,
    /// Whether a press outside it doesn't cancel.
    stays: bool,
    /// Taken by the first answer: until the next frame a second press still
    /// reaches the closed dialog, and must not close the one that followed.
    on_cancel: Rc<Cell<Option<OnCancel>>>,
}

impl Ask {
    /// With a green confirm button.
    pub fn new(title: impl Into<SharedString>, confirm: impl Into<SharedString>) -> Self {
        let confirm = confirm.into();
        Self {
            title: title.into(),
            confirm: Box::new(move |_| confirm.clone()),
            kind: Kind::Plain,
            about: About::Anything,
            wide: None,
            is_over: Box::new(|_| false),
            notes: Box::new(|_| Vec::new()),
            stays: false,
            on_cancel: Rc::new(Cell::new(Some(Box::new(|_, _| {})))),
        }
    }

    /// Before an action that can't be undone: with a red confirm button.
    pub fn destructive(title: impl Into<SharedString>, confirm: impl Into<SharedString>) -> Self {
        Self {
            kind: Kind::Destructive,
            ..Self::new(title, confirm)
        }
    }

    /// Over something to look at, which asks nothing: with only a button that
    /// closes it.
    pub fn reading(title: impl Into<SharedString>) -> Self {
        Self {
            kind: Kind::Reading,
            ..Self::new(title, t("close"))
        }
    }

    /// Shows `body` in a dialog for [`Self::reading`].
    pub fn show<B: IntoElement>(
        title: impl Into<SharedString>,
        body: impl Fn(&mut Window, &mut App) -> B + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        Self::reading(title).open(body, |_, _| {}, window, cx)
    }

    /// With a confirm button that says how much it would do.
    pub fn confirm_with(self, confirm: impl Fn(&App) -> SharedString + 'static) -> Self {
        Self {
            confirm: Box::new(confirm),
            ..self
        }
    }

    /// Runs `on_cancel` once the dialog is closed any other way than by
    /// confirming it.
    pub fn on_cancel(self, on_cancel: impl FnOnce(&mut Window, &mut App) + 'static) -> Self {
        self.on_cancel.set(Some(Box::new(on_cancel)));
        self
    }

    /// About something of the launcher, so it is only open while that is shown.
    #[cfg(feature = "launcher")]
    pub fn of_launcher(self) -> Self {
        self.about(About::Launcher)
    }

    /// Is only open while what it is about is shown.
    pub fn about(self, about: About) -> Self {
        Self { about, ..self }
    }

    /// Has room for long texts, so that what there is to choose between is in
    /// sight together.
    #[cfg(feature = "launcher")]
    pub fn wide(self) -> Self {
        Self {
            wide: Some(LONG_TEXTS),
            ..self
        }
    }

    /// With only the confirm button while `is_over`, which then has to close it.
    #[cfg(feature = "launcher")]
    pub fn over_when(self, is_over: impl Fn(&App) -> bool + 'static) -> Self {
        Self {
            is_over: Box::new(is_over),
            ..self
        }
    }

    /// Isn't cancelled by a press outside it, which the second press of a double
    /// click on what opened it can be.
    #[cfg(feature = "launcher")]
    pub fn stays(self) -> Self {
        Self {
            stays: true,
            ..self
        }
    }

    /// What to know before answering, on a strip with the buttons.
    pub fn notes(self, notes: impl Fn(&App) -> Vec<Div> + 'static) -> Self {
        Self {
            notes: Box::new(notes),
            ..self
        }
    }

    /// Opens the dialog around `body`. Confirming closes it before
    /// `on_confirm` runs, which may open the next one.
    pub fn open<B: IntoElement>(
        self,
        body: impl Fn(&mut Window, &mut App) -> B + 'static,
        on_confirm: impl FnOnce(&mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) {
        let on_confirm = Cell::new(Some(on_confirm));
        let on_cancel = self.on_cancel.clone();
        self.open_as(
            QUESTION,
            body,
            |_| Ready::Yes,
            move |id, window, cx| {
                if let Some(on_confirm) = on_confirm.take() {
                    on_cancel.take();
                    window.close_dialog_by_id(id, cx);
                    on_confirm(window, cx);
                }
            },
            window,
            cx,
        );
    }

    /// Opens a dialog that can only be confirmed while it is `ready`, and
    /// that then stays open until `on_confirm`, or what it starts, closes the
    /// one it is given. While that works, a press outside doesn't cancel it.
    /// Answers which one it is, unless what it is about is hidden.
    pub fn open_form<B: IntoElement>(
        self,
        body: impl Fn(&mut Window, &mut App) -> B + 'static,
        ready: impl Fn(&App) -> Ready + 'static,
        on_confirm: impl Fn(DialogId, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<DialogId> {
        self.open_as(FORM, body, ready, on_confirm, window, cx)
    }

    fn open_as<B: IntoElement>(
        self,
        wide: Rems,
        body: impl Fn(&mut Window, &mut App) -> B + 'static,
        ready: impl Fn(&App) -> Ready + 'static,
        on_confirm: impl Fn(DialogId, &mut Window, &mut App) + 'static,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<DialogId> {
        if !self.about.is_shown(cx) {
            return None;
        }
        let wide = self.wide.unwrap_or(wide);
        let ready = Rc::new(ready);
        let on_cancel = self.on_cancel.clone();
        let id = Rc::new(Cell::new(None));
        let end = {
            let (id, on_cancel) = (id.clone(), on_cancel.clone());
            self.about.on_hidden(window, cx, move |window, cx| {
                if let (Some(id), Some(on_cancel)) = (id.get(), on_cancel.take()) {
                    window.close_dialog_by_id(id, cx);
                    on_cancel(window, cx);
                }
            })
        };
        let confirm = Rc::new({
            let (id, ready) = (id.clone(), ready.clone());
            move |window: &mut Window, cx: &mut App| {
                if let Some(id) = id.get()
                    && ready(cx) == Ready::Yes
                {
                    on_confirm(id, window, cx);
                }
            }
        });
        let opened = window.open_dialog(cx, move |dialog, window, cx| {
            // Lives as long as the dialog.
            let _ = &end;
            let tone = match self.kind {
                Kind::Plain => Tone::Positive,
                Kind::Destructive => Tone::Alert,
                Kind::Reading => Tone::Control,
            };
            let ready = ready(cx);
            let (entered, pressed) = (confirm.clone(), confirm.clone());
            let (dismissed, cancelled) = (on_cancel.clone(), on_cancel.clone());
            let confirm_button = widgets::dialog_button("confirm", tone, (self.confirm)(cx), cx)
                .debug_selector(|| "confirm".into())
                .loading(ready == Ready::Working)
                .map(widgets::disabled_when(ready != Ready::Yes))
                .on_click(move |_, window, cx| pressed(window, cx));
            let cancels = self.kind != Kind::Reading && !(self.is_over)(cx);
            let cancel_button = widgets::dialog_button("cancel", Tone::Control, t("cancel"), cx)
                .debug_selector(|| "cancel".into())
                // Stands first but is reached last: the dialog opens on its
                // first stop, where Enter has to confirm.
                .tab_index(1)
                .on_click(move |_, window, cx| {
                    if let Some(on_cancel) = cancelled.take() {
                        window.close_dialog(cx);
                        on_cancel(window, cx);
                    }
                });
            let buttons = DialogFooter::new()
                .flex_wrap()
                .children(cancels.then_some(cancel_button))
                .child(confirm_button);
            // A long list of files must not push the buttons out of a small window.
            let room = room_for_notes(window);
            let notes = (self.notes)(cx);
            let notes = (!notes.is_empty()).then(|| {
                let notes = v_flex()
                    .id("dialog-notes")
                    .debug_selector(|| "dialog-notes".into())
                    .max_h(room)
                    .overflow_y_scroll()
                    .gap_2p5()
                    .children(notes);
                v_flex()
                    .mx(rems(-PADDING))
                    .mb(rems(-PADDING))
                    .px(rems(PADDING))
                    .pt_3p5()
                    .pb_4()
                    .gap_4()
                    .rounded_b(theme::radius(CORNERS))
                    .bg(theme::strip())
                    .child(notes)
            });
            let footer = match notes {
                Some(notes) => notes.child(buttons).into_any_element(),
                None => buttons.into_any_element(),
            };
            frame(dialog, wide, window)
                .overlay_closable(!self.stays && ready != Ready::Working)
                .title(
                    widgets::heading(self.title.clone())
                        .text_lg()
                        .font_weight(FontWeight::BOLD),
                )
                .child(div().min_w_0().pt_1().text_sm().child(body(window, cx)))
                // `true` would close the dialog and go on to `on_close`.
                .on_ok(move |_, window, cx| {
                    entered(window, cx);
                    false
                })
                .on_close(move |_, window, cx| {
                    if let Some(on_cancel) = dismissed.take() {
                        on_cancel(window, cx);
                    }
                })
                .footer(footer)
        });
        id.set(Some(opened));
        Some(opened)
    }
}

/// What every dialog is drawn on, at most `wide`.
pub fn frame(dialog: Dialog, wide: Rems, window: &Window) -> Dialog {
    let p = theme::palette();
    dialog
        .centered()
        .close_button(false)
        .bg(p.surface)
        .border_color(mix(p.surface, p.text, 0.16))
        .rounded(theme::radius(CORNERS))
        .p(rems(PADDING))
        .w(width(wide, window))
}

/// A body that is one text.
pub fn text(message: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> Div {
    let message = message.into();
    move |_, _| div().min_w_0().child(message.clone())
}

/// Around what a dialog holds, in rems.
pub const PADDING: f32 = 1.25;
/// How round it is, in rems.
const CORNERS: f32 = 1.25;

/// How wide a question is.
const QUESTION: Rems = rems(27.);
/// How wide a dialog with something to fill in or to choose from is.
const FORM: Rems = rems(31.);
/// See [`Ask::wide`].
#[cfg(feature = "launcher")]
const LONG_TEXTS: Rems = rems(44.);
/// How high a body can be before the heading and the buttons leave the window.
pub fn room(window: &Window) -> Pixels {
    let rem = window.rem_size();
    let room = window.viewport_size().height - rems(12.75).to_pixels(rem);
    room.max(rems(6.).to_pixels(rem))
}

fn room_for_notes(window: &Window) -> Pixels {
    window.viewport_size().height * 0.4
}

/// [`room`] beside as many [`Ask::notes`] as there can be.
#[cfg(feature = "launcher")]
pub fn room_beside_notes(window: &Window) -> Pixels {
    let rem = window.rem_size();
    let room = room(window) - room_for_notes(window) - rems(2.125).to_pixels(rem);
    room.max(rems(4.).to_pixels(rem))
}

/// `parts` in `room`, with a scrollbar beside them that stays when that is too
/// little: the dialog's own shows only while it scrolls, and a body that is cut
/// off between two parts looks like all of it.
pub fn scrolling<E: IntoElement>(
    id: &'static str,
    scroll: &ScrollHandle,
    room: Pixels,
    parts: impl IntoIterator<Item = E>,
) -> Div {
    let gutter = rems(0.75);
    let bar = Scrollbar::vertical(scroll)
        .mode(ScrollbarMode::Always)
        .viewport_from_layout();
    div()
        .relative()
        .mx(-gutter)
        .child(
            div()
                .id(id)
                .max_h(room)
                .px(gutter)
                .track_scroll(scroll)
                .overflow_y_scroll()
                .children(parts),
        )
        .child(div().absolute().inset_0().child(bar))
}

/// [`scrolling`] for a list with too many rows to lay out all of them, which
/// fills `room`.
pub fn scrolling_list(state: &ListState, room: Pixels, rows: List) -> Div {
    let gutter = rems(0.75);
    let bar = Scrollbar::vertical(state)
        .mode(ScrollbarMode::Always)
        .viewport_from_layout();
    div()
        .relative()
        .mx(-gutter)
        .child(div().h(room).child(rows.size_full().px(gutter)))
        .child(div().absolute().inset_0().child(bar))
}

/// A width that scales with the UI scale and stays inside the window.
fn width(width: Rems, window: &Window) -> Pixels {
    let rem = window.rem_size();
    (width * rem).min((window.viewport_size().width - rems(2.) * rem).max(px(0.)))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{AppContext as _, Context, Modifiers, Render, TestAppContext, VisualTestContext};
    use gpui_component::input::{Input, InputState};

    use super::*;

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    type Answers = Rc<RefCell<Vec<&'static str>>>;

    /// An active window to open dialogs in.
    fn window(dir: &std::path::Path, cx: &mut TestAppContext) -> VisualTestContext {
        let (_, mut cx) = crate::test_app::open(dir, cx, |_, _| Blank);
        cx.update(|window, _| window.activate_window());
        cx
    }

    fn is_open(cx: &mut VisualTestContext) -> bool {
        cx.update(|window, cx| window.has_active_dialog(cx))
    }

    /// Presses `keys` as a keyboard does. A focused button is clicked when
    /// Enter is let go.
    fn press(keys: &'static str, cx: &mut VisualTestContext) {
        for key in keys.split(' ') {
            let keystroke = gpui::Keystroke::parse(key).unwrap();
            cx.simulate_event(gpui::KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
                prefer_character_input: false,
            });
            cx.simulate_event(gpui::KeyUpEvent { keystroke });
            cx.run_until_parked();
        }
    }

    fn click(button: &'static str, cx: &mut VisualTestContext) {
        let at = cx.debug_bounds(button).expect(button).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    /// Opens a question over nothing but its two buttons and returns what
    /// `answer` made of it.
    fn answers(
        ask: Ask,
        answer: impl Fn(&mut VisualTestContext),
        cx: &mut VisualTestContext,
    ) -> Vec<&'static str> {
        let answers = Answers::default();
        cx.update(|window, cx| {
            let (confirmed, cancelled) = (answers.clone(), answers.clone());
            ask.on_cancel(move |_, _| cancelled.borrow_mut().push("cancelled"))
                .open(
                    text("For good."),
                    move |_, _| confirmed.borrow_mut().push("confirmed"),
                    window,
                    cx,
                )
        });
        cx.run_until_parked();
        assert!(is_open(cx));
        answer(cx);
        assert!(!is_open(cx));
        answers.take()
    }

    #[gpui::test]
    fn every_way_to_answer_answers_once(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = window(dir.path(), cx);
        for new in [Ask::new, Ask::destructive] {
            let mut answers = |answer: &dyn Fn(&mut VisualTestContext)| {
                answers(new("Delete?", "Delete"), answer, &mut cx)
            };
            assert_eq!(answers(&|cx| press("enter", cx)), ["confirmed"]);
            assert_eq!(answers(&|cx| press("tab enter", cx)), ["cancelled"]);
            assert_eq!(answers(&|cx| press("escape", cx)), ["cancelled"]);
            assert_eq!(answers(&|cx| click("confirm", cx)), ["confirmed"]);
            assert_eq!(answers(&|cx| click("cancel", cx)), ["cancelled"]);
            let outside = |cx: &mut VisualTestContext| {
                let size = cx.update(|window, _| window.viewport_size());
                let corner = gpui::point(size.width - px(10.), size.height - px(10.));
                cx.simulate_click(corner, Modifiers::default());
                cx.run_until_parked();
            };
            assert_eq!(answers(&outside), ["cancelled"]);
        }
    }

    #[gpui::test]
    fn a_double_click_leaves_the_next_question_open(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = window(dir.path(), cx);
        for button in ["confirm", "cancel"] {
            let answers = Answers::default();
            let next = |answer: &'static str| {
                let answers = answers.clone();
                move |window: &mut Window, cx: &mut App| {
                    answers.borrow_mut().push(answer);
                    Ask::new("And this?", "Yes").open(text("Next."), |_, _| {}, window, cx);
                }
            };
            cx.update(|window, cx| {
                Ask::new("Delete?", "Delete")
                    .on_cancel(next("cancel"))
                    .open(text("For good."), next("confirm"), window, cx)
            });
            cx.run_until_parked();
            let position = cx.debug_bounds(button).unwrap().center();
            // Both clicks arrive before a frame is drawn.
            cx.update(|window, cx| {
                for click_count in [1, 2] {
                    let down = gpui::MouseDownEvent {
                        position,
                        click_count,
                        ..Default::default()
                    };
                    let up = gpui::MouseUpEvent {
                        position,
                        click_count,
                        ..Default::default()
                    };
                    window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
                    window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
                }
            });
            cx.run_until_parked();
            assert_eq!(*answers.borrow(), [button]);
            assert!(is_open(&mut cx), "{button}");
            press("escape", &mut cx);
            assert!(!is_open(&mut cx), "{button}");
        }
    }

    #[gpui::test]
    fn a_form_is_confirmed_only_while_it_is_ready(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut cx = window(dir.path(), cx);
        let answers = Answers::default();
        let state = cx.new(|_| Ready::No);
        cx.update(|window, cx| {
            let field = cx.new(|cx| InputState::new(window, cx));
            let (confirmed, cancelled) = (answers.clone(), answers.clone());
            let ready = state.clone();
            Ask::new("Invite", "Invite")
                .on_cancel(move |_, _| cancelled.borrow_mut().push("cancelled"))
                .open_form(
                    move |_, _| Input::new(&field),
                    move |cx| *ready.read(cx),
                    move |_, _, _| confirmed.borrow_mut().push("confirmed"),
                    window,
                    cx,
                )
        });
        cx.run_until_parked();
        // The text field has the focus.
        for (ready, confirmed) in [(Ready::No, 0), (Ready::Yes, 1), (Ready::Working, 1)] {
            state.update(&mut cx, |state, cx| {
                *state = ready;
                cx.notify();
            });
            cx.run_until_parked();
            press("enter", &mut cx);
            assert_eq!(answers.borrow().len(), confirmed, "{ready:?}");
            assert!(is_open(&mut cx), "{ready:?}");
        }
        let size = cx.update(|window, _| window.viewport_size());
        let outside = gpui::point(size.width - px(10.), size.height - px(10.));
        cx.simulate_click(outside, Modifiers::default());
        cx.run_until_parked();
        assert!(is_open(&mut cx), "a stray press ended what it does");
        press("escape", &mut cx);
        assert_eq!(*answers.borrow(), ["confirmed", "cancelled"]);
        assert!(!is_open(&mut cx));
    }
}
