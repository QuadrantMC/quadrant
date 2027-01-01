//! The menu that a button drops, as a ⋯ does. It comes in beside its button,
//! wherever it has room without covering it, and goes back there.
//!
//! gpui-component's own `dropdown_menu` is there and gone at once. This has its
//! menu in its popover too, and draws one that was closed until it is gone.

use std::{cell::Cell, rc::Rc};

use gpui::{
    Anchor, App, Bounds, Context, DismissEvent, Entity, Focusable as _, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Point, Rems, RenderOnce, SharedString, Size,
    Styled as _, Window, anchored, canvas, deferred, div, px, rems,
};
use gpui_component::{
    menu::PopupMenu,
    popover::{Popover, PopoverState},
};

use super::Button;
use crate::motion::{Leaving, PANEL, Ramp};

type Fill = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;

/// A [`Button`] with a menu under it, which `fill` says what is in as it opens.
#[derive(IntoElement)]
pub struct MenuButton {
    button: Button,
    fill: Fill,
}

impl Button {
    pub fn with_menu(
        self,
        fill: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> MenuButton {
        MenuButton {
            button: self,
            fill: Rc::new(fill),
        }
    }
}

#[derive(Default)]
struct Menu {
    open: Option<Entity<PopupMenu>>,
    shown: Ramp,
    leaving: Leaving<Entity<PopupMenu>>,
    /// Where it is on the window.
    at: Rc<Cell<Point<Pixels>>>,
    /// Its button.
    button: Rc<Cell<Bounds<Pixels>>>,
    /// Its own corner or side that is at the button. Only known once it was laid
    /// out, and until then it isn't seen.
    place: Option<Anchor>,
}

/// Between a menu and its button, as [`Popover`] has it.
const GAP: Rems = rems(0.25);
/// The least between a menu and the edge of the window.
const MARGIN: Pixels = px(8.);

/// Where a menu of this `size` doesn't cover its `button` in a window this big:
/// under it, over it, or else at its left or right. Without room anywhere it is
/// under it, as far as the window lets it.
fn place(button: Bounds<Pixels>, size: Size<Pixels>, window: Size<Pixels>, gap: Pixels) -> Anchor {
    let (high, wide) = (size.height + gap + MARGIN, size.width + gap + MARGIN);
    if button.bottom() + high <= window.height {
        Anchor::TopRight
    } else if high <= button.top() {
        Anchor::BottomRight
    } else if wide <= button.left() {
        Anchor::RightCenter
    } else if button.right() + wide <= window.width {
        Anchor::LeftCenter
    } else {
        Anchor::TopRight
    }
}

impl Menu {
    fn close(&mut self, cx: &mut Context<Self>) {
        if let Some(menu) = self.open.take() {
            let shown = std::mem::take(&mut self.shown);
            self.place = None;
            self.leaving.leave(menu, shown, PANEL, cx);
            cx.notify();
        }
    }
}

/// The menu that is open in `popover`, which is made as it opens.
fn opened(
    menu: &Entity<Menu>,
    fill: &Fill,
    window: &mut Window,
    cx: &mut Context<PopoverState>,
) -> Entity<PopupMenu> {
    if let Some(open) = &menu.read(cx).open {
        return open.clone();
    }
    let fill = fill.clone();
    let made = PopupMenu::build(window, cx, move |menu, window, cx| fill(menu, window, cx));
    made.focus_handle(cx).focus(window, cx);
    // The menu is kept by both, so neither may be kept by what it tells them.
    let (popover, state) = (cx.entity().downgrade(), menu.downgrade());
    window
        .subscribe(&made, cx, move |made, _: &DismissEvent, window, cx| {
            // One that is on its way out hears of presses beside it too.
            let state = state.upgrade();
            if state.is_some_and(|state| state.read(cx).open.as_ref() == Some(&made)) {
                let _ = popover.update(cx, |popover, cx| popover.dismiss(window, cx));
            }
        })
        .detach();
    menu.update(cx, |menu, _| menu.open = Some(made.clone()));
    made
}

impl RenderOnce for MenuButton {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.button.interactivity().element_id.clone();
        let id = SharedString::from(format!("menu-of:{id:?}"));
        let menu = window.use_keyed_state(id.clone(), cx, |_, _| Menu::default());
        let leaves = menu.update(cx, |menu, cx| {
            let at = menu.at.get();
            let (gone, placed) = menu.leaving.frame(window, cx)?;
            let gone = placed.apply(div().child(gone.clone()));
            Some(deferred(anchored().position(at).child(gone)).with_priority(1))
        });
        let (closing, fill) = (menu.clone(), self.fill);
        let (button, at_button) = {
            let menu = menu.read(cx);
            (menu.button.clone(), menu.place.unwrap_or(Anchor::TopRight))
        };
        let measure = canvas(move |bounds, _, _| button.set(bounds), |_, _, _, _| {});
        let button = self.button.child(measure.absolute().inset_0());
        let popover = Popover::new(SharedString::from(format!("popover-{id}")))
            .appearance(false)
            .overlay_closable(false)
            .anchor(at_button)
            .trigger(button)
            .on_open_change(move |open, _, cx| {
                if !open {
                    closing.update(cx, |menu, cx| menu.close(cx));
                }
            })
            .content(move |_, window, cx| {
                let open = opened(&menu, &fill, window, cx);
                let (share, at, button, known) = menu.update(cx, |menu, cx| {
                    let share = menu.shown.toward(true, PANEL, window, cx);
                    let share = if menu.place.is_some() { share } else { 0. };
                    (share, menu.at.clone(), menu.button.clone(), menu.place)
                });
                let menu = menu.downgrade();
                let measure = canvas(
                    move |bounds, window, _| {
                        at.set(bounds.origin);
                        let gap = GAP.to_pixels(window.rem_size());
                        let place = place(button.get(), bounds.size, window.viewport_size(), gap);
                        if known != Some(place) {
                            window.on_next_frame(move |_, cx| {
                                let _ = menu.update(cx, |menu, cx| {
                                    if menu.open.is_some() {
                                        menu.place = Some(place);
                                        cx.notify();
                                    }
                                });
                            });
                        }
                    },
                    |_, _, _, _| {},
                );
                div()
                    .child(measure.absolute().size_full())
                    .child(PANEL.at(share).apply(div().child(open)))
            });
        div().flex().child(popover).children(leaves)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Render, TestAppContext, VisualTestContext, point, size};
    use gpui_component::menu::PopupMenuItem;

    use super::*;
    use crate::{
        test_app::{self, at_rest, comes_in, press, press_keys},
        theme::Tone,
        widgets,
    };

    #[derive(Default)]
    struct Page(usize);

    impl Render for Page {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = cx.entity();
            let button = widgets::filled("more", Tone::Control, cx).size_10();
            div()
                .size_full()
                .child(
                    button
                        .debug_selector(|| "more".into())
                        .with_menu(move |menu, _, _| {
                            let page = page.clone();
                            let entry = PopupMenuItem::element(|_, _| {
                                div().debug_selector(|| "entry".into()).child("Entry")
                            });
                            menu.item(entry.on_click(move |_, _, cx| {
                                page.update(cx, |page, _| page.0 += 1);
                            }))
                        }),
                )
        }
    }

    fn shows(cx: &mut VisualTestContext) -> bool {
        cx.run_until_parked();
        cx.debug_bounds("entry").is_some()
    }

    #[gpui::test]
    fn a_menu_comes_in_and_is_there_until_it_has_gone(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, |_, _| Page::default());
        let cx = &mut cx;
        at_rest(cx);
        press(cx, "more");
        assert!(comes_in("entry", cx) < 0., "from under its button");
        press_keys("escape", cx);
        assert!(shows(cx), "it is on its way");
        // Where it was takes no press any more.
        press(cx, "entry");
        at_rest(cx);
        assert!(!shows(cx));
        assert_eq!(page.read_with(cx, |page, _| page.0), 0);

        press(cx, "more");
        at_rest(cx);
        press(cx, "entry");
        at_rest(cx);
        assert_eq!(page.read_with(cx, |page, _| page.0), 1);
        assert!(!shows(cx));
    }

    #[gpui::test]
    fn a_menu_opens_again_while_it_goes(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Page::default());
        let cx = &mut cx;
        at_rest(cx);
        for _ in 0..2 {
            press(cx, "more");
            at_rest(cx);
            assert!(shows(cx));
            press(cx, "more");
        }
        press(cx, "more");
        at_rest(cx);
        assert!(shows(cx));
    }

    #[test]
    fn a_menu_is_where_it_doesnt_cover_its_button() {
        let window = size(px(1000.), px(600.));
        let at = |x: f32, y: f32, high: f32| {
            let button = Bounds::new(point(px(x), px(y)), size(px(40.), px(40.)));
            place(button, size(px(300.), px(high)), window, px(4.))
        };
        assert_eq!(at(900., 50., 400.), Anchor::TopRight);
        assert_eq!(at(900., 500., 400.), Anchor::BottomRight);
        assert_eq!(at(900., 250., 400.), Anchor::RightCenter);
        assert_eq!(at(100., 250., 400.), Anchor::LeftCenter);
    }

    /// In the middle of a window that it nearly fills.
    #[gpui::test]
    fn a_tall_menu_opens_beside_its_button(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| Tall);
        let cx = &mut cx;
        cx.simulate_resize(size(px(800.), px(300.)));
        at_rest(cx);
        press(cx, "more");
        at_rest(cx);
        let button = cx.debug_bounds("more").unwrap();
        for entry in ["first", "last"] {
            let entry = cx.debug_bounds(entry).unwrap();
            assert!(entry.right() <= button.left(), "{entry:?} {button:?}");
            assert!(entry.top() >= px(0.) && entry.bottom() <= px(300.));
        }
    }

    struct Tall;

    impl Render for Tall {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let button = widgets::filled("more", Tone::Control, cx)
                .size_10()
                .debug_selector(|| "more".into())
                .with_menu(|menu, _, _| {
                    let names = ["first", "", "", "", "", "", "last"];
                    names.into_iter().fold(menu, |menu, name| {
                        menu.item(PopupMenuItem::element(move |_, _| {
                            div().debug_selector(|| name.into()).child("Entry")
                        }))
                    })
                });
            div()
                .size_full()
                .child(div().absolute().top(px(130.)).right(px(20.)).child(button))
        }
    }
}
