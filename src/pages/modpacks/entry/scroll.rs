//! How the page of an entry scrolls: all of it does, the header and the tabs
//! too. A tab with a list has them as the list's first item. Another tab scrolls
//! under them with the page, and the search of the game settings stays at the
//! top, as the bar over the mods does ([`PinnedBar`]). The log is as long as a game made it and is read
//! from its end, so over it they fold away instead ([`Folding`]).
//!
//! Whichever tab is opened next has them where the last one had them, so they
//! stay as the two pages under them slide. Each tab has a [`Top`] of its own, and
//! only the open one's is filled.

use std::{cell::Cell, rc::Rc};

use gpui::{
    AnyElement, AnyView, App, Bounds, Context, DispatchPhase, Div, Entity, Hitbox, HitboxBehavior,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render, ScrollEvent,
    ScrollHandle, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, canvas, div,
    point, px,
};
use gpui_component::{scroll::ScrollableElement as _, v_flex};

use super::{EntryPage, Tab};
use crate::{
    motion::{BESIDE, Ramp},
    pages::entry_tabs::{
        LogTab,
        pinned::{self, PinnedBar},
    },
};

/// The header and the tabs, drawn wherever the tab `of` scrolls them while it is
/// the open one. Under one that leaves there is as much space.
pub(super) struct Top {
    pub page: WeakEntity<EntryPage>,
    pub of: Tab,
}

impl Render for Top {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = self.page.upgrade();
        if let Some(page) = page.filter(|page| page.read(cx).tab != self.of) {
            return div().h(page.read(cx).scroll.folding.height.get());
        }
        let page = self.page.update(cx, |page, cx| {
            let height = page.scroll.folding.height.clone();
            (page.render_top(window, cx), height)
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
    /// Of the page, for each [`Tab`] that scrolls with it.
    pages: [ScrollHandle; 6],
    folding: Folding,
    /// The search of the game settings.
    bar: PinnedBar,
}

impl Scroll {
    fn page(&self, tab: Tab) -> &ScrollHandle {
        &self.pages[tab as usize]
    }

    /// Whether the header and the tabs are so far gone that the search of the game
    /// settings is at the top of the screen.
    fn is_past_top(&self) -> impl Fn(&Window) -> bool + 'static {
        let page = self.page(Tab::GameSettings).clone();
        let height = self.folding.height.clone();
        move |window| -page.offset().y > height.get() - pinned::over(window)
    }

    /// Scrolls back to where what is under them begins, if that is further up.
    pub(super) fn leave_top(&self, window: &Window) {
        if self.bar.is_held {
            let top = self.folding.height.get() - pinned::over(window);
            let page = self.page(Tab::GameSettings);
            page.set_offset(point(px(0.), -top.max(px(0.))));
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
                let scrolled = -self.scroll.page(self.tab).offset().y;
                match scrolled < self.scroll.folding.height.get() {
                    true => scrolled,
                    false => px(0.),
                }
            }
            Tab::Log => self.scroll.folding.folded.get(),
        }
    }

    /// Has the tab that was opened just now begin with them `scrolled` so far, and
    /// what it shows come in from its side as that of the one `before` leaves.
    pub(super) fn take_turns(&mut self, before: Tab, scrolled: Pixels, cx: &mut Context<Self>) {
        let is_left = (self.tab as usize) < before as usize;
        let goes = BESIDE.from_left_if(!is_left);
        self.leaving.leave(before, Ramp::resting(true), goes, cx);
        let comes = BESIDE.from_left_if(is_left);
        self.coming.come((), comes);
        match (self.tab, &self.worlds, &self.screenshots) {
            (Tab::Mods, ..) => {
                if let Some(mods) = self.mods().cloned() {
                    mods.update(cx, |mods, _| {
                        mods.list().start_into_first(scrolled);
                        mods.come_in(comes);
                    });
                }
            }
            (Tab::Worlds, Some(worlds), _) => worlds.update(cx, |worlds, cx| {
                worlds.with_list(cx, |list| list.start_into_first(scrolled));
                worlds.come_in(comes);
            }),
            (Tab::Screenshots, _, Some(screenshots)) => screenshots.update(cx, |screenshots, _| {
                screenshots.list().start_into_first(scrolled);
                screenshots.come_in(comes);
            }),
            (Tab::Log, ..) => self.scroll.folding.folded.set(scrolled),
            _ => {
                let page = self.scroll.page(self.tab);
                page.set_offset(point(px(0.), -scrolled));
            }
        }
    }

    /// The page with the open tab on it, and over that the one that leaves.
    pub(super) fn render_tab_pages(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        self.coming.frame(window, cx);
        let leaving = self.leaving.frame(window, cx);
        let leaving = leaving.map(|(tab, placed)| (*tab, placed));
        // One that is opened again meanwhile is not two pages.
        let leaving = leaving.filter(|(tab, _)| *tab != self.tab);
        let open = self.render_scrolling(self.tab, window, cx);
        let page = |tab: Tab| div().id(("tab", tab as usize)).absolute().inset_0();
        let leaving = leaving.map(|(tab, placed)| {
            let left = self.render_scrolling(tab, window, cx);
            placed.apply(page(tab).child(left))
        });
        div()
            .relative()
            .size_full()
            .overflow_hidden()
            .child(page(self.tab).child(open))
            .children(leaving)
    }

    /// The page with `tab` on it.
    fn render_scrolling(
        &mut self,
        tab: Tab,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let list = match tab {
            Tab::Mods => self.mods().cloned().map(IntoElement::into_any_element),
            Tab::Worlds => self.worlds.clone().map(IntoElement::into_any_element),
            Tab::Screenshots => self.screenshots.clone().map(IntoElement::into_any_element),
            Tab::Manage | Tab::GameSettings | Tab::Log => None,
        };
        if let Some(list) = list {
            return list;
        }
        if let (Tab::Log, Some(log)) = (tab, &self.log) {
            return self.render_folding(log, window, cx);
        }
        let shown = match tab {
            Tab::Manage => self.manage.clone().map(IntoElement::into_any_element),
            Tab::Worlds => self.whose.clone().map(IntoElement::into_any_element),
            Tab::GameSettings => self.settings.clone().map(IntoElement::into_any_element),
            _ => None,
        };
        let settings = self.settings.as_ref();
        let bar = settings.filter(|_| tab == Tab::GameSettings);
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
        let page = self.scroll.page(tab);
        let body = div().w_full().children(in_place).children(shown);
        let body = div()
            .id("entry-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(page)
            .child(self.top_in_place(tab))
            .child(self.coming_in(tab, body));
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
            .child(self.top_in_place(Tab::Log).mt(-folding.folded.get()))
            .child(self.coming_in(Tab::Log, body.child(log.clone())))
            .into_any_element()
    }

    /// The header and the tabs of `tab`.
    pub(super) fn top(&self, tab: Tab) -> AnyView {
        self.tops[tab as usize].clone()
    }

    fn top_in_place(&self, tab: Tab) -> Div {
        div().flex_none().w_full().child(self.top(tab))
    }

    /// The `body` of `tab`, which comes in if that was opened just now.
    fn coming_in(&self, tab: Tab, body: Div) -> impl IntoElement + use<> {
        self.coming.place(body, |_| tab == self.tab)
    }
}
