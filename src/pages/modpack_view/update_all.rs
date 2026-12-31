//! Updating several mods at once: the dialog where the user ticks which, and
//! the queue that installs them.

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::Rc,
};

use gpui::{
    App, Div, ElementId, FocusHandle, FontWeight, InteractiveElement as _, MouseButton,
    ParentElement as _, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window,
    accesskit::{Role, Toggled},
    div, rems,
};
use gpui_component::{WindowExt as _, h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::error::ErrorCode;

use crate::{
    dialog::{Ask, Ready},
    i18n::{describe, t, t_count},
    installs::{InstallRequest, ModOp},
    local_packs::LocalPacks,
    ops::{InFlight, Op},
    snackbar::{self, SnackbarKind},
    theme::{self, Colors},
    widgets::{self, Glow},
};

/// How many mods are updated at a time.
const AT_ONCE: usize = 4;

/// Of how many mods the dialog ticks all at once.
const LONG: usize = 6;

/// How many of the mods that weren't updated are named.
const NAMED: usize = 5;

/// An update the user may leave out.
#[derive(Clone)]
pub struct Update {
    pub name: SharedString,
    /// The file it has now, and where that is from.
    pub from: SharedString,
    pub from_url: String,
    pub to: SharedString,
    pub request: InstallRequest,
}

impl Update {
    /// Whether nothing else changes the mod, or did since the check.
    fn is_due(&self, cx: &mut App) -> bool {
        let op = ModOp::Install(self.request.clone());
        if InFlight::global(cx).read(cx).waits(&op) {
            return false;
        }
        let packs = LocalPacks::global(cx);
        let pack = op.modpack().and_then(|name| packs.read(cx).named(name));
        // A pack that is gone is for the update to report.
        pack.is_none_or(|pack| {
            let mut mods = pack.mods.iter();
            mods.any(|each| each.id == self.request.id && each.download_url == self.from_url)
        })
    }
}

/// What the dialog shows.
struct List {
    updates: Vec<Update>,
    ticked: RefCell<Vec<bool>>,
    /// Of the list, which has it at first: on a tick, Enter would clear that
    /// one instead of confirming.
    focus: FocusHandle,
    rows: Vec<FocusHandle>,
    /// The row the keyboard was last on.
    reached: Cell<Option<usize>>,
    scroll: ScrollHandle,
}

/// Asks which of `updates` to install, all of them ticked, and installs those.
pub fn ask(updates: Vec<Update>, window: &mut Window, cx: &mut App) {
    if updates.is_empty() {
        return;
    }
    let list = Rc::new(List {
        ticked: RefCell::new(vec![true; updates.len()]),
        focus: cx.focus_handle(),
        rows: updates
            .iter()
            .map(|_| cx.focus_handle().tab_stop(true))
            .collect(),
        reached: Cell::new(None),
        scroll: ScrollHandle::new(),
        updates,
    });
    let (shown, ready) = (list.clone(), list.clone());
    let opening = Cell::new(true);
    Ask::new(t("updateAllTitle"), t("updateTicked")).open_form(
        move |window, cx| {
            if opening.take() {
                shown.focus.focus(window, cx);
            }
            draw(&shown, window)
        },
        move |_| {
            if ready.ticked.borrow().contains(&true) {
                Ready::Yes
            } else {
                Ready::No
            }
        },
        move |id, window, cx| {
            window.close_dialog_by_id(id, cx);
            let ticked = list.ticked.borrow();
            let ticked = list.updates.iter().zip(ticked.iter());
            let ticked = ticked.filter(|(_, on)| **on);
            start(ticked.map(|(update, _)| update.clone()), cx);
        },
        window,
        cx,
    );
}

fn draw(list: &Rc<List>, window: &Window) -> Div {
    let p = theme::palette();
    // Tab goes on to rows that are out of view.
    let reached = list.rows.iter().position(|row| row.is_focused(window));
    if list.reached.replace(reached) != reached
        && let Some(row) = reached
    {
        list.scroll.scroll_to_item(row);
    }
    let count = list.updates.len();
    let every = (count >= LONG).then(|| {
        let state = match list.ticked.borrow().iter().filter(|on| **on).count() {
            0 => Toggled::False,
            ticked if ticked < count => Toggled::Mixed,
            _ => Toggled::True,
        };
        let label = t("installedContentSelectAll");
        let title = div().font_weight(FontWeight::BOLD).child(label.clone());
        tick_row("update-every", label, state, list, |ticked| {
            let all = ticked.contains(&false);
            ticked.fill(all);
        })
        .debug_selector(|| "update-every".into())
        .child(title)
    });
    let rows = list.updates.iter().enumerate().map(|(ix, update)| {
        let part = |text: String| div().max_w_full().truncate().child(text);
        let files = h_flex()
            .flex_wrap()
            .gap_x_1()
            .text_sm()
            .text_color(p.text_muted)
            .child(part(update.from.to_string()))
            .child(part(format!("→ {}", update.to)));
        let name = div()
            .font_weight(FontWeight::BOLD)
            .truncate()
            .child(update.name.clone());
        let state = Toggled::from(list.ticked.borrow()[ix]);
        let toggle = move |ticked: &mut Vec<bool>| ticked[ix] = !ticked[ix];
        tick_row(("update", ix), update.name.clone(), state, list, toggle)
            .debug_selector(move || format!("update-{ix}"))
            .track_focus(&list.rows[ix])
            .child(v_flex().flex_1().min_w_0().child(name).child(files))
    });
    // What the dialog has above and below the rows stays in a low window.
    let around = rems(20.) * window.rem_size();
    let height = window.viewport_size().height - around;
    let rows = v_flex()
        .id("updates")
        .max_h(height.clamp(around / 4., around))
        .overflow_y_scroll()
        .track_scroll(&list.scroll)
        .children(rows);
    // The ticks line up with the title, and the rows reach out around them.
    v_flex()
        .mx(rems(-0.5))
        .track_focus(&list.focus)
        .children(every)
        .child(
            div()
                .relative()
                .child(rows)
                .vertical_scrollbar(&list.scroll),
        )
}

/// A checkbox before what the caller adds. A press on any of it, or Space,
/// has `toggle` change what is ticked.
fn tick_row(
    id: impl Into<ElementId>,
    label: SharedString,
    state: Toggled,
    list: &Rc<List>,
    toggle: impl Fn(&mut Vec<bool>) + 'static,
) -> Glow {
    let p = theme::palette();
    let list = list.clone();
    let row = h_flex()
        .id(id)
        .role(Role::CheckBox)
        .aria_label(label)
        .aria_toggled(state)
        .tab_index(0)
        .focus_visible(|row| row.bg(p.control))
        .w_full()
        .flex_shrink_0()
        .gap_3()
        .px_2()
        .py_2()
        .rounded(theme::radius(0.5))
        .cursor_pointer()
        // A press doesn't move the focus, which would scroll the list.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(move |_, window, _| {
            toggle(&mut list.ticked.borrow_mut());
            window.refresh();
        });
    let colors = Colors::new(p.control.alpha(0.), p.control, p.text);
    widgets::glow(row, colors).child(widgets::checkbox("tick", state == Toggled::True))
}

/// Updates still to come and how the others went. The running ones own it, so
/// it goes on without the page it was started from.
#[derive(Default)]
struct Queue {
    waiting: VecDeque<Update>,
    running: usize,
    updated: usize,
    failed: Vec<SharedString>,
    /// Why the first of them failed.
    reason: SharedString,
}

impl Queue {
    fn note(&mut self, name: SharedString, result: Result<(), SharedString>) {
        match result {
            Ok(()) => self.updated += 1,
            Err(reason) => {
                if self.failed.is_empty() {
                    self.reason = reason;
                }
                self.failed.push(name);
            }
        }
    }

    /// How all went, unless there was nothing left to update.
    fn summary(&self) -> Option<(SnackbarKind, SharedString)> {
        if self.failed.is_empty() {
            let text = || t_count("modsUpdated", self.updated, &[]);
            return (self.updated > 0).then(|| (SnackbarKind::Success, text()));
        }
        let mut names = self.failed[..self.failed.len().min(NAMED)].join(", ");
        if self.failed.len() > NAMED {
            names.push_str(", …");
        }
        let values = [("names", names.as_str()), ("error", &self.reason)];
        let text = t_count("modsNotUpdated", self.failed.len(), &values);
        Some((SnackbarKind::Error, text))
    }
}

/// Installs `updates`, [`AT_ONCE`] at a time, and says how they went.
fn start(updates: impl IntoIterator<Item = Update>, cx: &mut App) {
    let queue = Queue {
        waiting: updates.into_iter().collect(),
        ..Queue::default()
    };
    go_on(&Rc::new(RefCell::new(queue)), cx);
}

/// Starts as many updates as may run, and says how all went after the last.
fn go_on(queue: &Rc<RefCell<Queue>>, cx: &mut App) {
    while queue.borrow().running < AT_ONCE {
        let Some(update) = queue.borrow_mut().waiting.pop_front() else {
            break;
        };
        if !update.is_due(cx) {
            continue;
        }
        let name = update.name;
        let op = ModOp::Install(InstallRequest {
            one_of_many: true,
            ..update.request
        });
        // Said once with the rest, not for each.
        if op.blocked(cx) {
            let busy = Err(describe(ErrorCode::Busy.into()));
            queue.borrow_mut().note(name, busy);
            continue;
        }
        let after = queue.clone();
        let ended = move |result: &Result<<ModOp as Op>::Done, SharedString>, cx: &mut App| {
            let mut queue = after.borrow_mut();
            queue.running -= 1;
            queue.note(name, result.as_ref().map(|_| ()).map_err(Clone::clone));
            drop(queue);
            go_on(&after, cx);
        };
        if InFlight::start_then(op, ended, cx) {
            queue.borrow_mut().running += 1;
        }
    }
    let queue = queue.borrow();
    if queue.running == 0
        && let Some((kind, text)) = queue.summary()
    {
        snackbar::show(cx, kind, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ops::Ended, pages::search::logic::tests::modpack, test_app};
    use gpui::{Empty, Modifiers, TestAppContext, VisualTestContext};
    use quadrant_core::{
        install::FileChoice,
        models::{InstalledMod, ModLoader, ModSource, ModType, UniversalModFile},
    };

    /// No provider has an Online mod, so updating it asks nothing and fails.
    fn updates(count: usize) -> Vec<Update> {
        let update = |ix| Update {
            name: format!("Mod {ix}").into(),
            from: format!("mod-{ix}-1.0.0+mc1.21.1-fabric.jar").into(),
            from_url: format!("https://example.com/mod-{ix}-old.jar"),
            to: format!("mod-{ix}-2.0.0+mc1.21.1-fabric.jar").into(),
            request: InstallRequest {
                id: format!("mod-{ix}"),
                source: ModSource::Online,
                mod_type: ModType::Mod,
                file: FileChoice::Resolved(UniversalModFile {
                    id: None,
                    file_name: format!("mod-{ix}.jar"),
                    download_url: format!("https://example.com/mod-{ix}.jar"),
                    sha1: String::new(),
                    sha512: None,
                    size: 0,
                }),
                modpack: Some("Alpha".into()),
                content_location: None,
                extras: Vec::new(),
                one_of_many: false,
            },
        };
        (0..count).map(update).collect()
    }

    fn running(cx: &mut VisualTestContext) -> Vec<String> {
        cx.update(|_, cx| {
            let ops = InFlight::<ModOp>::global(cx);
            let ids = ops.read(cx).iter().map(|op| op.id().to_string());
            ids.collect()
        })
    }

    type Ids = Rc<RefCell<Vec<String>>>;

    /// The mods whose update ends from now on.
    fn ended(cx: &mut VisualTestContext) -> Ids {
        let ids = Ids::default();
        cx.update(|_, cx| {
            let ids = ids.clone();
            let ops = InFlight::<ModOp>::global(cx);
            cx.subscribe(&ops, move |_, event: &Ended<ModOp>, _| {
                ids.borrow_mut().push(event.op.id().to_string())
            })
            .detach()
        });
        ids
    }

    /// Those that ended, once none runs.
    fn updated(ids: &Ids, cx: &mut VisualTestContext) -> Vec<String> {
        test_app::wait_for(cx, "the updates", |cx| running(cx).is_empty());
        let mut ids = ids.take();
        ids.sort();
        ids
    }

    fn press(what: &'static str, cx: &mut VisualTestContext) {
        test_app::at_rest(cx);
        let at = cx.debug_bounds(what).expect(what).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    /// Presses `keys` as a keyboard does, which lets each go too.
    fn keys(keys: &'static str, cx: &mut VisualTestContext) {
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

    #[gpui::test]
    fn the_keyboard_ticks_and_confirms(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(900.)));
        let ids = ended(&mut cx);
        for (count, answer, wanted) in [
            (3, "enter", &["mod-0", "mod-1", "mod-2"][..]),
            (3, "tab space tab tab space tab enter", &["mod-1"]),
            (
                3,
                "tab space space tab space tab tab enter",
                &["mod-0", "mod-2"],
            ),
            (3, "tab space escape", &[]),
            // A long list starts with all of them.
            (
                6,
                "tab space tab space tab tab tab tab tab tab enter",
                &["mod-0"],
            ),
        ] {
            cx.update(|window, cx| {
                window.activate_window();
                ask(updates(count), window, cx)
            });
            test_app::at_rest(&mut cx);
            keys(answer, &mut cx);
            assert_eq!(updated(&ids, &mut cx), wanted, "{answer}");
            cx.update(|window, cx| window.close_all_dialogs(cx));
        }
    }

    #[gpui::test]
    fn a_long_list_is_ticked_at_once(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(900.)));
        let ids = ended(&mut cx);
        cx.update(|window, cx| ask(updates(LONG), window, cx));
        press("update-every", &mut cx);
        press("update-2", &mut cx);
        press("confirm", &mut cx);
        assert_eq!(updated(&ids, &mut cx), ["mod-2"]);

        cx.update(|window, cx| ask(updates(LONG), window, cx));
        press("update-2", &mut cx);
        press("update-every", &mut cx);
        press("confirm", &mut cx);
        assert_eq!(updated(&ids, &mut cx).len(), LONG);
    }

    #[gpui::test]
    fn only_the_ticked_mods_are_updated(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(900.)));
        let ids = ended(&mut cx);
        cx.update(|window, cx| ask(updates(3), window, cx));
        for each in ["update-0", "update-1", "update-2"] {
            press(each, &mut cx);
        }
        press("confirm", &mut cx);
        assert!(updated(&ids, &mut cx).is_empty(), "nothing is ticked");
        press("update-1", &mut cx);
        press("confirm", &mut cx);
        assert_eq!(updated(&ids, &mut cx), ["mod-1"]);
    }

    #[gpui::test]
    fn a_long_list_leaves_the_buttons_in_the_window(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        let window = gpui::size(gpui::px(800.), gpui::px(500.));
        cx.simulate_resize(window);
        cx.update(|window, cx| ask(updates(100), window, cx));
        test_app::at_rest(&mut cx);
        for button in ["confirm", "cancel"] {
            let at = cx.debug_bounds(button).expect(button);
            assert!(at.bottom() <= window.height, "{button}: {at:?}");
            assert!(at.right() <= window.width, "{button}: {at:?}");
        }
        // Tab brings what it reaches into view.
        cx.update(|window, _| window.activate_window());
        keys("tab tab tab tab tab tab tab tab tab tab", &mut cx);
        test_app::at_rest(&mut cx);
        let row = cx.debug_bounds("update-8").unwrap();
        let confirm = cx.debug_bounds("confirm").unwrap();
        assert!(row.bottom() <= confirm.top(), "{row:?} {confirm:?}");
    }

    #[gpui::test]
    fn a_failed_update_doesnt_stop_the_others(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        cx.update(|_, cx| start(updates(7), cx));
        assert_eq!(running(&mut cx).len(), AT_ONCE);
        test_app::wait_for(&mut cx, "all of them to end", |cx| running(cx).is_empty());
        let text = cx.update(|_, cx| snackbar::text(cx)).unwrap();
        let said = text.strip_prefix("Couldn't update 7 mods (");
        let (names, why) = said.and_then(|it| it.split_once(", …). ")).expect(&text);
        // In the order they failed, which is no fixed one.
        let names: Vec<_> = names.split(", ").collect();
        assert_eq!(names.len(), NAMED, "{text}");
        assert!(names.iter().all(|name| name.starts_with("Mod ")), "{text}");
        assert!(!why.is_empty(), "{text}");
        cx.update(|_, cx| {
            let snackbar = snackbar::view(cx);
            assert_eq!(snackbar.read(cx).history().len(), 1, "nothing of each");
        });
    }

    #[gpui::test]
    fn a_mod_changed_since_the_check_is_left_alone(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        // The first is as it was, the second is another file and the third is
        // gone.
        let mut pack = modpack("Alpha", "1.21.1", ModLoader::Fabric);
        pack.mods = [("mod-0", "mod-0-old.jar"), ("mod-1", "mod-1-newer.jar")]
            .map(|(id, file)| {
                let link = format!("https://example.com/{file}");
                InstalledMod::minimal(id.into(), ModSource::Online, link)
            })
            .into();
        cx.update(|_, cx| {
            LocalPacks::global(cx).update(cx, |packs, cx| packs.found(Ok(vec![pack]), cx));
            start(updates(3).split_off(1), cx);
            assert_eq!(snackbar::text(cx), None, "nothing to say");
            start(updates(3), cx);
        });
        assert_eq!(running(&mut cx), ["mod-0"]);
        // One that is being changed is left to that.
        cx.update(|_, cx| start(updates(1), cx));
        assert_eq!(running(&mut cx), ["mod-0"]);
    }
}
