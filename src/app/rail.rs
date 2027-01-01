//! The page rail: a button per page, over tiles that say which one is open.
//!
//! The buttons are see-through until the pointer is on one. Each has a tile
//! behind it, the open page's in a color of its own. On the way to another page
//! all of them are alike and a tile in that color glides over them, so that at
//! rest no tile lies over another and a see-through color stays as the theme
//! has it. The theme's marker rides on the open tile, and with a bevel each
//! button sinks as far as that is on it.
//!
//! A click opens a page as it was left, and a double click as it first opens.

use gpui::{
    ClickEvent, Context, Div, InteractiveElement as _, IntoElement, ParentElement as _, Rgba,
    Styled as _, div, prelude::FluentBuilder as _, px, relative, rems,
};
use gpui_component::{Icon, h_flex, v_flex};

use super::{QuadrantApp, remember_page};
use crate::{
    motion,
    route::Route,
    theme::{self, Colors},
    widgets::{self, Button},
};

/// The rail with `open` as the open page, and room `below_controls` for the
/// window buttons macOS draws over it.
pub fn rail(open: Route, below_controls: bool, cx: &mut Context<QuadrantApp>) -> impl IntoElement {
    let p = theme::palette();
    let routes: Vec<_> = Route::offered(cx).collect();
    let place = routes.iter().position(|route| *route == open).unwrap_or(0);
    let column = v_flex().relative().gap_2();
    let buttons: Vec<_> = routes.iter().map(|route| button(*route, cx)).collect();
    let pages = motion::gliding(column, "pages", place as f32, |column, at| {
        draw(column, buttons, at)
    });
    let line = div()
        .w(px(theme::look().divider_width))
        .h_full()
        .bg(p.divider);
    h_flex()
        .h_full()
        .child(
            div()
                .mx_2()
                .when(below_controls, |this| this.pt_8())
                .child(pages),
        )
        .bg(p.chrome)
        .child(line)
}

/// The `buttons` in `column`, with the open tile `at` this place among them.
fn draw(column: Div, buttons: Vec<Button>, at: f32) -> Div {
    let p = theme::palette();
    let gliding = at.fract() != 0.;
    // How far the open tile is on the button at `index`.
    let share = |index: usize| (1. - (at - index as f32).abs()).max(0.);
    let open = |index: usize| !gliding && share(index) == 1.;
    let tiles = (0..buttons.len()).map(|index| {
        tile(match open(index) {
            true => p.rail_button_active,
            false => p.rail_button,
        })
    });
    let buttons = buttons.into_iter().enumerate().map(|(index, button)| {
        div()
            .relative()
            .flex_none()
            .child(button.shadow(theme::edges(share(index))))
            .children(marker().filter(|_| open(index)))
    });
    // What rides between two buttons, which are 3.5 rems apart.
    let riding = || div().absolute().left_0().top(rems(3.5 * at)).size_12();
    column
        .child(v_flex().absolute().inset_0().gap_2().children(tiles))
        .when(gliding, |this| {
            this.child(riding().child(tile(p.rail_button_active)))
        })
        .children(buttons)
        .when(gliding, |this| this.child(riding().children(marker())))
}

fn tile(fill: Rgba) -> Div {
    div()
        .flex_none()
        .size_12()
        .rounded(theme::radius_pill())
        .bg(fill)
}

/// The bar at the left of the open tile, inside its edge, where the theme has
/// one.
fn marker() -> Option<Div> {
    let fill = theme::palette().rail_marker;
    (fill.a > 0.).then(|| {
        div()
            .debug_selector(|| "rail-marker".into())
            .absolute()
            .left(px(theme::look().bevel))
            .top(relative(0.5))
            .mt(px(-10.))
            .w(px(4.))
            .h(px(20.))
            .bg(fill)
    })
}

/// The button of `route`: the page's accent under the pointer, nothing but the
/// icon without it.
fn button(route: Route, cx: &mut Context<QuadrantApp>) -> Button {
    let label = route.label(cx);
    let accent = accent(route);
    let colors = Colors::new(accent.alpha(0.), accent, theme::palette().text);
    widgets::colored(route.id(), colors, cx)
        .size_12()
        .debug_selector(|| format!("rail-{}", route.name()))
        .child(Icon::new(route.icon(cx)).size_6())
        .accessibility_label(label.clone())
        .tooltip(label)
        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
            remember_page(route, cx);
            this.navigate(route, window, cx);
            if event.click_count() == 2 {
                this.start_over(route, cx);
            }
        }))
}

fn accent(route: Route) -> Rgba {
    let p = theme::palette();
    match route {
        Route::Modpacks => p.rail_modpacks,
        Route::CurrentModpack => p.rail_current_modpack,
        Route::Search => p.rail_search,
        Route::InstalledContent => p.rail_installed_content,
        Route::Friends => p.rail_friends,
        Route::QuadrantId => p.rail_account,
        Route::Settings => p.rail_settings,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Modifiers, Pixels, TestAppContext, VisualTestContext};

    use super::*;
    use crate::{
        test_app::{self, at_rest, frame},
        theme::{Look, Palette, tests::in_look},
    };

    const MS: Duration = Duration::from_millis(1);

    #[gpui::test]
    fn the_open_tile_glides_to_the_page_and_buttons_answer_meanwhile(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (app, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Modpacks, window, cx)
        });
        let marked = Look {
            palette: Palette {
                rail_marker: gpui::rgb(0xffffff),
                ..Look::QUADRANT.palette
            },
            ..Look::QUADRANT
        };
        let height = |of: &'static str, cx: &mut VisualTestContext| -> Pixels {
            cx.debug_bounds(of).expect(of).center().y
        };
        let press = |button: &'static str, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(button).expect(button).center();
            cx.simulate_click(at, Modifiers::default());
            cx.run_until_parked();
        };
        // Each edge is on a pixel of its own.
        let near = |a: Pixels, b: Pixels| (a - b).abs() < px(1.);
        in_look(marked, || {
            cx.update(|window, _| window.refresh());
            at_rest(&mut cx);
            let first = height("rail-apply", &mut cx);
            let last = height("rail-account", &mut cx);
            assert!(near(height("rail-marker", &mut cx), first));

            press("rail-account", &mut cx);
            assert!(near(height("rail-marker", &mut cx), first));
            assert!(frame(&mut cx, 60 * MS));
            let midway = height("rail-marker", &mut cx);
            assert!(midway > first + px(20.) && midway < last - px(20.));

            // It turns to another page from where it is.
            press("rail-search", &mut cx);
            assert_eq!(
                app.read_with(&cx, |app, _| app.history.current()),
                Route::Search
            );
            assert_eq!(height("rail-marker", &mut cx), midway);
            at_rest(&mut cx);
            let search = height("rail-search", &mut cx);
            assert!(near(height("rail-marker", &mut cx), search));
            assert!(!frame(&mut cx, 40 * MS), "nothing asks for frames");

            cx.update(|_, cx| cx.set_reduce_motion(true));
            press("rail-apply", &mut cx);
            assert!(near(height("rail-marker", &mut cx), first));
        });
    }
}
