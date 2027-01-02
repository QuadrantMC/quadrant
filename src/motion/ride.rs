//! The tile that rides from one of several places to the next: a row of tabs'
//! or the rail's.

use std::{cell::RefCell, rc::Rc};

use gpui::{App, Bounds, Div, Pixels, SpringState, Styled, Window, point, px};

use super::{Beat, Clock, lasts, spring};

/// What the edge on the side it goes to takes, and the one behind it. In
/// between the tile is longer than its places, as if it were pulled there.
const AHEAD: Beat = Beat::glide(0.85);
const BEHIND: Beat = Beat::glide(1.5);

/// Until one is there.
#[cfg(any(test, feature = "screenshot"))]
pub(super) fn longest() -> std::time::Duration {
    BEHIND.time()
}

/// The edges of a tile: left, top, right and bottom.
type Edges = [SpringState; 4];

/// The tile of the open one among several places. The view keeps it, since the
/// places may be drawn in another view the next time.
#[derive(Clone, Default)]
pub struct Ride(Rc<RefCell<State>>);

#[derive(Default)]
struct State {
    open: Option<usize>,
    /// Where the places were drawn last, from the first one's corner.
    places: Vec<Bounds<Pixels>>,
    clock: Clock,
    /// Where the edges were when it set off, and which of them go ahead.
    from: Edges,
    ahead: [bool; 4],
    now: Option<Edges>,
}

impl State {
    fn place(&self, index: Option<usize>) -> Option<Edges> {
        let place = self.places.get(index?)?;
        let edges = [place.left(), place.top(), place.right(), place.bottom()];
        Some(edges.map(|edge| SpringState {
            position: edge.into(),
            velocity: 0.,
        }))
    }
}

/// Where the tile is this frame.
pub struct Riding {
    open: Option<usize>,
    places: Vec<Bounds<Pixels>>,
    /// `None` at rest.
    tile: Option<Bounds<Pixels>>,
}

impl Ride {
    /// Moves it on to the `open` one of `count` places and asks for another frame
    /// of the current view until it is there. From one of another number of
    /// places it goes at once.
    pub fn frame(&self, open: Option<usize>, count: usize, window: &Window, cx: &App) -> Riding {
        let state = &mut *self.0.borrow_mut();
        if state.places.len() != count {
            *state = State::default();
        }
        if state.open != open {
            let from = state.now.or_else(|| state.place(state.open));
            state.open = open;
            state.clock = Clock::Rest;
            if let Some((from, to)) = from.zip(state.place(open)) {
                let back = |edge: usize| to[edge].position < from[edge].position;
                let (left, up) = (back(0), back(1));
                state.from = from;
                state.ahead = [left, up, !left, !up];
                state.clock = Clock::Pending;
            }
        }
        state.now = None;
        let elapsed = state.clock.elapsed(lasts(BEHIND, cx), window, cx);
        if let Some((elapsed, to)) = elapsed.zip(state.place(open)) {
            state.now = Some(std::array::from_fn(|edge| {
                let beat = if state.ahead[edge] { AHEAD } else { BEHIND };
                let spring = spring(lasts(beat, cx), 0.);
                spring.step(state.from[edge], to[edge].position, elapsed.as_secs_f32())
            }));
        }
        let tile = state.now.map(|edges| {
            let [left, top, right, bottom] = edges.map(|edge| px(edge.position));
            let corner = point(left, top);
            Bounds::from_corners(corner, point(right.max(left), bottom.max(top)))
        });
        Riding {
            open,
            places: state.places.clone(),
            tile,
        }
    }

    /// `items`, whose children are the places. What [`Riding`] gives has to be in
    /// the same corner as the first of them.
    pub fn over(&self, items: Div) -> Div {
        let state = self.0.clone();
        items.on_children_prepainted(move |mut drawn, _, _| {
            let corner = drawn.first().map(|first| first.origin);
            for place in &mut drawn {
                place.origin -= corner.unwrap_or_default();
            }
            state.borrow_mut().places = drawn;
        })
    }
}

impl Riding {
    /// Whether it is on its way.
    pub fn moves(&self) -> bool {
        self.tile.is_some()
    }

    /// How much of the place at `index` the tile covers, from 0 to 1.
    pub fn share(&self, index: usize) -> f32 {
        let Some(tile) = self.tile else {
            return f32::from(self.open == Some(index));
        };
        let Some(place) = self.places.get(index) else {
            return 0.;
        };
        let both = tile.intersect(place).size;
        let share = (both.width / place.size.width) * (both.height / place.size.height);
        if share.is_finite() {
            share.clamp(0., 1.)
        } else {
            0.
        }
    }

    /// `tile` where it rides, and nothing at rest: then the open place has to
    /// look like it, so that no color lies over another.
    pub fn tile<E: Styled>(&self, tile: E) -> Option<E> {
        Some(placed(tile, self.tile?))
    }

    /// What stands for the places themselves while the tile rides over them.
    pub fn places<E: Styled>(&self, each: impl Fn() -> E) -> Vec<E> {
        let places = self.tile.map_or(&[][..], |_| &self.places);
        places.iter().map(|place| placed(each(), *place)).collect()
    }
}

fn placed<E: Styled>(element: E, at: Bounds<Pixels>) -> E {
    element
        .absolute()
        .left(at.left())
        .top(at.top())
        .w(at.size.width)
        .h(at.size.height)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{
        AnyElement, InteractiveElement as _, IntoElement as _, ParentElement as _, TestAppContext,
        VisualTestContext, div,
    };
    use gpui_component::h_flex;

    use super::*;
    use crate::test_app::{View, at_rest, change, frame, stage};

    const MS: Duration = Duration::from_millis(1);

    #[derive(Default)]
    struct Tabs {
        ride: Ride,
        open: usize,
        /// How wide each of them is.
        widths: Vec<f32>,
        shares: Vec<f32>,
    }

    fn draw(tabs: &mut Tabs, window: &mut Window, cx: &mut App) -> AnyElement {
        let count = tabs.widths.len();
        let riding = tabs.ride.frame(Some(tabs.open), count, window, cx);
        tabs.shares = (0..count).map(|index| riding.share(index)).collect();
        let each = tabs.widths.iter().map(|width| div().w(px(*width)).h_8());
        div()
            .relative()
            .pl_2()
            .children(riding.tile(div().debug_selector(|| "tile".into())))
            .child(tabs.ride.over(h_flex().gap_2()).children(each))
            .into_any_element()
    }

    fn tabs(cx: &mut TestAppContext) -> (View<Tabs>, &mut VisualTestContext) {
        let widths = vec![40., 100., 60.];
        let state = Tabs {
            widths,
            ..Tabs::default()
        };
        stage(cx, state, draw)
    }

    /// Its left and its right edge, while it is on its way.
    fn tile(cx: &mut VisualTestContext) -> Option<(f32, f32)> {
        let tile = cx.debug_bounds("tile")?;
        Some((tile.left().into(), tile.right().into()))
    }

    #[gpui::test]
    fn the_tile_is_stretched_on_its_way_and_as_wide_as_each_place(cx: &mut TestAppContext) {
        let (view, cx) = tabs(cx);
        assert_eq!(tile(cx), None, "the open place looks like it at rest");
        assert!(!frame(cx, MS), "nothing asks for frames");

        for (open, from, to) in [(2, (0., 40.), (156., 216.)), (0, (156., 216.), (0., 40.))] {
            change(&view, cx, |tabs| tabs.open = open);
            assert_eq!(tile(cx), Some(from), "it sets out from where it was");
            assert!(frame(cx, 80 * MS));
            let (left, right) = tile(cx).unwrap();
            let gone = |now: f32, from: f32, to: f32| (now - from) / (to - from);
            let (left_gone, right_gone) = (gone(left, from.0, to.0), gone(right, from.1, to.1));
            let (front, behind) = match to > from {
                true => (right_gone, left_gone),
                false => (left_gone, right_gone),
            };
            assert!(
                0. < behind && behind < front && front < 1.,
                "{behind} {front}"
            );
            assert!(right - left > 60., "longer than both places");
            let shares = view.read_with(cx, |view, _| view.state.shares.clone());
            assert!(
                shares.iter().all(|share| (0. ..=1.).contains(share)),
                "{shares:?}"
            );
            at_rest(cx);
            assert_eq!(tile(cx), None);
            let shares = view.read_with(cx, |view, _| view.state.shares.clone());
            assert_eq!(shares.iter().position(|share| *share == 1.), Some(open));
            assert_eq!(shares.iter().sum::<f32>(), 1.);
        }
    }

    #[gpui::test]
    fn it_turns_to_another_place_from_where_it_is(cx: &mut TestAppContext) {
        let (view, cx) = tabs(cx);
        change(&view, cx, |tabs| tabs.open = 2);
        frame(cx, 80 * MS);
        let midway = tile(cx);
        change(&view, cx, |tabs| tabs.open = 1);
        assert_eq!(tile(cx), midway);
        at_rest(cx);
        assert_eq!(tile(cx), None);
    }

    #[gpui::test]
    fn it_goes_at_once_among_other_places_and_under_reduce_motion(cx: &mut TestAppContext) {
        let (view, cx) = tabs(cx);
        change(&view, cx, |tabs| {
            tabs.widths.push(50.);
            tabs.open = 3;
        });
        assert_eq!(tile(cx), None);
        cx.update(|_, cx| cx.set_reduce_motion(true));
        change(&view, cx, |tabs| tabs.open = 0);
        assert_eq!(tile(cx), None);
        assert!(!frame(cx, MS));
    }
}
