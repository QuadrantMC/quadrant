//! The lines of a log: colored by how bad they are, searched, and selected with
//! the mouse or the keyboard as in an editor.
//!
//! They are in a monospace font, so that what mods print in columns stays so.
//!
//! Only the lines on the screen are drawn, however long the log is. So what is
//! selected is kept as places in the text (`lines.rs`) and not by the elements,
//! which a line that scrolls away loses. The page around it brings the field to
//! search in, and says so when there is nothing to show.

mod lines;
mod row;

use std::{cell::RefCell, cmp::Ordering, rc::Rc, time::Duration};

use gpui::{
    App, ClipboardItem, Context, DispatchPhase, Entity, FocusHandle, FollowMode,
    InteractiveElement as _, IntoElement, KeyDownEvent, ListAlignment, ListOffset, ListState,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels, Point,
    Render, Styled as _, Task, Window, canvas, div, list, px,
};
use gpui_component::{
    Icon, Theme,
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
    scroll::ScrollableElement as _,
};
use quadrant_core::models::LogLine;

use self::{
    lines::{Lines, Motion, Place},
    row::{Drawn, row},
};
use crate::{
    assets::MdIcon,
    fonts::LogFont,
    i18n::t,
    snackbar::{self, SnackbarKind},
};

/// How often the log moves on while a selection is dragged past its edge.
const DRAG_EVERY: Duration = Duration::from_millis(30);
/// What a line is taken to be high until it was on the screen, so that scrolling
/// past many of them ends up in the right place.
const LINE_HEIGHT: Pixels = px(20.);
/// How far an arrow key moves the log.
const STEP: Pixels = px(48.);

/// A log on the screen.
pub struct LogText {
    lines: Lines,
    list: ListState,
    focus: FocusHandle,
    /// The lines of this frame, from the top, for finding what is under the
    /// pointer.
    drawn: Rc<RefCell<Vec<Drawn>>>,
    /// While the button is down.
    drag: Option<Drag>,
    /// The top of the screen when the log stopped following its newest line for
    /// a selection or a match. It goes on once they are gone, unless the user
    /// has scrolled.
    held_at: Option<Top>,
}

/// The first line on the screen and where it is.
type Top = Option<(u64, Pixels)>;

struct Drag {
    pointer: Point<Pixels>,
    /// Moves the log while the pointer is outside of it.
    scrolling: Option<Task<()>>,
}

impl LogText {
    pub fn new(cx: &mut Context<Self>) -> Self {
        // Another font or size wraps the lines elsewhere.
        cx.observe_global::<LogFont>(|this, cx| this.measure_again(cx))
            .detach();
        cx.observe_global::<Theme>(|this, cx| this.measure_again(cx))
            .detach();
        let list = ListState::new(0, ListAlignment::Top, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        Self {
            lines: Lines::default(),
            list,
            focus: cx.focus_handle(),
            drawn: Rc::default(),
            drag: None,
            held_at: None,
        }
    }

    /// Has the keys scroll the log and select in it.
    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    /// Shows this log instead of the one before, from its end.
    pub fn show(&mut self, lines: Vec<LogLine>, cx: &mut Context<Self>) {
        self.lines.replace(lines);
        self.drag = None;
        self.reset(cx);
    }

    /// Shows this log, which no game adds to, from its start.
    pub fn show_start(&mut self, lines: Vec<LogLine>, cx: &mut Context<Self>) {
        self.show(lines, cx);
        self.list.set_follow_mode(FollowMode::Normal);
        self.list.scroll_to(ListOffset::default());
    }

    /// Adds what a game has printed since. Of more than 5,000 lines the oldest
    /// go, unless the log had more to begin with.
    pub fn add(&mut self, lines: &[LogLine], cx: &mut Context<Self>) {
        let end = self.lines.rows();
        let change = self.lines.add(lines.iter().cloned());
        self.list.splice(end..end, change.added_at_end);
        self.list.splice(0..change.gone_at_start, 0);
        self.list.clone().with_uniform_item_height(LINE_HEIGHT);
        self.settle();
        cx.notify();
    }

    /// Marks `text` in every line that has it, in any letter case.
    pub fn search(&mut self, text: &str, cx: &mut Context<Self>) {
        self.lines.search(text);
        self.settle();
        cx.notify();
    }

    /// Which match [`Self::go_to_match`] is at, from 1, or 0 before it was
    /// called, and how many there are. `None` while nothing is searched for.
    pub fn matches(&self) -> Option<(usize, usize)> {
        self.lines.found()
    }

    /// Shows the next match, or the one before.
    pub fn go_to_match(&mut self, forward: bool, cx: &mut Context<Self>) {
        let from = self.first_on_screen();
        if let Some(place) = self.lines.go_to_match(forward, from) {
            self.settle();
            self.reveal(place.line, true);
            cx.notify();
        }
    }

    pub fn show_errors_only(&mut self, errors_only: bool, cx: &mut Context<Self>) {
        if errors_only != self.lines.errors_only() {
            self.lines.show_errors_only(errors_only);
            self.reset(cx);
        }
    }

    /// Whether there is no line to show: the log is empty or, with only errors
    /// shown, has none.
    pub fn is_empty(&self) -> bool {
        self.lines.rows() == 0
    }

    /// Whether new lines come into view by themselves.
    pub fn is_following(&self) -> bool {
        self.list.is_following_tail()
    }

    /// Where it is scrolled to: the first row on the screen, and how far into it.
    pub fn place(&self) -> (usize, Pixels) {
        let top = self.list.logical_scroll_top();
        (top.item_ix, top.offset_in_item)
    }

    /// Goes to the newest line and stays with those that follow.
    pub fn follow(&mut self, cx: &mut Context<Self>) {
        self.lines.clear_selection();
        self.lines.leave_match();
        self.held_at = None;
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    /// Whether something is selected.
    pub fn has_selection(&self) -> bool {
        self.lines.selected().is_some()
    }

    /// Copies what is selected, or every line on show.
    pub fn copy_shown(&self, cx: &mut App) {
        let selected = self.lines.selected_text();
        copy(selected.unwrap_or_else(|| self.lines.whole_text()), cx);
    }

    /// Copies every line on show and says so.
    pub fn copy_all(&self, cx: &mut Context<Self>) {
        copy(self.lines.whole_text(), cx);
        snackbar::show(cx, SnackbarKind::Success, t("logCopied"));
    }

    fn measure_again(&mut self, cx: &mut Context<Self>) {
        self.list.remeasure();
        cx.notify();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.list
            .reset_with_uniform_height(self.lines.rows(), LINE_HEIGHT);
        self.held_at = None;
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    /// Keeps the log where it is as long as something is selected or found, and
    /// lets it go on after that.
    fn settle(&mut self) {
        let is_held = self.drag.is_some()
            || self.lines.selected().is_some()
            || self.lines.found().is_some_and(|(current, _)| current > 0);
        if is_held {
            if self.list.is_following_tail() {
                self.held_at = Some(self.top());
                self.list.set_follow_mode(FollowMode::Normal);
            }
        } else if let Some(held_at) = self.held_at.take() {
            let place = self.list.logical_scroll_top();
            self.list.set_follow_mode(FollowMode::Tail);
            if self.top() != held_at {
                self.list.scroll_to(place);
            }
        }
    }

    fn top(&self) -> Top {
        let above = self.list.viewport_bounds().top();
        let drawn = self.drawn.borrow();
        let shown = drawn.iter().filter(|line| line.bounds.bottom() > above);
        let first = shown.min_by_key(|line| line.line)?;
        Some((first.line, first.bounds.top()))
    }

    fn first_on_screen(&self) -> u64 {
        let first = || self.lines.in_row(0).map_or(0, |(line, _)| line);
        self.top().map_or_else(first, |(line, _)| line)
    }

    /// Scrolls to a line that isn't on the screen. With `context`, some of what
    /// is above it is shown as well.
    fn reveal(&self, line: u64, context: bool) {
        let row = self.lines.row_of(line);
        let screen = self.list.viewport_bounds();
        let bounds = self.list.bounds_for_item(row);
        let is_shown = bounds
            .is_some_and(|line| line.top() >= screen.top() && line.bottom() <= screen.bottom());
        if is_shown {
            return;
        }
        if bounds.is_some() && !context {
            self.list.scroll_to_reveal_item(row);
            return;
        }
        // How far away it is isn't known, since lines that were never on the
        // screen only have a guess for their height.
        self.list.scroll_to(ListOffset {
            item_ix: if context { row.saturating_sub(4) } else { row },
            offset_in_item: px(0.),
        });
    }

    /// The place in the text nearest to a point of the window, or the character
    /// there.
    fn place_at(&self, point: Point<Pixels>, find: Find) -> Option<Place> {
        let screen = self.list.viewport_bounds();
        let y = point
            .y
            .clamp(screen.top(), screen.bottom().max(screen.top()));
        let drawn = self.drawn.borrow();
        let away = |line: &Drawn| {
            let above = line.bounds.top() - y;
            above.max(y - line.bounds.bottom()).max(px(0.))
        };
        let nearest = drawn.iter().min_by(|a, b| {
            let (a_away, b_away) = (away(a), away(b));
            a_away.partial_cmp(&b_away).unwrap_or(Ordering::Equal)
        })?;
        let text = self.lines.text(nearest.line);
        // It can be gone since it was drawn.
        let end = nearest.cut.unwrap_or(text.len()).min(text.len());
        let point = gpui::point(point.x, y);
        let (Ok(at) | Err(at)) = nearest.layout.index_for_position(point);
        let mut at = text.floor_char_boundary(at.min(end));
        if find == Find::Nearest
            && let Some(next) = text[at..end].chars().next()
        {
            let next = at + next.len_utf8();
            let x = |at| nearest.layout.position_for_index(at);
            if let (Some(left), Some(right)) = (x(at), x(next))
                && left.y == right.y
                && point.x > (left.x + right.x) / 2.
            {
                at = next;
            }
        }
        if at == end {
            at = text.len();
        }
        Some(Place {
            line: nearest.line,
            at,
        })
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let nearest = self.place_at(event.position, Find::Nearest);
        let under = self.place_at(event.position, Find::Under);
        let (Some(nearest), Some(under)) = (nearest, under) else {
            return;
        };
        match event.click_count {
            1 if event.modifiers.shift => self.lines.select_to(nearest),
            1 => self.lines.select_from(nearest),
            2 => self.lines.select_word(under),
            _ => self.lines.select_line(under.line),
        }
        // After a double click, a small movement would take the word away again.
        self.drag = (event.click_count == 1).then_some(Drag {
            pointer: event.position,
            scrolling: None,
        });
        self.settle();
        cx.notify();
    }

    fn mouse_moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.drag.is_none() {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            // The button came up where the window didn't hear of it.
            return self.mouse_up(cx);
        }
        let place = self.place_at(event.position, Find::Nearest);
        let is_outside = self.past_edge(event.position) != px(0.);
        let Some(drag) = &mut self.drag else {
            return;
        };
        drag.pointer = event.position;
        if !is_outside {
            drag.scrolling = None;
        } else if drag.scrolling.is_none() {
            drag.scrolling = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(DRAG_EVERY).await;
                    if this.update(cx, Self::drag_on).is_err() {
                        break;
                    }
                }
            }));
        }
        if let Some(place) = place {
            self.lines.select_to(place);
        }
        cx.notify();
    }

    /// How far above (negative) or below the log a point is.
    fn past_edge(&self, point: Point<Pixels>) -> Pixels {
        let screen = self.list.viewport_bounds();
        (point.y - screen.top()).min(px(0.)) + (point.y - screen.bottom()).max(px(0.))
    }

    fn drag_on(&mut self, cx: &mut Context<Self>) {
        let Some(pointer) = self.drag.as_ref().map(|drag| drag.pointer) else {
            return;
        };
        self.list.scroll_by(self.past_edge(pointer) / 2.);
        if let Some(place) = self.place_at(pointer, Find::Nearest) {
            self.lines.select_to(place);
        }
        cx.notify();
    }

    fn mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.settle();
            cx.notify();
        }
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let (far, shift) = (modifiers.secondary(cx), modifiers.shift);
        if modifiers.alt || (modifiers.control && !far) {
            return;
        }
        let page = self.list.viewport_bounds().size.height - STEP;
        let page_rows = self.drawn.borrow().len().max(2) as isize - 1;
        let (motion, scroll) = match event.keystroke.key.as_str() {
            "c" if far && !shift => return self.copy_selection(cx),
            "a" if far && !shift => {
                self.lines.select_all();
                self.settle();
                return handled(cx);
            }
            "escape" if self.lines.selected().is_some() => {
                self.lines.clear_selection();
                self.settle();
                return handled(cx);
            }
            "home" if !far && shift => (Motion::LineStart, None),
            "end" if !far && shift => (Motion::LineEnd, None),
            "home" => (Motion::Start, None),
            "end" => (Motion::End, None),
            "up" if far => (Motion::Start, None),
            "down" if far => (Motion::End, None),
            "up" => (Motion::Lines(-1), Some(-STEP)),
            "down" => (Motion::Lines(1), Some(STEP)),
            "pageup" => (Motion::Lines(-page_rows), Some(-page)),
            "pagedown" => (Motion::Lines(page_rows), Some(page)),
            "left" if shift => (Motion::Left, None),
            "right" if shift => (Motion::Right, None),
            _ => return,
        };
        if shift {
            let head = self.lines.extend(motion, self.first_on_screen());
            self.settle();
            self.reveal(head.line, false);
        } else if let Some(distance) = scroll {
            self.list.scroll_by(distance);
        } else if motion == Motion::Start {
            self.list.scroll_to(ListOffset::default());
        } else {
            self.list.scroll_to_end();
        }
        handled(cx);
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.lines.selected_text() {
            copy(text, cx);
            cx.stop_propagation();
        }
    }

    fn menu(&self, menu: PopupMenu, window: &Window, cx: &mut Context<Self>) -> PopupMenu {
        let this = cx.entity();
        let selected = self.lines.selected_text().map(|text| {
            entry("copy-selection", "copySelection", move |cx| {
                copy(text.clone(), cx);
            })
        });
        let place = self.place_at(window.mouse_position(), Find::Under);
        let line = place.map(|place| place.line);
        let one = line.map(|line| {
            let text = self.lines.text(line).to_string();
            entry("copy-log-line", "copyLogLine", move |cx| {
                copy(text.clone(), cx);
            })
        });
        let from_here = line.map(|line| {
            let this = this.clone();
            entry("copy-log-from-here", "copyLogFromHere", move |cx| {
                copy(this.read(cx).lines.text_from(line), cx);
            })
        });
        let all = entry("copy-whole-log", "copyLog", move |cx| {
            this.update(cx, |this, cx| this.copy_all(cx));
        });
        let entries = [selected, one, from_here, Some(all)];
        entries.into_iter().flatten().fold(menu, PopupMenu::item)
    }
}

/// Hears of the pointer wherever it goes, since a selection can be dragged out
/// of the log.
fn follow_pointer(log: Entity<LogText>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |_, _, window, _| {
            window.on_mouse_event({
                let log = log.clone();
                move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        log.update(cx, |log, cx| log.mouse_moved(event, cx));
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    log.update(cx, |log, cx| log.mouse_up(cx));
                }
            });
        },
    )
    .absolute()
    .size_full()
}

impl Render for LogText {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn.borrow_mut().clear();
        let this = cx.entity();
        div()
            .id("log-lines")
            .debug_selector(|| "log-lines".into())
            .size_full()
            .relative()
            .overflow_hidden()
            .track_focus(&self.focus)
            .cursor_text()
            .text_xs()
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_key_down(cx.listener(Self::key_down))
            .child(follow_pointer(this.clone()))
            .child(
                list(
                    self.list.clone(),
                    cx.processor(|this, ix, _, cx| row(&this.lines, ix, &this.drawn, cx)),
                )
                .size_full(),
            )
            .vertical_scrollbar(&self.list)
            .context_menu(move |menu, window, cx| {
                this.update(cx, |this, cx| this.menu(menu, window, cx))
            })
    }
}

/// What [`LogText::place_at`] looks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Find {
    /// Between which characters the point is.
    Nearest,
    /// Before the character that is under it.
    Under,
}

fn copy(text: String, cx: &mut App) {
    if !text.is_empty() {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
}

fn handled(cx: &mut Context<LogText>) {
    cx.stop_propagation();
    cx.notify();
}

fn entry(
    name: &'static str,
    label: &'static str,
    press: impl Fn(&mut App) + 'static,
) -> PopupMenuItem {
    PopupMenuItem::element(move |_, _| div().debug_selector(|| name.into()).child(t(label)))
        .accessibility_label(t(label))
        .icon(Icon::new(MdIcon::ContentCopy))
        .on_click(move |_, _, cx| press(cx))
}

#[cfg(test)]
mod tests;
