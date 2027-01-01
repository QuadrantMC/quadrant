//! How the page of an entry scrolls: all of it does, the header and the tabs
//! too. A tab with a list has them as the list's first item. Another tab scrolls
//! under them with the page, and the search of the game settings stays at the
//! top, as the bar over the mods does ([`PinnedBar`]). The log is as long as a game made it and is read
//! from its end, so over it they fold away instead ([`Folding`]).
//!
//! Whichever tab is opened next has them where the last one had them.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Div, Entity, Hitbox, HitboxBehavior,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, ScrollEvent,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, canvas, div,
    point, px,
};
use gpui_component::{scroll::ScrollableElement as _, v_flex};

use super::{EntryPage, Tab};
use crate::{
    motion,
    pages::entry_tabs::{
        LogTab,
        pinned::{self, PinnedBar},
    },
};

/// The header and the tabs, drawn wherever the open tab scrolls them.
pub(super) struct Top(pub WeakEntity<EntryPage>);

impl Render for Top {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.0.update(cx, |page, cx| {
            (page.render_top(cx), page.scroll.folding.height.clone())
        });
        let (top, height) = page.ok().unzip();
        // Whichever tab is opened next has to know.
        let measure = height.map(|height| {
            canvas(
                move |bounds, _, _| height.set(bounds.size.height),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        });
        div()
            .relative()
            .w_full()
            .px_4()
            .pt_4()
            .pb_4()
            .children(top.flatten())
            .children(measure)
    }
}

/// How far they are scrolled over the tabs without a list.
#[derive(Default)]
pub(super) struct Scroll {
    /// Of the page, where the tab scrolls with it.
    page: ScrollHandle,
    folding: Folding,
    /// The search of the game settings.
    bar: PinnedBar,
}

impl Scroll {
    /// Whether the header and the tabs are so far gone that what is under them
    /// is at the top of the screen.
    fn is_past_top(&self) -> impl Fn(&Window) -> bool + 'static {
        let (page, height) = (self.page.clone(), self.folding.height.clone());
        move |window| -page.offset().y > height.get() - pinned::over(window)
    }

    /// Scrolls back to where what is under them begins, if that is further up.
    pub(super) fn leave_top(&self, window: &Window) {
        if self.bar.is_held {
            let top = self.folding.height.get() - pinned::over(window);
            self.page.set_offset(point(px(0.), -top.max(px(0.))));
        }
    }
}

/// How much of the header and the tabs is folded away over the log.
#[derive(Clone, Default)]
struct Folding {
    folded: Rc<Cell<Pixels>>,
    /// How high they were drawn last.
    height: Rc<Cell<Pixels>>,
}

impl Folding {
    /// Folds `by` more of them, or less below 0. Says whether that moved them.
    /// The space under them stays, over the log's bar as over a [`PinnedBar`].
    fn fold(&self, by: Pixels, window: &Window) -> bool {
        let before = self.folded.get();
        let most = (self.height.get() - pinned::over(window)).max(px(0.));
        let after = (before + by).clamp(px(0.), most);
        self.folded.set(after);
        after != before
    }

    /// Takes the wheel over the page before the `log` does while it goes down
    /// and there is something to fold, and after it on the way up, once the log
    /// is at its start.
    fn follow_wheel(&self, page: Entity<EntryPage>, log: Entity<LogTab>) -> impl IntoElement {
        let folding = self.clone();
        let paint = move |_: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window, _: &mut App| {
            let place = Cell::new(None);
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                if !hitbox.should_handle_scroll(window) {
                    return;
                }
                let down = -event.delta.pixel_delta(window.line_height()).y;
                let takes = match phase {
                    DispatchPhase::Capture if down > px(0.) => folding.fold(down, window),
                    DispatchPhase::Capture => {
                        place.set(Some(log.read(cx).place(cx)));
                        false
                    }
                    DispatchPhase::Bubble => {
                        let stayed = place.take() == Some(log.read(cx).place(cx));
                        down < px(0.) && stayed && folding.fold(down, window)
                    }
                };
                if takes {
                    page.update(cx, |_, cx| cx.notify());
                    cx.stop_propagation();
                }
            });
        };
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            paint,
        )
        .absolute()
        .size_full()
    }
}

impl EntryPage {
    /// How far the open tab has the header and the tabs scrolled, unless they
    /// are wholly gone.
    pub(super) fn top_scrolled(&self, cx: &mut Context<Self>) -> Pixels {
        match self.tab {
            Tab::Mods => self.mods().cloned().map_or(px(0.), |mods| {
                mods.update(cx, |mods, _| mods.list().first_scrolled())
            }),
            Tab::Worlds if self.worlds.is_some() => {
                let worlds = self.worlds.clone();
                worlds.map_or(px(0.), |worlds| {
                    worlds.update(cx, |worlds, cx| {
                        worlds.with_list(cx, |list| list.first_scrolled())
                    })
                })
            }
            Tab::Screenshots => self.screenshots.clone().map_or(px(0.), |screenshots| {
                screenshots.update(cx, |screenshots, _| screenshots.list().first_scrolled())
            }),
            Tab::Manage | Tab::Worlds | Tab::GameSettings => {
                let scrolled = -self.scroll.page.offset().y;
                match scrolled < self.scroll.folding.height.get() {
                    true => scrolled,
                    false => px(0.),
                }
            }
            Tab::Log => self.scroll.folding.folded.get(),
        }
    }

    /// Has the tab that was opened just now begin with them scrolled so far, and
    /// what it shows come in.
    pub(super) fn begin_at(&mut self, scrolled: Pixels, cx: &mut Context<Self>) {
        match (self.tab, &self.worlds, &self.screenshots) {
            (Tab::Mods, ..) => {
                if let Some(mods) = self.mods().cloned() {
                    mods.update(cx, |mods, _| {
                        mods.list().start_into_first(scrolled);
                        mods.come_in();
                    });
                }
            }
            (Tab::Worlds, Some(worlds), _) => worlds.update(cx, |worlds, cx| {
                worlds.with_list(cx, |list| list.start_into_first(scrolled));
                worlds.come_in();
            }),
            (Tab::Screenshots, _, Some(screenshots)) => screenshots.update(cx, |screenshots, _| {
                screenshots.list().start_into_first(scrolled);
                screenshots.come_in();
            }),
            (Tab::Log, ..) => self.scroll.folding.folded.set(scrolled),
            _ => self.scroll.page.set_offset(point(px(0.), -scrolled)),
        }
    }

    /// The page with the open tab on it.
    pub(super) fn render_scrolling(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list = match self.tab {
            Tab::Mods => self.mods().cloned().map(IntoElement::into_any_element),
            Tab::Worlds => self.worlds.clone().map(IntoElement::into_any_element),
            Tab::Screenshots => self.screenshots.clone().map(IntoElement::into_any_element),
            Tab::Manage | Tab::GameSettings | Tab::Log => None,
        };
        if let Some(list) = list {
            return list;
        }
        if let (Tab::Log, Some(log)) = (self.tab, &self.log) {
            return self.render_folding(log, window, cx);
        }
        let shown = match self.tab {
            Tab::Manage => self.manage.clone().map(IntoElement::into_any_element),
            Tab::Worlds => self.whose.clone().map(IntoElement::into_any_element),
            Tab::GameSettings => self.settings.clone().map(IntoElement::into_any_element),
            _ => None,
        };
        let settings = self.settings.as_ref();
        let bar = settings.filter(|_| self.tab == Tab::GameSettings);
        let bar = bar.map(|settings| {
            let bar = settings.read(cx).search_bar(cx);
            self.scroll.bar.measured(bar, cx.entity_id())
        });
        let is_past = self.scroll.is_past_top();
        let has_bar = bar.is_some();
        self.scroll.bar.is_held = has_bar && is_past(window);
        let (held, in_place) = match self.scroll.bar.is_held {
            true => (bar, Some(self.scroll.bar.space())),
            false => (None, bar),
        };
        let page = &self.scroll.page;
        let body = div().w_full().children(in_place).children(shown);
        let body = div()
            .id("entry-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(page)
            .child(self.top_in_place())
            .child(self.coming_in(body));
        let wheel = page.clone();
        self.scroll
            .bar
            .render(
                held.map(IntoElement::into_any_element),
                body,
                move |down, _| {
                    let most = wheel.max_offset().y;
                    let y = (wheel.offset().y - down).clamp(-most, px(0.));
                    wheel.set_offset(point(px(0.), y));
                },
                move |window| has_bar && is_past(window),
                cx.entity_id(),
                window,
            )
            .vertical_scrollbar(page)
            .into_any_element()
    }

    fn render_folding(
        &self,
        log: &Entity<LogTab>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let folding = &self.scroll.folding;
        // It can be lower than it was, when a note went or the window grew.
        folding.fold(px(0.), window);
        let body = div().flex_1().min_h_0().pl_6().pr_8().pb_4();
        v_flex()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(folding.follow_wheel(cx.entity(), log.clone()))
            .child(self.top_in_place().mt(-folding.folded.get()))
            .child(self.coming_in(body.child(log.clone())))
            .into_any_element()
    }

    fn top_in_place(&self) -> Div {
        div().flex_none().w_full().child(self.top.clone())
    }

    /// `body`, which comes in unless the page does, with the tab on it.
    fn coming_in(&self, body: Div) -> AnyElement {
        match self.changed_tab {
            true => {
                let id = ("tab", self.tab as usize);
                motion::entering(body, id, motion::PART).into_any_element()
            }
            false => body.into_any_element(),
        }
    }
}
