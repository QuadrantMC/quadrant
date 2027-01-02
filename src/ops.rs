//! The changes the user asks for, while they run.
//!
//! An [`Op`] says which others it waits for, how it runs, and what the user
//! and the stores are told once it ends. [`InFlight`] is what runs them. There
//! is one per kind of op for the whole app and not one per page, so a change
//! outlives the page it was started from, and a page opened meanwhile shows it
//! running.

use std::mem::discriminant;

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, SharedString, Window};
use quadrant_core::error::ErrorCode;
use quadrant_host::QuadrantHost;

use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::describe,
    snackbar::{self, SnackbarKind},
    widgets::Button,
};

pub trait Op: Clone + Send + 'static {
    /// What a finished op hands back.
    type Done: Send + 'static;

    /// Whether `self` can't start while `running` runs. This is the whole
    /// policy among ops of a kind.
    fn waits_for(&self, running: &Self) -> bool;

    /// Whether an op of another kind works on what `self` would take away, or
    /// would take away what `self` does. No button shows that one, so the user
    /// is told to try again later.
    fn blocked(&self, _: &App) -> bool {
        false
    }

    /// Whether the button that starts `self` is the one that started
    /// `running`, and so shows it.
    fn same(&self, running: &Self) -> bool {
        discriminant(self) == discriminant(running) && self.waits_for(running)
    }

    fn perform(
        self,
        host: QuadrantHost,
    ) -> impl Future<Output = anyhow::Result<Self::Done>> + Send + 'static;

    /// Tells the user how it ended, and the stores what it changed. This runs
    /// even when no page is left to show it. What only a page needs to do,
    /// it does when it hears [`Ended`].
    fn ended(&self, result: &Result<Self::Done, SharedString>, cx: &mut App);
}

/// What [`InFlight`] emits once an op ended and was reported.
pub struct Ended<O: Op> {
    pub op: O,
    pub result: Result<O::Done, SharedString>,
}

pub struct InFlight<O: Op> {
    /// No two of these wait for each other.
    running: Vec<(usize, O)>,
    started: usize,
}

/// How many ops of all kinds run.
#[derive(Default)]
struct Running(usize);

impl Global for Running {}

/// Whether an op of any kind runs.
#[cfg(feature = "updater")]
pub fn any_runs(cx: &App) -> bool {
    cx.try_global::<Running>()
        .is_some_and(|running| running.0 > 0)
}

struct GlobalInFlight<O: Op>(Entity<InFlight<O>>);

impl<O: Op> Global for GlobalInFlight<O> {}

impl<O: Op> EventEmitter<Ended<O>> for InFlight<O> {}

impl<O: Op> InFlight<O> {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(ops) = cx.try_global::<GlobalInFlight<O>>() {
            return ops.0.clone();
        }
        let ops = cx.new(|_| Self {
            running: Vec::new(),
            started: 0,
        });
        cx.set_global(GlobalInFlight(ops.clone()));
        ops
    }

    /// [`Self::global`] for a view, which is drawn again whenever an op
    /// starts or ends.
    pub fn follow<V: 'static>(cx: &mut Context<V>) -> Entity<Self> {
        let ops = Self::global(cx);
        cx.observe(&ops, |_, _, cx| cx.notify()).detach();
        ops
    }

    pub fn iter(&self) -> impl Iterator<Item = &O> {
        self.running.iter().map(|(_, op)| op)
    }

    pub fn any(&self, matches: impl FnMut(&O) -> bool) -> bool {
        self.iter().any(matches)
    }

    /// [`Self::any`] of the ops of a kind that may not have run yet.
    pub fn is_any(cx: &App, matches: impl FnMut(&O) -> bool) -> bool {
        cx.try_global::<GlobalInFlight<O>>()
            .is_some_and(|ops| ops.0.read(cx).any(matches))
    }

    /// Whether `op` can't start now.
    pub fn waits(&self, op: &O) -> bool {
        self.any(|running| op.waits_for(running))
    }

    /// Runs `op`, or ignores it when it would have to wait. Answers which.
    pub fn start(op: O, cx: &mut App) -> bool {
        Self::start_then(op, |_, _| {}, cx)
    }

    /// [`Self::start`] for a caller that has to know how this one op ended,
    /// such as the dialog it was started from.
    pub fn start_then(
        op: O,
        then: impl FnOnce(&Result<O::Done, SharedString>, &mut App) + 'static,
        cx: &mut App,
    ) -> bool {
        let ops = Self::global(cx);
        if ops.read(cx).waits(&op) {
            return false;
        }
        if op.blocked(cx) {
            snackbar::show(cx, SnackbarKind::Error, describe(ErrorCode::Busy.into()));
            return false;
        }
        let id = ops.update(cx, |ops, cx| {
            ops.started += 1;
            ops.running.push((ops.started, op.clone()));
            cx.notify();
            ops.started
        });
        cx.default_global::<Running>().0 += 1;
        let task = Backend::global(cx).run(cx, {
            let op = op.clone();
            move |host| op.perform(host)
        });
        cx.spawn(async move |cx| {
            let result = task.await.map_err(describe);
            cx.update(|cx| HostEvents::received(cx)).await;
            cx.update(|cx| {
                cx.global_mut::<Running>().0 -= 1;
                ops.update(cx, |ops, cx| {
                    ops.running.retain(|(running, _)| *running != id);
                    cx.notify();
                });
                op.ended(&result, cx);
                then(&result, cx);
                ops.update(cx, |_, cx| cx.emit(Ended { op, result }));
            });
        })
        .detach();
        true
    }

    /// Shows `op` as running without running it.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn preview(&mut self, ops: impl IntoIterator<Item = O>, cx: &mut Context<Self>) {
        self.running = ops.into_iter().map(|op| (0, op)).collect();
        cx.notify();
    }
}

/// `button` as the one that starts `op`: it shows the op while it runs, and a
/// press hands `op` to `press`, which is [`start`] or asks the user first.
pub fn op_button<O: Op, V: 'static>(
    button: Button,
    op: O,
    press: impl Fn(&mut V, O, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    let running = InFlight::<O>::global(cx).read(cx).any(|each| op.same(each));
    button
        .loading(running)
        .on_click(cx.listener(move |view, _, window, cx| press(view, op.clone(), window, cx)))
}

/// What a button that asks nothing gives [`op_button`] to do.
pub fn start<O: Op, V: 'static>(_: &mut V, op: O, _: &mut Window, cx: &mut Context<V>) {
    InFlight::start(op, cx);
}

/// `button` as one whose op only `press` knows, after a form or a file dialog
/// for example. It shows the running ops that `shows` picks.
pub fn opener<O: Op, V: 'static>(
    button: Button,
    shows: impl Fn(&O) -> bool,
    press: impl Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Button {
    let running = InFlight::<O>::global(cx).read(cx).any(shows);
    button
        .loading(running)
        .on_click(cx.listener(move |view, _, window, cx| press(view, window, cx)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_app;
    use gpui::{Empty, IntoElement, Render, TestAppContext, VisualTestContext};

    /// Writes "done" for one target, or fails for "bad".
    #[derive(Clone, Debug, PartialEq)]
    struct Write(&'static str);

    impl Op for Write {
        type Done = String;

        fn waits_for(&self, running: &Self) -> bool {
            self == running
        }

        async fn perform(self, _: QuadrantHost) -> anyhow::Result<String> {
            anyhow::ensure!(self.0 != "bad", "it is bad");
            Ok(format!("{} done", self.0))
        }

        fn ended(&self, result: &Result<String, SharedString>, cx: &mut App) {
            let (kind, text) = match result {
                Ok(text) => (SnackbarKind::Success, text.clone().into()),
                Err(error) => (SnackbarKind::Error, error.clone()),
            };
            snackbar::show(cx, kind, text);
        }
    }

    struct Page {
        heard: Vec<bool>,
    }

    impl Page {
        fn new(cx: &mut Context<Self>) -> Self {
            let ops = InFlight::<Write>::follow(cx);
            cx.subscribe(&ops, |page: &mut Self, _, ended: &Ended<Write>, _| {
                page.heard.push(ended.result.is_ok())
            })
            .detach();
            Self { heard: Vec::new() }
        }
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            Empty
        }
    }

    fn idle(cx: &mut VisualTestContext) {
        test_app::wait_for(cx, "the ops", |cx| {
            cx.update(|_, cx| !InFlight::<Write>::global(cx).read(cx).any(|_| true))
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn an_op_waits_only_for_what_it_says_it_does(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, |_, cx| Page::new(cx));
        cx.update(|_, cx| {
            assert!(InFlight::start(Write("one"), cx));
            assert!(!InFlight::start(Write("one"), cx), "it still runs");
            assert!(InFlight::start(Write("two"), cx), "side by side");
        });
        idle(&mut cx);
        assert_eq!(page.read_with(&cx, |page, _| page.heard.len()), 2);
        assert!(cx.update(|_, cx| InFlight::start(Write("one"), cx)));
    }

    #[gpui::test]
    fn an_op_is_reported_without_its_page(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Page { heard: Vec::new() });
        let failure = describe(anyhow::anyhow!("it is bad"));
        for (op, said) in [(Write("one"), "one done".into()), (Write("bad"), failure)] {
            let page = cx.update(|_, cx| cx.new(Page::new));
            cx.update(|_, cx| InFlight::start(op, cx));
            drop(page);
            idle(&mut cx);
            assert_eq!(cx.update(|_, cx| snackbar::text(cx)), Some(said));
        }
    }
}
