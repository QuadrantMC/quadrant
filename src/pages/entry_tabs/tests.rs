//! What the tests of the tabs share.

use std::path::{Path, PathBuf};

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _,
    TestAppContext, VisualTestContext, Window, div,
};
use tempfile::TempDir;

use crate::{
    backend::Backend,
    instances::Instances,
    snackbar,
    test_app::{self, at_rest, click, wait_for},
};

/// A tab over the snackbar, as the window has them.
struct Page<V>(Entity<V>);

impl<V: Render> Render for Page<V> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.0.clone();
        div().size_full().child(tab).child(snackbar::view(cx))
    }
}

/// A tab of the instance "Survival".
pub struct Tab<V> {
    pub dir: TempDir,
    pub id: String,
    pub game: PathBuf,
    pub view: Entity<V>,
    pub cx: VisualTestContext,
}

impl<V: Render> Tab<V> {
    /// Opens the tab that `build` makes, once `fill` has put into the game's
    /// folder what it shows.
    pub fn open(
        cx: &mut TestAppContext,
        fill: impl FnOnce(&Path),
        build: fn(String, &mut Window, &mut Context<V>) -> V,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut opened = None;
        let (_, mut cx) = test_app::open_showing(&["launcher"], dir.path(), cx, |window, cx| {
            let host = Backend::global(cx).host();
            test_app::make_survival(&host);
            let id = host.launcher().list().unwrap().instances[0]
                .instance
                .id()
                .to_string();
            let game = host.launcher().game_folder(&id).unwrap();
            fill(&game);
            Instances::changed(cx);
            let view = cx.new(|cx| build(id.clone(), window, cx));
            opened = Some((id, game, view.clone()));
            Page(view)
        });
        let (id, game, view) = opened.unwrap();
        wait_for(&mut cx, "the game", |cx| {
            cx.update(|_, cx| Instances::global(cx).read(cx).is_ready())
        });
        Self {
            dir,
            id,
            game,
            view,
            cx,
        }
    }

    /// Clicks `part` and lets what that does come to rest.
    #[track_caller]
    pub fn click(&mut self, part: &'static str) {
        click(&mut self.cx, part);
        at_rest(&mut self.cx);
    }

    pub fn shows(&mut self, part: &'static str) -> bool {
        self.cx.debug_bounds(part).is_some()
    }

    #[track_caller]
    pub fn wait_until_shown(&mut self, part: &'static str) {
        wait_for(&mut self.cx, part, |cx| cx.debug_bounds(part).is_some());
        at_rest(&mut self.cx);
    }

    #[track_caller]
    pub fn wait_until_gone(&mut self, part: &'static str) {
        wait_for(&mut self.cx, part, |cx| cx.debug_bounds(part).is_none());
        at_rest(&mut self.cx);
    }

    /// Waits until the snackbar says something with `part`.
    #[track_caller]
    pub fn wait_until_told(&mut self, part: &str) {
        wait_for(&mut self.cx, part, |cx| {
            cx.update(|_, cx| snackbar::text(cx).is_some_and(|told| told.contains(part)))
        });
    }
}
