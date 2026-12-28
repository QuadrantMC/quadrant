//! Updating several mods at once: the dialog where the user ticks which, and
//! the queue that installs them.

use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use gpui::{
    App, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, rems,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};

use crate::{
    dialog::{Ask, Ready},
    i18n::{t, t_count, t_with},
    installs::{InstallRequest, ModOp},
    ops::InFlight,
    snackbar::{self, SnackbarKind},
    theme, widgets,
};

/// How many mods are updated at a time.
const AT_ONCE: usize = 4;

/// An update the user may leave out.
#[derive(Clone)]
pub struct Update {
    pub name: SharedString,
    /// The file it has now, if the manifest names one, and the newer one.
    pub from: Option<SharedString>,
    pub to: SharedString,
    pub request: InstallRequest,
}

/// Asks which of `updates` to install, all of them ticked, and installs those.
pub fn ask(updates: Vec<Update>, window: &mut Window, cx: &mut App) {
    let ticked = Rc::new(RefCell::new(vec![true; updates.len()]));
    let updates = Rc::new(updates);
    let (shown, ticks) = (updates.clone(), ticked.clone());
    let any = ticked.clone();
    Ask::new(t("updateAllTitle"), t("updateTicked")).open_form(
        move |_, _| list(&shown, &ticks),
        move |_| {
            if any.borrow().contains(&true) {
                Ready::Yes
            } else {
                Ready::No
            }
        },
        move |id, window, cx| {
            window.close_dialog_by_id(id, cx);
            let ticked = ticked.borrow();
            let wanted = updates.iter().zip(ticked.iter());
            start(
                wanted
                    .filter(|(_, on)| **on)
                    .map(|(update, _)| update.clone()),
                cx,
            );
        },
        window,
        cx,
    );
}

fn list(updates: &[Update], ticked: &Rc<RefCell<Vec<bool>>>) -> impl IntoElement + use<> {
    let p = theme::palette();
    let rows = updates.iter().enumerate().map(|(ix, update)| {
        let ticks = ticked.clone();
        let files = match &update.from {
            Some(from) => format!("{from} → {}", update.to).into(),
            None => update.to.clone(),
        };
        h_flex()
            .id(("update", ix))
            .debug_selector(move || format!("update-{ix}"))
            .gap_3()
            .py_2()
            .cursor_pointer()
            .on_click(move |_, window, _| {
                let mut ticks = ticks.borrow_mut();
                ticks[ix] = !ticks[ix];
                window.refresh();
            })
            .child(widgets::checkbox(("tick", ix), ticked.borrow()[ix]))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(update.name.clone()),
                    )
                    .child(div().text_sm().text_color(p.text_muted).child(files)),
            )
    });
    v_flex()
        .id("updates")
        .max_h(rems(20.))
        .overflow_y_scroll()
        .children(rows)
}

/// Updates still to come and how the others went. The running ones own it, so
/// it goes on without the page it was started from.
struct Queue {
    waiting: VecDeque<Update>,
    running: usize,
    updated: usize,
    failed: Vec<SharedString>,
}

pub fn start(updates: impl IntoIterator<Item = Update>, cx: &mut App) {
    let queue = Rc::new(RefCell::new(Queue {
        waiting: updates.into_iter().collect(),
        running: 0,
        updated: 0,
        failed: Vec::new(),
    }));
    go_on(&queue, cx);
}

/// Starts as many updates as may run, and says how all went after the last.
fn go_on(queue: &Rc<RefCell<Queue>>, cx: &mut App) {
    while queue.borrow().running < AT_ONCE {
        let Some(update) = queue.borrow_mut().waiting.pop_front() else {
            break;
        };
        let (after, name) = (queue.clone(), update.name.clone());
        let started = InFlight::start_then(
            ModOp::Install(update.request),
            move |result, cx| {
                {
                    let mut queue = after.borrow_mut();
                    queue.running -= 1;
                    match result {
                        Ok(()) => queue.updated += 1,
                        Err(_) => queue.failed.push(name),
                    }
                }
                go_on(&after, cx);
            },
            cx,
        );
        let mut queue = queue.borrow_mut();
        if started {
            queue.running += 1;
        } else {
            queue.failed.push(update.name);
        }
    }
    let queue = queue.borrow();
    if queue.running > 0 {
        return;
    }
    let (kind, text) = if queue.failed.is_empty() {
        let text = t_count("modsUpdated", queue.updated, &[]);
        (SnackbarKind::Success, text)
    } else {
        let names = queue.failed.join(", ");
        (
            SnackbarKind::Error,
            t_with("modsNotUpdated", &[("names", &names)]),
        )
    };
    snackbar::show(cx, kind, text);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ops::Ended, test_app};
    use gpui::{Empty, Modifiers, TestAppContext, VisualTestContext};
    use quadrant_core::{
        install::FileChoice,
        models::{ModSource, ModType, UniversalModFile},
    };

    /// No provider has an Online mod, so updating it asks nothing and fails.
    fn updates(count: usize) -> Vec<Update> {
        let update = |ix| Update {
            name: format!("Mod {ix}").into(),
            from: Some(format!("mod-{ix}-1.0.0+mc1.21.1-fabric.jar").into()),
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

    fn press(what: &'static str, cx: &mut VisualTestContext) {
        test_app::at_rest(cx);
        let at = cx.debug_bounds(what).expect(what).center();
        cx.simulate_click(at, Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn only_the_ticked_mods_are_updated(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(900.)));
        cx.update(|window, cx| ask(updates(3), window, cx));
        press("update-1", &mut cx);
        for each in ["update-0", "update-2"] {
            press(each, &mut cx);
        }
        press("confirm", &mut cx);
        assert!(running(&mut cx).is_empty(), "nothing is ticked");
        press("update-1", &mut cx);
        let ended = Rc::new(RefCell::new(Vec::new()));
        let _ended = cx.update(|_, cx| {
            let ended = ended.clone();
            let ops = InFlight::<ModOp>::global(cx);
            cx.subscribe(&ops, move |_, event: &Ended<ModOp>, _| {
                ended.borrow_mut().push(event.op.id().to_string())
            })
        });
        press("confirm", &mut cx);
        test_app::wait_for(&mut cx, "the update", |_| !ended.borrow().is_empty());
        assert_eq!(*ended.borrow(), ["mod-1"]);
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
    }

    #[gpui::test]
    fn a_failed_update_doesnt_stop_the_others(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Empty);
        cx.update(|_, cx| start(updates(6), cx));
        assert_eq!(running(&mut cx).len(), AT_ONCE);
        let names: Vec<_> = (0..6).map(|ix| format!("Mod {ix}")).collect();
        test_app::wait_for(&mut cx, "all of them to be named", |cx| {
            let text = cx.update(|_, cx| snackbar::text(cx)).unwrap_or_default();
            names.iter().all(|name| text.contains(name))
        });
        assert!(running(&mut cx).is_empty());
    }
}
