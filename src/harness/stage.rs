//! The window a harness works on. Input goes through gpui's own dispatch,
//! never the OS.

use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, ensure};
use gpui::{
    AnyWindowHandle, App, AppContext as _, AsyncApp, Context, Entity, Modifiers, MouseMoveEvent,
    Pixels, PlatformInput, Point, ScrollDelta, ScrollEvent, ScrollSource, Task, TouchPhase, Window,
    WindowOptions, point, px,
};

use crate::{
    app::open_window,
    pages::{Page, SearchPage},
    route::Route,
};

/// The pack the sandbox has besides the applied one.
pub const BETA_PACK: &str = "Beta Pack";

/// Longest wait for a search to answer.
const SEARCH_TIMEOUT: Duration = Duration::from_secs(30);

/// The app's window between two frames.
pub struct Stage {
    window: AnyWindowHandle,
    cx: AsyncApp,
}

impl Stage {
    /// Opens the window on the Apply page, runs `script` on it and quits, with
    /// exit code 1 when the script fails.
    pub fn open(
        mode: &'static str,
        options: WindowOptions,
        cx: &mut App,
        script: impl AsyncFnOnce(&Stage) -> Result<()> + 'static,
    ) {
        let window = open_window(options, Route::Modpacks, cx);
        cx.spawn(async move |cx| {
            let done = async {
                let window = window.await.context("failed to open the window")?.into();
                let cx = cx.clone();
                script(&Stage { window, cx }).await
            };
            if let Err(error) = done.await {
                eprintln!("Error: {mode} failed: {error:#}");
                std::process::exit(1);
            }
            cx.update(|cx| cx.quit());
        })
        .detach();
    }

    /// Runs `f` on the window outside any draw, with its root free.
    pub fn update<R>(&self, f: impl FnOnce(&mut Window, &mut App) -> R) -> Result<R> {
        self.cx
            .clone()
            .update_window(self.window, |_, window, cx| f(window, cx))
    }

    /// Another window of the app.
    #[cfg(all(feature = "launcher", feature = "screenshot"))]
    pub fn beside(&self, window: AnyWindowHandle) -> Stage {
        let cx = self.cx.clone();
        Stage { window, cx }
    }

    pub fn timer(&self, duration: Duration) -> Task<()> {
        self.cx.background_executor().timer(duration)
    }

    /// Opens `route` as its rail button does, and builds its page now rather
    /// than at the next draw, so that it already loads while the script waits.
    pub fn show(&self, route: Route) -> Result<()> {
        self.update(|window, cx| {
            navigate(route, window, cx);
            page(route, window, cx);
        })
    }

    /// Opens `route` and runs `f` on the page `pick` finds there.
    pub fn on<P: 'static, R>(
        &self,
        route: Route,
        pick: fn(Page) -> Option<Entity<P>>,
        f: impl FnOnce(&mut P, &mut Window, &mut Context<P>) -> R,
    ) -> Result<R> {
        self.show(route)?;
        self.update(|window, cx| {
            let page = page(route, window, cx)
                .and_then(pick)
                .with_context(|| format!("{route:?} shows another page"))?;
            Ok(page.update(cx, |page, cx| f(page, window, cx)))
        })?
    }

    pub fn search<R>(
        &self,
        f: impl FnOnce(&mut SearchPage, &mut Window, &mut Context<SearchPage>) -> R,
    ) -> Result<R> {
        let pick = |page| match page {
            Page::Search(page) => Some(page),
            _ => None,
        };
        self.on(Route::Search, pick, f)
    }

    /// Waits until Search has its saved filters, which would overwrite a
    /// change made before, and the answer to its last search.
    pub async fn settle_search(&self) -> Result<()> {
        let started = Instant::now();
        while !self.search(|page, _, cx| page.answer(cx).is_some())? {
            ensure!(
                started.elapsed() < SEARCH_TIMEOUT,
                "the search did not answer within {SEARCH_TIMEOUT:?}"
            );
            self.timer(Duration::from_millis(20)).await;
        }
        Ok(())
    }
}

pub use crate::app::in_window as app;

/// Opens `route`. Its page is built by the next draw, if it hasn't been.
pub fn navigate(route: Route, window: &mut Window, cx: &mut App) {
    if let Some(app) = app(window, cx) {
        app.update(cx, |app, cx| app.navigate(route, window, cx));
    }
}

/// `route`'s page, built if it hasn't been.
pub fn page(route: Route, window: &mut Window, cx: &mut App) -> Option<Page> {
    let app = app(window, cx)?;
    Some(app.update(cx, |app, cx| app.page(route, window, cx)))
}

pub fn move_pointer(position: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let event = MouseMoveEvent {
        position,
        pressed_button: None,
        modifiers: Modifiers::default(),
    };
    window.dispatch_event(PlatformInput::MouseMove(event), cx);
}

/// A wheel event over `position` that moves the content down by `dy`, or up
/// when it is negative.
pub fn scroll(position: Point<Pixels>, dy: f32, window: &mut Window, cx: &mut App) {
    let event = ScrollEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
        modifiers: Modifiers::default(),
        touch_phase: TouchPhase::Moved,
        source: ScrollSource::Pointer,
    };
    window.dispatch_event(PlatformInput::Scroll(event), cx);
}
