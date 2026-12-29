//! The app's motion. This file alone times anything; a view names what moves,
//! never how long or how far.
//!
//! The theme's [`Motion`] is six numbers. A [`Play`] is one way the app moves,
//! each of its times a share of one of them: [`PAGE`] for what fills the
//! window, [`PANEL`] for what drops from a button, [`PART`] for a part of a
//! page, [`FADE`] for what only appears, [`CARD`] for the mod cards, [`GROW`]
//! for the install page out of its card, [`FOLD`] for what folds away.
//!
//! What plays them:
//!
//! - [`entering`]: an element that comes in as it mounts. A new id plays it
//!   again; [`Play::from_above_if`] turns its way around.
//!
//!   `entering(page, ("page", self.shown), PAGE)`
//!
//! - [`arriving`]: an element that comes in when `here` turns true while its
//!   place is on screen, as what a spinner stood for. Mounted with it already
//!   true, it is at rest.
//!
//!   `arriving(match &self.files { .. }, "files", loaded, PART)`
//!
//!   [`arrived`] gives the number alone, for what draws two things from it, as
//!   an icon over the letter that stood for it.
//!
//! - [`gliding`]: a number that springs to its new value, as a switch's thumb
//!   from 0 to 1. It mounts at rest, and may pass its value a little.
//!
//!   `gliding(thumb, "thumb", f32::from(on), |thumb, at| thumb.ml(way * at))`
//!
//! - [`lively`]: an element built from how much the pointer is on it and
//!   presses it, from 0 to 1 each.
//!
//!   `lively("row", move |heat, _, _| row.bg(mix(fill, hover, heat.hover)))`
//!
//!   What is clicked is drawn by it already: `widgets::Button`, and any other
//!   box through `widgets::glow`. [`lively_while`] is for what may be disabled.
//!
//! - [`Ramp`]: the same between gone and there for a view that needs the
//!   number itself, or has to know when it is over. The view keeps it and asks
//!   it in `render`; turned back midway it goes on from where it is.
//!
//!   `let share = self.unfolded.toward(self.open, FOLD, window, cx);`
//!
//!   [`Play::at`] makes a place of the share, as for a panel that may be
//!   closed while it opens, and lets clicks through while it closes:
//!   `PANEL.at(share).reachable(self.open).apply(panel)`.
//!
//! - [`Clock`]: the entrance of a grid's cards, one for all of them.
//!
//!   `self.cards = self.entrance.cards(window, cx);` and then for each card
//!   `self.cards.place(card, index)`
//!
//! - [`Coming`]: what is new in a list whose rows are drawn only while they are
//!   on screen, where [`arriving`] has no place that stays. The view says what
//!   it is and which rows are part of it.
//!
//!   `self.coming.come(New::All, PART);`, in `render`
//!   `self.coming.frame(window, cx);` and then for each row
//!   `self.coming.place(row, |new| new.has(name))`
//!
//! - [`Leaving`]: what the view no longer has, kept until it is gone from the
//!   screen. It goes from where its [`Ramp`] had brought it, and what is under
//!   it gets the clicks.
//!
//!   `if let Some((old, placed)) = self.leaving.frame(window, cx) {
//!   placed.apply(draw(old)) }`
//!
//! - [`turning_slowly`] and [`turning_quickly`]: the spinners' arcs. The window
//!   turns them in the frame it has, so nothing is drawn again.
//!
//! All of them read the executor's clock, which a test moves with
//! `advance_clock` or, to the end, with `test_app::at_rest`. Each starts at the
//! first frame that draws it and asks for frames only while it moves. A time of
//! zero, and the system's setting to reduce motion, put everything in its place
//! at once.
//!
//! An id has to be unique only within the ids around it. The state behind it
//! lives while the element is drawn: a list row that was scrolled away comes
//! back at rest from everything but [`entering`], which plays again.
//!
//! Whatever has a place moves on one spring, which is at rest when its time is
//! over however far the theme lets it bounce; opacity never bounces.
//!
//! The install page still grows out of its card through [`reveal`],
//! [`hero_open`] and [`hero_close`], and Search's filters fold as [`sidebar`]
//! says: times of their own, which the plays are to replace.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnimationExt as _, AnyElement, App, Bounds, ContentMask, DispatchPhase, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseExitEvent, MouseMoveEvent, MouseUpEvent, Pixels, Rgba,
    SpringAnimation, SpringConfig, SpringPlayback, SpringState, Styled, Svg, TimedTransformation,
    Transformation, Window, fill, point, px, size,
};

use crate::theme::{self, Motion};

/// A share of one of the theme's times.
#[derive(Clone, Copy)]
struct Beat(fn(&Motion) -> Duration, f32);

impl Beat {
    const fn hover(share: f32) -> Self {
        Self(|motion| motion.hover, share)
    }

    const fn glide(share: f32) -> Self {
        Self(|motion| motion.glide, share)
    }

    const fn enter(share: f32) -> Self {
        Self(|motion| motion.enter, share)
    }

    const fn leave(share: f32) -> Self {
        Self(|motion| motion.leave, share)
    }

    fn time(self) -> Duration {
        (self.0)(&theme::look().motion).mul_f32(self.1)
    }
}

/// How long `beat` takes now: no time at all under reduce motion.
fn lasts(beat: Beat, cx: &App) -> Duration {
    if cx.reduce_motion() {
        Duration::ZERO
    } else {
        beat.time()
    }
}

/// One way the app moves, as shares of what the theme says. Only this module
/// makes them.
#[derive(Clone, Copy)]
pub struct Play {
    come: Beat,
    go: Beat,
    /// How far below its place it starts, as a share of the theme's `travel`;
    /// below 0 it starts above.
    travel: f32,
    /// Its share of the theme's `bounce`. What goes never bounces.
    bounce: f32,
}

/// What fills the window or stands over it: a page, a snackbar.
pub const PAGE: Play = Play {
    come: Beat::enter(1.),
    go: Beat::leave(1.),
    travel: 1.,
    bounce: 1.,
};

/// What drops from a button.
pub const PANEL: Play = Play {
    come: Beat::enter(0.7),
    go: Beat::leave(1.),
    travel: -2. / 3.,
    bounce: 1.,
};

/// A part of a page: what a spinner stood for, what was folded, a title.
pub const PART: Play = Play {
    come: Beat::enter(0.6),
    go: Beat::leave(1.),
    travel: 1. / 3.,
    bounce: 1.,
};

/// What appears where it is: an icon, a spinner.
pub const FADE: Play = Play {
    come: Beat::enter(0.5),
    go: Beat::leave(1.),
    travel: 0.,
    bounce: 0.,
};

/// A mod card, which [`Clock::cards`] plays.
pub const CARD: Play = Play {
    come: Beat::enter(1.3),
    go: Beat::leave(1.),
    travel: 1.,
    bounce: 1.,
};

/// The install page out of its card and back. Its panel goes hundreds of
/// pixels, so it hardly bounces.
#[allow(dead_code, reason = "waits for the install page to turn back midway")]
pub const GROW: Play = Play {
    come: Beat::enter(1.6),
    go: Beat::leave(1.1),
    travel: 2. / 3.,
    bounce: 0.24,
};

/// What folds away and back, as Search's filters.
pub const FOLD: Play = Play {
    come: Beat::glide(1.),
    go: Beat::glide(1.),
    travel: 0.,
    bounce: 0.,
};

/// The title bar's bell ringing, which dies away as it comes to rest.
pub const RING: Play = Play {
    come: Beat::glide(2.),
    ..FOLD
};

/// What [`gliding`] plays.
const GLIDE: Play = Play {
    bounce: 0.5,
    ..FOLD
};

/// The pointer over something [`lively`], and pressing it.
const HOVER: Play = Play {
    come: Beat::hover(0.75),
    go: Beat::hover(1.33),
    travel: 0.,
    bounce: 0.,
};
const PRESS: Play = Play {
    come: Beat::hover(0.4),
    go: Beat::hover(1.),
    ..HOVER
};

/// How much later than the card before it a mod card comes in, and how many
/// cards wait that long. The rest come with the last of them.
const NEXT_CARD: Beat = Beat::enter(0.06);
const WAITING_CARDS: usize = 6;

impl Play {
    /// The same, from the other side when `above`: a [`PAGE`] then comes from
    /// above, as one does that is further up the rail.
    #[expect(clippy::wrong_self_convention, reason = "it says where from")]
    pub const fn from_above_if(self, above: bool) -> Self {
        let side = if above { -1. } else { 1. };
        Self {
            travel: side * self.travel,
            ..self
        }
    }

    /// Where something is that is `share` of the way from gone, 0, to there,
    /// 1, as a [`Ramp`] says. Opaque a little before it is there, since the
    /// bounciest theme springs back by a fifth of the way.
    pub fn at(self, share: f32) -> Placed {
        Placed {
            offset: self.way() * (1. - share),
            opacity: (share / 0.8).clamp(0., 1.),
            reachable: true,
        }
    }

    fn way(self) -> Pixels {
        theme::look().motion.travel * self.travel
    }

    fn bounce(self) -> f32 {
        theme::look().motion.bounce * self.bounce
    }

    /// Where it is `elapsed` into coming, which `lasts` so long.
    fn coming(self, elapsed: Duration, lasts: Duration) -> Placed {
        if elapsed >= lasts {
            return Placed::THERE;
        }
        let start = SpringState {
            position: 1.,
            velocity: 0.,
        };
        let left = spring(lasts, self.bounce()).step(start, 0., elapsed.as_secs_f32());
        Placed {
            offset: self.way() * left.position,
            opacity: ENTER_FADE_EASE.at(elapsed, lasts),
            reachable: true,
        }
    }
}

/// The spring that is at rest `lasts` after it was let go: critically damped
/// at a `bounce` of 0, and past its place by an eighth of the way at 0.5. At
/// that and 350 ms it has a stiffness of 500 and a damping of 25.
fn spring(lasts: Duration, bounce: f32) -> SpringConfig {
    let damping = if bounce <= 0.5 {
        1. - 0.882 * bounce
    } else {
        0.559 - 0.618 * (bounce - 0.5)
    };
    // Whichever of the two decides it, about 1% of the way is left at the end.
    let frequency = 7.826_f32.max(4.375 / damping) / lasts.as_secs_f32();
    SpringConfig::new(frequency * frequency, 2. * damping * frequency, 1.)
}

/// Until all that came in or changed is at rest, for the harness and tests.
#[cfg(any(test, feature = "screenshot"))]
pub fn longest() -> Duration {
    let last_card = CARD.come.time() + NEXT_CARD.time() * WAITING_CARDS as u32;
    // A glide ends when it is within a thousandth, not when its time is over.
    let glide = GLIDE.come.time() * 2;
    let plays = [
        PAGE, PANEL, PART, FADE, CARD, GROW, FOLD, RING, HOVER, PRESS,
    ];
    plays
        .into_iter()
        .flat_map(|play| [play.come.time(), play.go.time()])
        .fold(last_card.max(glide), Duration::max)
}

/// Where a moving element is and how opaque.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    offset: Pixels,
    opacity: f32,
    reachable: bool,
}

impl Placed {
    const THERE: Self = Self {
        offset: Pixels::ZERO,
        opacity: 1.,
        reachable: true,
    };

    /// Unless `reachable` the pointer goes through it to what is under it, as
    /// it has to while something closes.
    pub fn reachable(self, reachable: bool) -> Self {
        Self { reachable, ..self }
    }

    /// `element` there. Its neighbors stay where they are, and it may be
    /// positioned as it likes. Style it before.
    pub fn apply<E: Styled + IntoElement>(self, mut element: E) -> Moved {
        if self.opacity < 1. {
            let own = element.style().opacity.unwrap_or(1.);
            element = element.opacity(own * self.opacity);
        }
        Moved {
            child: element.into_any_element(),
            offset: self.offset,
            reachable: self.reachable,
        }
    }
}

/// An element drawn away from where it is laid out.
pub struct Moved {
    child: AnyElement,
    offset: Pixels,
    reachable: bool,
}

/// `child` drawn `offset` below its place.
pub fn lowered(child: AnyElement, offset: Pixels) -> Moved {
    Moved {
        child,
        offset,
        reachable: true,
    }
}

impl Element for Moved {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // The pointer finds nothing of what is laid out in an empty mask. It is
        // painted under the mask around it all the same.
        let mask = (!self.reachable).then(ContentMask::default);
        window.with_element_offset(point(px(0.), self.offset), |window| {
            window.with_content_mask(mask, |window| self.child.prepaint(window, cx));
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.child.paint(window, cx);
    }
}

/// `element` coming in as it mounts; a new `id` plays it again.
pub fn entering<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    play: Play,
) -> impl IntoElement {
    Arrival {
        id: id.into(),
        element: Some(element),
        mounts_at_rest: false,
        here: true,
        play,
    }
}

/// `element` coming in when `here` turns true while it is on screen. Mounted
/// with it already true, it is at rest, and so it is while `here` is false.
pub fn arriving<E: Styled + IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    here: bool,
    play: Play,
) -> impl IntoElement {
    Arrival {
        id: id.into(),
        element: Some(element),
        mounts_at_rest: true,
        here,
        play,
    }
}

struct Arrival<E> {
    id: ElementId,
    element: Option<E>,
    mounts_at_rest: bool,
    here: bool,
    play: Play,
}

/// What an [`Arrival`] remembers between frames.
struct Arrived {
    here: bool,
    clock: Clock,
}

impl<E: Styled + IntoElement + 'static> Element for Arrival<E> {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let lasts = lasts(self.play.come, cx);
        let elapsed = window.with_element_state(id.unwrap(), |state, window| {
            let mut state = state.unwrap_or(Arrived {
                here: self.here && self.mounts_at_rest,
                clock: Clock::Rest,
            });
            if state.here != self.here {
                state.here = self.here;
                state.clock = if self.here {
                    Clock::Pending
                } else {
                    Clock::Rest
                };
            }
            (state.clock.elapsed(lasts, window, cx), state)
        });
        let placed = elapsed.map_or(Placed::THERE, |elapsed| self.play.coming(elapsed, lasts));
        let mut child = placed
            .apply(self.element.take().unwrap())
            .into_any_element();
        (child.request_layout(window, cx), child)
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        child.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        child: &mut AnyElement,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        child.paint(window, cx);
    }
}

/// How far something is there that comes in when `here` turns true while it is
/// on screen, from 0 to 1. Mounted with it already true, it is there, and while
/// `here` is false it is gone. Ask while the elements are laid out.
pub fn arrived(
    id: impl Into<ElementId>,
    here: bool,
    play: Play,
    window: &mut Window,
    cx: &App,
) -> f32 {
    window.with_global_id(id.into(), |id, window| {
        window.with_element_state(id, |shown: Option<Ramp>, window| {
            let mut shown = shown
                .filter(|_| here)
                .unwrap_or_else(|| Ramp::resting(here));
            (shown.toward(here, play, window, cx), shown)
        })
    })
}

/// `element` drawn by `place` at a number that springs to `to`. It mounts at
/// rest, and on its way it may pass `to` by a few hundredths.
pub fn gliding<E: IntoElement + 'static>(
    element: E,
    id: impl Into<ElementId>,
    to: f32,
    place: impl FnOnce(E, f32) -> E + 'static,
) -> impl IntoElement {
    let lasts = GLIDE.come.time();
    let animation = if lasts.is_zero() {
        SpringAnimation::new(spring(Duration::from_secs(1), 0.)).playback(SpringPlayback::Completed)
    } else {
        SpringAnimation::new(spring(lasts, GLIDE.bounce()))
    };
    element.with_spring(id, animation.to(to), place)
}

/// How much the pointer is on something and presses it, from 0 to 1.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Heat {
    pub hover: f32,
    pub press: f32,
}

/// Builds an element from how much the pointer is on it and presses it. The
/// pointer is looked for where the element is laid out: what moves under it has
/// to be inside something that stays.
pub fn lively<E: IntoElement + 'static>(
    id: impl Into<ElementId>,
    build: impl FnOnce(Heat, &mut Window, &mut App) -> E + 'static,
) -> impl IntoElement {
    lively_while(id, true, build)
}

/// [`lively`] for what isn't always to be pressed: unless it is `awake` it
/// leaves the pointer alone, and cools where that was on it.
pub fn lively_while<E: IntoElement + 'static>(
    id: impl Into<ElementId>,
    awake: bool,
    build: impl FnOnce(Heat, &mut Window, &mut App) -> E + 'static,
) -> impl IntoElement {
    Lively {
        id: id.into(),
        awake,
        build: Some(build),
    }
}

struct Lively<F> {
    id: ElementId,
    awake: bool,
    build: Option<F>,
}

/// What a [`Lively`] remembers between frames, and its listeners change.
#[derive(Clone, Copy, Default)]
struct Touch {
    over: bool,
    /// The pointer left the window, which goes on giving its last place.
    outside: bool,
    pressed: bool,
    hover: Ramp,
    press: Ramp,
}

impl<E, F> Element for Lively<F>
where
    E: IntoElement + 'static,
    F: FnOnce(Heat, &mut Window, &mut App) -> E + 'static,
{
    type RequestLayoutState = (AnyElement, Rc<Cell<Touch>>);
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let state = window.with_element_state(id.unwrap(), |state, _| {
            let state: Rc<Cell<Touch>> = state.unwrap_or_default();
            (state.clone(), state)
        });
        let mut touch = state.get();
        let heat = Heat {
            hover: (touch.hover).toward(touch.over && self.awake, HOVER, window, cx),
            press: (touch.press).toward(touch.pressed && self.awake, PRESS, window, cx),
        };
        state.set(touch);
        let build = self.build.take().unwrap();
        let mut child = build(heat, window, cx).into_any_element();
        (child.request_layout(window, cx), (child, state))
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (child, _): &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        child.prepaint(window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (child, state): &mut Self::RequestLayoutState,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        // A finger that was here stays the pointer's place, as it does for
        // gpui's own hover.
        let over = {
            let hitbox = hitbox.clone();
            move |window: &Window| hitbox.is_hovered(window) && !window.last_input_was_touch()
        };
        // A scroll or a new layout moves things under a pointer that rests.
        let awake = self.awake;
        let mut touch = state.get();
        let now_over = over(window) && !touch.outside;
        if touch.over != now_over {
            touch.over = now_over;
            state.set(touch);
            if awake {
                window.request_animation_frame();
            }
        }
        let view = window.current_view();
        let change = {
            let state = state.clone();
            move |change: &dyn Fn(&mut Touch), cx: &mut App| {
                let before = state.get();
                let mut touch = before;
                change(&mut touch);
                state.set(touch);
                if awake && (touch.over, touch.pressed) != (before.over, before.pressed) {
                    cx.notify(view);
                }
            }
        };
        window.on_mouse_event({
            let (change, over) = (change.clone(), over.clone());
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture {
                    let over = over(window);
                    // The button may have come up outside the window.
                    let held = event.pressed_button == Some(MouseButton::Left);
                    change(
                        &|touch| {
                            touch.outside = false;
                            touch.over = over;
                            touch.pressed &= held;
                        },
                        cx,
                    );
                }
            }
        });
        window.on_mouse_event({
            let change = change.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture
                    && event.button == MouseButton::Left
                    && over(window)
                {
                    change(&|touch| touch.pressed = true, cx);
                }
            }
        });
        window.on_mouse_event({
            let change = change.clone();
            move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    change(&|touch| touch.pressed = false, cx);
                }
            }
        });
        window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
            if phase == DispatchPhase::Capture {
                change(&|touch| (touch.over, touch.outside) = (false, true), cx);
            }
        });
        child.paint(window, cx);
    }
}

/// How far a view's own thing is between gone and there. Turned back midway it
/// goes on from where it is, as fast as it was.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ramp {
    on: bool,
    /// Where it last turned, and when. `None` at rest.
    turned: Option<(SpringState, Instant)>,
}

impl Ramp {
    /// At rest there, or gone: for what is on screen from the start.
    pub const fn resting(on: bool) -> Self {
        Self { on, turned: None }
    }

    /// Where it is this frame on its way to there, 1, while `on`, and to gone,
    /// 0, otherwise. With a `play` that bounces it passes 1 before it rests.
    /// Asks for another frame of the current view until it rests.
    pub fn toward(&mut self, on: bool, play: Play, window: &Window, cx: &App) -> f32 {
        self.turn(on, play, cx);
        let share = self.step(play, cx).position;
        if self.moving() {
            window.request_animation_frame();
        }
        share
    }

    /// Whether it still moved when it was last asked.
    pub fn moving(&self) -> bool {
        self.turned.is_some()
    }

    fn turn(&mut self, on: bool, play: Play, cx: &App) {
        if self.on != on {
            let from = self.step(play, cx);
            self.on = on;
            self.turned = Some((from, cx.background_executor().now()));
        }
    }

    fn step(&mut self, play: Play, cx: &App) -> SpringState {
        let target = f32::from(self.on);
        let (beat, bounce) = if self.on {
            (play.come, play.bounce())
        } else {
            (play.go, 0.)
        };
        let lasts = lasts(beat, cx);
        if let Some((from, since)) = self.turned {
            let elapsed = cx.background_executor().now() - since;
            if elapsed < lasts {
                let seconds = elapsed.as_secs_f32();
                let mut at = spring(lasts, bounce).step(from, target, seconds);
                if bounce == 0. {
                    // Turned back, its speed could take it past where it goes.
                    at.position = if self.on {
                        at.position.min(1.)
                    } else {
                        at.position.max(0.)
                    };
                }
                return at;
            }
            self.turned = None;
        }
        SpringState {
            position: target,
            velocity: 0.,
        }
    }
}

/// The clock of a grid's entrance. It starts at the first frame that draws the
/// grid, however long after the change that is.
#[derive(Clone, Copy, Debug, Default)]
pub enum Clock {
    /// Nothing moves.
    #[default]
    Rest,
    /// Starts at the next frame.
    Pending,
    Since(Instant),
}

impl Clock {
    /// Plays the entrance from its start at the next frame.
    pub fn restart(&mut self) {
        *self = Self::Pending;
    }

    /// How far this frame is into something that `lasts` so long, `None` at
    /// rest and once it is over. Asks for another frame of the current view
    /// until then.
    pub fn elapsed(&mut self, lasts: Duration, window: &Window, cx: &App) -> Option<Duration> {
        let now = cx.background_executor().now();
        let since = match *self {
            Self::Rest => return None,
            Self::Pending => now,
            Self::Since(since) => since,
        };
        let elapsed = now - since;
        if elapsed >= lasts || cx.reduce_motion() {
            *self = Self::Rest;
            return None;
        }
        *self = Self::Since(since);
        window.request_animation_frame();
        Some(elapsed)
    }

    /// Where the entrance puts the grid's cards this frame. A card drawn later,
    /// scrolled into view, joins the others rather than starting over.
    pub fn cards(&mut self, window: &Window, cx: &App) -> Cards {
        let last = CARD.come.time() + NEXT_CARD.time() * WAITING_CARDS as u32;
        Cards(self.elapsed(last, window, cx))
    }
}

/// Where a grid's cards are this frame, as [`Clock::cards`] says.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cards(Option<Duration>);

impl Cards {
    /// `card` where it is this frame. Each comes in a little after the one
    /// before, so `index` counts from the first card on screen, 0.
    pub fn place<E: Styled + IntoElement>(self, card: E, index: usize) -> Moved {
        self.placed(index).apply(card)
    }

    fn placed(self, index: usize) -> Placed {
        self.0.map_or(Placed::THERE, |elapsed| {
            let waits = NEXT_CARD.time() * index.min(WAITING_CARDS) as u32;
            CARD.coming(elapsed.saturating_sub(waits), CARD.come.time())
        })
    }
}

/// What came last among the rows of a list, which is to say `T`. It comes from
/// above: a row on a panel paints its slice of that over the row before it, and
/// would cover what comes from below.
pub struct Coming<T>(Option<(T, Play, Ramp, Placed)>);

impl<T> Default for Coming<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Coming<T> {
    /// Brings `new` in from the next frame on. What came before it is in its
    /// place at once.
    pub fn come(&mut self, new: T, play: Play) {
        let play = play.from_above_if(true);
        self.0 = Some((new, play, Ramp::default(), play.at(0.)));
    }

    /// Moves it on, before the rows are drawn, and asks for another frame of the
    /// current view until it is there.
    pub fn frame(&mut self, window: &Window, cx: &App) {
        if let Some((_, play, shown, placed)) = &mut self.0 {
            *placed = play.at(shown.toward(true, *play, window, cx));
            if !shown.moving() {
                self.0 = None;
            }
        }
    }

    /// `element` where it is this frame: on its way if it `is_new`, else in its
    /// place.
    pub fn place<E: Styled + IntoElement>(
        &self,
        element: E,
        is_new: impl FnOnce(&T) -> bool,
    ) -> Moved {
        let coming = self.0.as_ref().filter(|(new, ..)| is_new(new));
        let placed = coming.map_or(Placed::THERE, |&(.., placed)| placed);
        placed.apply(element)
    }
}

/// What is on its way out, kept until it is gone.
pub struct Leaving<T>(Option<(T, Ramp, Play)>);

impl<T> Default for Leaving<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T> Leaving<T> {
    /// Sends `gone` out from where `shown`, which `play` moved, has it, in place
    /// of what still leaves. What no frame has shown yet doesn't leave.
    pub fn leave(&mut self, gone: T, mut shown: Ramp, play: Play, cx: &App) {
        if shown.on {
            // From now on and not from the next frame, which a window in the
            // tray draws much later.
            shown.turn(false, play, cx);
            self.0 = Some((gone, shown, play));
        }
    }

    /// What leaves and where it is this frame. Drops it once it is over, and
    /// asks for another frame of the current view until then.
    pub fn frame(&mut self, window: &Window, cx: &App) -> Option<(&T, Placed)> {
        let (_, shown, play) = self.0.as_mut()?;
        let placed = play.at(shown.toward(false, *play, window, cx));
        if !shown.moving() {
            self.0 = None;
        }
        let (gone, ..) = self.0.as_ref()?;
        Some((gone, placed.reachable(false)))
    }
}

/// The large spinner's `arc`, turning 256° a second.
pub fn turning_slowly(arc: Svg) -> Svg {
    turning(arc, Duration::from_micros(1_406_250))
}

/// The small spinner's `arc`, a turn a second.
pub fn turning_quickly(arc: Svg) -> Svg {
    turning(arc, Duration::from_secs(1))
}

fn turning(arc: Svg, period: Duration) -> Svg {
    arc.with_timed_transformation(TimedTransformation::rotation(
        period,
        Transformation::default(),
    ))
}

/// How far below its place a page starts.
pub const ENTER_OFFSET: Pixels = px(24.);

/// A page's spring for `y`: stiffness 500, damping 25, mass 1.
pub const ENTER_SPRING: Spring = Spring {
    stiffness: 500.,
    damping: 25.,
    mass: 1.,
};

/// A page's fade in: 0.3 s, `[0.25, 0.1, 0.35, 1]`.
pub const ENTER_FADE: Duration = Duration::from_millis(300);
pub const ENTER_FADE_EASE: CubicBezier = CubicBezier(0.25, 0.1, 0.35, 1.);

/// A page's entrance: the spring settles within half a pixel by then.
pub const ENTER: Duration = Duration::from_millis(350);

/// Search's "search further" arrow sliding away: 260px right while fading
/// out, over 0.075s, eased in.
pub const FURTHER_SLIDE: Duration = Duration::from_millis(75);
pub const FURTHER_SLIDE_BY: Pixels = px(260.);

/// CSS's `ease-in`, `ease-out` and `ease-in-out`.
pub const EASE_IN: CubicBezier = CubicBezier(0.42, 0., 1., 1.);
pub const EASE_OUT: CubicBezier = CubicBezier(0., 0., 0.58, 1.);
pub const EASE_IN_OUT: CubicBezier = CubicBezier(0.42, 0., 0.58, 1.);

/// The install page's expand spring, stiffness 320 and damping 32: the
/// details panel grows out of the card that opened the page, and the other
/// panels rise 16px as they fade in, [`HERO_REST_DELAY`] later.
pub const HERO_SPRING: Spring = Spring {
    stiffness: 320.,
    damping: 32.,
    mass: 1.,
};
/// When the expand spring is within half a pixel of rest over the longest
/// way a panel travels.
pub const HERO_EXPAND: Duration = Duration::from_millis(550);
pub const HERO_REST_DELAY: Duration = Duration::from_millis(120);
pub const HERO_REST_OFFSET: Pixels = px(16.);
/// Until the panels that started last are at rest too.
pub const HERO_OPEN: Duration = HERO_REST_DELAY.saturating_add(HERO_EXPAND);
/// Closing: the panel shrinks back into the card over 0.22s, eased in and out,
/// while the other panels fade out over 0.15s; then the page leaves.
pub const HERO_COLLAPSE: Duration = Duration::from_millis(220);
pub const HERO_REST_FADE: Duration = Duration::from_millis(150);

/// Search's filters sidebar folding away or out: its width over 0.28s on
/// `[0.4, 0, 0.2, 1]`, while the panel inside, fixed at its full width and
/// clipped, fades over 0.15s.
pub const SIDEBAR: Duration = Duration::from_millis(280);
pub const SIDEBAR_EASE: CubicBezier = CubicBezier(0.4, 0., 0.2, 1.);
pub const SIDEBAR_FADE: Duration = Duration::from_millis(150);

/// The sidebar's share of its full width and its panel's opacity `elapsed`
/// into `opening` or closing it.
pub fn sidebar(elapsed: Duration, opening: bool) -> (f32, f32) {
    let width = SIDEBAR_EASE.at(elapsed, SIDEBAR);
    let fade = EASE_OUT.at(elapsed, SIDEBAR_FADE);
    if opening {
        (width, fade)
    } else {
        (1. - width, 1. - fade)
    }
}

/// Where a hero transition is: the card-shaped window of the details panel,
/// as the share of the way back to the card still to go (1 at the card, 0
/// at rest), and the other panels' offset and opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeroFrame {
    pub remaining: f32,
    pub rest_offset: Pixels,
    pub rest_opacity: f32,
}

/// `elapsed` into opening, which takes [`HERO_OPEN`].
pub fn hero_open(elapsed: Duration) -> HeroFrame {
    let remaining = if elapsed >= HERO_EXPAND {
        0.
    } else {
        HERO_SPRING.remaining(elapsed)
    };
    let (rest_offset, rest_opacity) = match elapsed.checked_sub(HERO_REST_DELAY) {
        None => (HERO_REST_OFFSET, 0.),
        Some(rest) => {
            let left = HERO_SPRING.remaining(rest);
            (HERO_REST_OFFSET * left, (1. - left).clamp(0., 1.))
        }
    };
    HeroFrame {
        remaining,
        rest_offset,
        rest_opacity,
    }
}

/// `elapsed` into closing; at the card from [`HERO_COLLAPSE`] on.
pub fn hero_close(elapsed: Duration) -> HeroFrame {
    HeroFrame {
        remaining: EASE_IN_OUT.at(elapsed, HERO_COLLAPSE),
        rest_offset: px(0.),
        rest_opacity: 1. - EASE_OUT.at(elapsed, HERO_REST_FADE),
    }
}

/// Grows an install page out of its card: lays `child` out in place, then paints
/// it moved `remaining` of the way to `origin` and clipped to a window of
/// its top-left corner that is `remaining` of the way to `origin`'s size,
/// so the content inside never stretches. The child draws no background of
/// its own; this paints `background` with `radius` corners behind the
/// window.
pub struct Reveal {
    child: AnyElement,
    origin: Bounds<Pixels>,
    remaining: f32,
    background: Rgba,
    radius: Pixels,
}

pub fn reveal(
    child: impl IntoElement,
    origin: Bounds<Pixels>,
    remaining: f32,
    background: Rgba,
    radius: Pixels,
) -> Reveal {
    Reveal {
        child: child.into_any_element(),
        origin,
        remaining,
        background,
        radius,
    }
}

/// The window `rest` shows when `remaining` of the way to `origin`.
pub fn reveal_window(
    rest: Bounds<Pixels>,
    origin: Bounds<Pixels>,
    remaining: f32,
) -> Bounds<Pixels> {
    let shrink = |rest: Pixels, origin: Pixels| rest - (rest - origin).max(px(0.)) * remaining;
    Bounds {
        origin: point(
            rest.origin.x + (origin.origin.x - rest.origin.x) * remaining,
            rest.origin.y + (origin.origin.y - rest.origin.y) * remaining,
        ),
        size: size(
            shrink(rest.size.width, origin.size.width),
            shrink(rest.size.height, origin.size.height),
        ),
    }
}

impl Element for Reveal {
    type RequestLayoutState = ();
    /// The window, in window coordinates.
    type PrepaintState = Bounds<Pixels>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Bounds<Pixels> {
        let shown = reveal_window(bounds, self.origin, self.remaining);
        let offset = shown.origin - bounds.origin;
        window.with_element_offset(offset, |window| {
            window.with_content_mask(Some(ContentMask { bounds: shown }), |window| {
                self.child.prepaint(window, cx)
            })
        });
        shown
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        shown: &mut Bounds<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.paint_quad(fill(*shown, self.background).corner_radii(self.radius));
        window.with_content_mask(Some(ContentMask { bounds: *shown }), |window| {
            self.child.paint(window, cx)
        });
    }
}

/// A CSS `cubic-bezier(x1, y1, x2, y2)` timing function.
#[derive(Clone, Copy, Debug)]
pub struct CubicBezier(pub f32, pub f32, pub f32, pub f32);

impl CubicBezier {
    /// The eased progress at linear progress `x` in `0..=1`.
    pub fn ease(self, x: f32) -> f32 {
        let CubicBezier(x1, y1, x2, y2) = self;
        let x = x.clamp(0., 1.);
        let bezier = |a: f32, b: f32, t: f32| {
            let u = 1. - t;
            3. * u * u * t * a + 3. * u * t * t * b + t * t * t
        };
        // Solve x(t) = x by bisection; x(t) only grows on 0..1.
        let (mut low, mut high) = (0f32, 1f32);
        for _ in 0..24 {
            let mid = (low + high) / 2.;
            if bezier(x1, x2, mid) < x {
                low = mid;
            } else {
                high = mid;
            }
        }
        bezier(y1, y2, (low + high) / 2.)
    }

    /// The eased progress `elapsed` into an animation lasting `duration`.
    pub fn at(self, elapsed: Duration, duration: Duration) -> f32 {
        self.ease(elapsed.as_secs_f32() / duration.as_secs_f32())
    }
}

/// A damped spring from rest.
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
}

impl Spring {
    /// How much of the way from the start to the target is still left
    /// `elapsed` into the motion: 1 at the start, 0 at rest, below 0 while
    /// it overshoots.
    pub fn remaining(self, elapsed: Duration) -> f32 {
        let t = elapsed.as_secs_f32();
        let omega = (self.stiffness / self.mass).sqrt();
        let zeta = self.damping / (2. * (self.stiffness * self.mass).sqrt());
        if zeta < 1. {
            let damped = omega * (1. - zeta * zeta).sqrt();
            (-zeta * omega * t).exp()
                * ((damped * t).cos() + zeta * omega / damped * (damped * t).sin())
        } else {
            (-omega * t).exp() * (1. + omega * t)
        }
    }
}

/// Where an entering page sits and how opaque it is `elapsed` after it
/// mounted.
pub fn enter(elapsed: Duration) -> (Pixels, f32) {
    // Exactly in place at the end, not the spring's last sub-pixel.
    if elapsed >= ENTER {
        return (px(0.), 1.);
    }
    let offset = ENTER_OFFSET * ENTER_SPRING.remaining(elapsed);
    (offset, ENTER_FADE_EASE.at(elapsed, ENTER_FADE))
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::{
        InteractiveElement as _, Modifiers, ParentElement as _, StatefulInteractiveElement as _,
        TestAppContext, VisualTestContext, div, prelude::FluentBuilder as _, svg,
    };

    use super::*;
    use crate::{
        test_app::{View, at_rest, change, frame, stage},
        theme::{Look, tests::in_look},
    };

    const MS: Duration = Duration::from_millis(1);

    fn top(cx: &mut VisualTestContext, name: &'static str) -> f32 {
        cx.debug_bounds(name).expect(name).origin.y.into()
    }

    fn moving(motion: Motion) -> Look {
        Look {
            motion,
            ..Look::QUADRANT
        }
    }

    /// No kind of motion takes any time.
    const STILL: Motion = Motion {
        hover: Duration::ZERO,
        glide: Duration::ZERO,
        enter: Duration::ZERO,
        leave: Duration::ZERO,
        ..Motion::QUADRANT
    };

    /// Runs `check` where nothing may take time: with every time at zero, and
    /// with reduce motion.
    fn without_motion(cx: &mut TestAppContext, check: fn(&mut TestAppContext)) {
        in_look(moving(STILL), || check(cx));
        cx.update(|cx| cx.set_reduce_motion(true));
        check(cx);
    }

    #[test]
    fn the_spring_is_quadrants_and_settles_in_its_time_at_every_bounce() {
        let quadrant = spring(350 * MS, 0.5);
        assert!((quadrant.stiffness - 500.).abs() < 0.5, "{quadrant:?}");
        assert!((quadrant.damping - 25.).abs() < 0.05, "{quadrant:?}");

        let start = SpringState {
            position: 1.,
            velocity: 0.,
        };
        let mut passed = -1.;
        for bounce in 0..=20 {
            let spring = spring(MS * 1000, bounce as f32 / 20.);
            let left = |ms: u32| spring.step(start, 0., ms as f32 / 1000.).position;
            assert!(left(1000).abs() < 0.016, "{bounce}: {}", left(1000));
            let furthest = -(0..1000).map(left).fold(f32::MAX, f32::min);
            assert!(furthest > passed, "more bounce goes further: {bounce}");
            passed = furthest;
        }
        assert!(passed > 0.4 && passed < 0.5, "{passed}");
    }

    #[test]
    fn a_play_comes_from_its_side() {
        let travel = theme::look().motion.travel;
        for (play, from) in [
            (PAGE, travel),
            (PAGE.from_above_if(true), -travel),
            (PANEL, travel * (-2. / 3.)),
            (FADE, px(0.)),
        ] {
            let gone = Placed {
                offset: from,
                opacity: 0.,
                reachable: true,
            };
            let near = |placed: Placed, to: Placed| {
                (placed.offset - to.offset).abs() < px(0.01)
                    && (placed.opacity - to.opacity).abs() < 1e-3
            };
            assert!(near(play.coming(Duration::ZERO, 100 * MS), gone));
            assert_eq!(play.coming(100 * MS, 100 * MS), Placed::THERE);
            assert_eq!((play.at(0.), play.at(1.)), (gone, Placed::THERE));
        }
        // In the bounciest theme there is.
        let start = SpringState::default();
        let spring = spring(MS * 1000, 1.);
        let opacity = |ms: u32| {
            PAGE.at(spring.step(start, 1., ms as f32 / 1000.).position)
                .opacity
        };
        let opaque = (0..1000).find(|ms| opacity(*ms) == 1.).unwrap();
        assert!(opaque > 50, "{opaque}");
        assert!(
            (opaque..1000).all(|ms| opacity(ms) == 1.),
            "a bounce doesn't reach opacity"
        );
    }

    #[gpui::test]
    fn an_entrance_plays_as_it_mounts_and_again_with_a_new_id(cx: &mut TestAppContext) {
        let (view, cx) = stage(cx, 0usize, |id, _, _| {
            entering(div().size_4().debug_selector(|| "it".into()), *id, PAGE).into_any_element()
        });
        for id in 0..2 {
            change(&view, cx, |state| *state = id);
            assert_eq!(top(cx, "it"), 24.);
            assert!(frame(cx, 50 * MS));
            assert!(top(cx, "it") > 0. && top(cx, "it") < 24.);
            at_rest(cx);
            assert_eq!(top(cx, "it"), 0.);
            assert!(!frame(cx, 50 * MS), "nothing asks for frames");
        }
    }

    #[gpui::test]
    fn a_layer_keeps_its_own_place_and_moves_from_there(cx: &mut TestAppContext) {
        let (_, cx) = stage(cx, (), |_, _, _| {
            let layer = div().absolute().top(px(100.)).size_4();
            entering(layer.debug_selector(|| "it".into()), "it", PANEL).into_any_element()
        });
        assert_eq!(top(cx, "it"), 84.);
        at_rest(cx);
        assert_eq!(top(cx, "it"), 100.);
    }

    #[gpui::test]
    fn what_arrives_plays_only_where_its_place_was_empty(cx: &mut TestAppContext) {
        /// Whether the element is drawn, and whether what it waits for is here.
        type State = (bool, bool);
        let (view, cx) = stage(cx, (true, true) as State, |(drawn, here), _, _| {
            let it = div().size_4().debug_selector(|| "it".into());
            div()
                .when(*drawn, |this| this.child(arriving(it, "it", *here, PAGE)))
                .into_any_element()
        });
        assert_eq!(top(cx, "it"), 0., "it was here as it mounted");
        assert!(!frame(cx, MS));

        change(&view, cx, |state| state.1 = false);
        assert_eq!(top(cx, "it"), 0., "what stands for it is at rest");
        assert!(!frame(cx, MS));

        change(&view, cx, |state| state.1 = true);
        assert_eq!(top(cx, "it"), 24.);
        assert!(frame(cx, 50 * MS));
        assert!(top(cx, "it") < 24.);

        // Scrolled away in the middle, it comes back at rest.
        change(&view, cx, |state| state.0 = false);
        change(&view, cx, |state| state.0 = true);
        assert_eq!(top(cx, "it"), 0.);
        frame(cx, MS);
        assert!(!frame(cx, MS));
    }

    /// Where a glide between 0 and 1 is, for each of two side by side.
    type Glides = (Rc<RefCell<[f32; 2]>>, [f32; 2]);

    fn glides(cx: &mut TestAppContext) -> (View<Glides>, &mut VisualTestContext) {
        stage(cx, Glides::default(), |(seen, to), _, _| {
            let cells = to.iter().enumerate().map(|(index, to)| {
                let seen = seen.clone();
                gliding(div(), ("glide", index), *to, move |cell, at| {
                    seen.borrow_mut()[index] = at;
                    cell
                })
            });
            div().children(cells).into_any_element()
        })
    }

    #[gpui::test]
    fn a_glide_mounts_at_rest_and_turns_back_from_where_it_is(cx: &mut TestAppContext) {
        let (view, cx) = glides(cx);
        let at = |cx: &VisualTestContext| view.read_with(cx, |view, _| *view.state.0.borrow());
        assert!(!frame(cx, MS));

        change(&view, cx, |state| state.1[0] = 1.);
        assert_eq!(at(cx), [0., 0.], "it starts from where it was");
        assert!(frame(cx, 60 * MS));
        let [midway, other] = at(cx);
        assert!(midway > 0.2 && midway < 0.9, "{midway}");
        assert_eq!(other, 0., "the one beside it stays");

        change(&view, cx, |state| state.1[0] = 0.);
        assert_eq!(at(cx)[0], midway, "it turns without a jump");
        frame(cx, MS);
        assert!((at(cx)[0] - midway).abs() < 0.05);
        at_rest(cx);
        assert_eq!(at(cx), [0., 0.]);

        // Not drawn for a while: at its end with the next frame.
        change(&view, cx, |state| state.1[0] = 1.);
        assert!(frame(cx, MS * 5000));
        assert_eq!(at(cx), [1., 0.]);
        assert!(!frame(cx, MS));
    }

    #[gpui::test]
    fn a_ramp_turns_back_midway_without_a_jump(cx: &mut TestAppContext) {
        // PANEL bounces, FOLD doesn't.
        type State = (Ramp, bool, Play, Vec<f32>);
        let state: State = (Ramp::default(), false, FOLD, Vec::new());
        let (view, cx) = stage(cx, state, |(ramp, on, play, seen), window, cx| {
            seen.push(ramp.toward(*on, *play, window, cx));
            div().into_any_element()
        });
        let last = |cx: &VisualTestContext| {
            view.read_with(cx, |view, _| (view.state.3.last().copied(), view.state.0))
        };
        assert!(!frame(cx, MS));
        for play in [FOLD, PANEL] {
            change(&view, cx, |state| (state.1, state.2) = (true, play));
            assert_eq!(last(cx).0, Some(0.), "it starts from where it was");
            assert!(last(cx).1.moving());
            assert!(frame(cx, 60 * MS));
            let midway = last(cx).0.unwrap();
            assert!(midway > 0.2 && midway < 0.9, "{midway}");

            change(&view, cx, |state| state.1 = false);
            assert_eq!(last(cx).0, Some(midway), "it turns without a jump");
            frame(cx, MS);
            let after = last(cx).0.unwrap();
            assert!((after - midway).abs() < 0.05, "{midway} to {after}");
            at_rest(cx);
            assert_eq!(last(cx).0, Some(0.));
            assert!(!last(cx).1.moving());
        }

        change(&view, cx, |state| (state.1, state.3) = (true, Vec::new()));
        at_rest(cx);
        let bounced = view.read_with(cx, |view, _| view.state.3.iter().any(|&at| at > 1.));
        assert!(bounced, "a panel passes its place");
        assert_eq!(last(cx).0, Some(1.));

        // Turned back where it is past its place.
        change(&view, cx, |state| state.1 = false);
        at_rest(cx);
        change(&view, cx, |state| state.1 = true);
        while last(cx).0.unwrap() <= 1.05 {
            assert!(frame(cx, MS));
        }
        let past = last(cx).0;
        change(&view, cx, |state| state.1 = false);
        assert_eq!(last(cx).0, past, "it turns without a jump");
        at_rest(cx);
        change(&view, cx, |state| state.1 = true);
        at_rest(cx);

        // Not drawn for a while: at its end with the next frame.
        change(&view, cx, |state| state.1 = false);
        frame(cx, MS * 5000);
        assert_eq!(last(cx).0, Some(0.));
        assert!(!last(cx).1.moving());
        assert!(!frame(cx, MS));

        change(&view, cx, |state| {
            state.0 = Ramp::resting(true);
            state.1 = true;
        });
        assert_eq!(last(cx).0, Some(1.), "there from the start");
        assert!(!frame(cx, MS));
    }

    /// Where two boxes of 40 px side by side draw what a test reads: how warm
    /// each is.
    type Boxes = Rc<RefCell<[Heat; 2]>>;

    fn boxes(cx: &mut TestAppContext) -> (View<Boxes>, &mut VisualTestContext) {
        let (view, cx) = stage(cx, Boxes::default(), |seen, _, _| {
            let boxes = [0, 1].map(|index| {
                let seen = seen.clone();
                lively(("box", index), move |heat, _, _| {
                    seen.borrow_mut()[index] = heat;
                    div().size(px(40.))
                })
            });
            div().flex().children(boxes).into_any_element()
        });
        cx.simulate_mouse_move(point(px(300.), px(300.)), None, Modifiers::default());
        at_rest(cx);
        (view, cx)
    }

    const FIRST: gpui::Point<Pixels> = point(px(10.), px(10.));
    const SECOND: gpui::Point<Pixels> = point(px(50.), px(10.));

    #[gpui::test]
    fn what_is_lively_answers_the_pointer_alone_and_rests(cx: &mut TestAppContext) {
        let (view, cx) = boxes(cx);
        let heat = |cx: &VisualTestContext| view.read_with(cx, |view, _| *view.state.borrow());
        assert_eq!(heat(cx), [Heat::default(); 2]);

        cx.simulate_mouse_move(FIRST, None, Modifiers::default());
        assert!(frame(cx, 30 * MS));
        let [first, second] = heat(cx);
        assert!(first.hover > 0. && first.hover < 1., "{first:?}");
        assert_eq!((first.press, second), (0., Heat::default()));

        // On to the box beside it: the first cools from where it is.
        cx.simulate_mouse_move(SECOND, None, Modifiers::default());
        assert_eq!(heat(cx)[0].hover, first.hover);
        at_rest(cx);
        assert_eq!(heat(cx).map(|heat| heat.hover), [0., 1.]);
        let draws = view.read_with(cx, |view, _| view.draws);
        assert!(!frame(cx, 100 * MS));
        assert_eq!(view.read_with(cx, |view, _| view.draws), draws);

        cx.simulate_mouse_down(SECOND, MouseButton::Left, Modifiers::default());
        at_rest(cx);
        assert_eq!(heat(cx).map(|heat| heat.press), [0., 1.]);
        cx.simulate_mouse_up(SECOND, MouseButton::Left, Modifiers::default());
        at_rest(cx);
        assert_eq!(heat(cx).map(|heat| heat.press), [0., 0.]);

        // The window doesn't hear where the pointer goes once it left.
        cx.simulate_event(MouseExitEvent::default());
        at_rest(cx);
        assert_eq!(heat(cx)[1], Heat::default());
        assert!(!frame(cx, 100 * MS));
        cx.simulate_mouse_move(SECOND, None, Modifiers::default());
        at_rest(cx);
        assert_eq!(heat(cx)[1].hover, 1.);

        // Let go outside the window, which nobody hears of until it returns.
        cx.simulate_mouse_down(SECOND, MouseButton::Left, Modifiers::default());
        cx.simulate_event(MouseExitEvent::default());
        cx.simulate_mouse_move(FIRST, None, Modifiers::default());
        at_rest(cx);
        assert_eq!(heat(cx)[1], Heat::default());
    }

    #[gpui::test]
    fn cards_come_in_one_after_another_and_all_rest(cx: &mut TestAppContext) {
        type State = (Clock, Cards);
        let (view, cx) = stage(cx, State::default(), |(clock, cards), window, cx| {
            *cards = clock.cards(window, cx);
            div().into_any_element()
        });
        let placed = |cx: &VisualTestContext, index| {
            view.read_with(cx, |view, _| view.state.1.placed(index))
        };
        assert_eq!(placed(cx, 0), Placed::THERE);
        assert!(!frame(cx, MS));

        change(&view, cx, |state| state.0.restart());
        assert_eq!(placed(cx, 0).offset, px(24.));
        assert!(frame(cx, 30 * MS));
        assert!(placed(cx, 0).opacity > placed(cx, 1).opacity);
        assert!(placed(cx, 1).opacity > placed(cx, 2).opacity);
        assert_eq!(placed(cx, 2).offset, px(24.), "it still waits");
        assert_eq!(placed(cx, 6), placed(cx, 60), "the rest come together");

        cx.executor().advance_clock(longest() - 30 * MS);
        assert!(frame(cx, Duration::ZERO));
        assert_eq!(placed(cx, 60), Placed::THERE);
        assert!(!frame(cx, MS), "nothing asks for frames");
    }

    #[gpui::test]
    fn what_is_new_comes_in_among_rows_that_stay(cx: &mut TestAppContext) {
        /// What is new, and how many of the two rows are drawn.
        type State = (Coming<&'static str>, usize);
        let (view, cx) = stage(cx, State::default(), |(coming, drawn), window, cx| {
            coming.frame(window, cx);
            let rows = ["old", "new"].into_iter().take(*drawn).map(|name| {
                let row = div().size_4().debug_selector(move || name.into());
                coming.place(row, |new| *new == name)
            });
            div().children(rows).into_any_element()
        });
        assert!(!frame(cx, MS));
        change(&view, cx, |state| {
            state.0.come("new", PAGE);
            state.1 = 1;
        });
        assert!(frame(cx, 40 * MS));
        // Scrolled into view in the middle, it joins its own entrance.
        change(&view, cx, |state| state.1 = 2);
        assert_eq!(top(cx, "old"), 0.);
        assert!(top(cx, "new") < 16. && top(cx, "new") > -8.);
        at_rest(cx);
        assert_eq!((top(cx, "old"), top(cx, "new")), (0., 16.));
        assert!(view.read_with(cx, |view, _| view.state.0.0.is_none()));
        assert!(!frame(cx, MS), "nothing asks for frames");
    }

    #[gpui::test]
    fn what_leaves_goes_from_where_it_is_until_it_is_gone(cx: &mut TestAppContext) {
        #[derive(Default)]
        struct State {
            up: Option<Ramp>,
            leaving: Leaving<&'static str>,
            seen: Option<(&'static str, Placed)>,
        }
        let (view, cx) = stage(cx, State::default(), |state, window, cx| {
            if let Some(up) = &mut state.up {
                let placed = PAGE.at(up.toward(true, PAGE, window, cx));
                state.seen = Some(("up", placed));
            } else {
                let frame = state.leaving.frame(window, cx);
                state.seen = frame.map(|(gone, placed)| (*gone, placed));
            }
            div().into_any_element()
        });
        let seen = |cx: &VisualTestContext| view.read_with(cx, |view, _| view.state.seen);
        let leave = |gone, cx: &mut VisualTestContext| {
            view.update(cx, |view, cx| {
                let up = view.state.up.take().unwrap();
                view.state.leaving.leave(gone, up, PAGE, cx);
                cx.notify();
            });
            cx.run_until_parked();
        };
        assert_eq!(seen(cx), None);

        change(&view, cx, |state| state.up = Some(Ramp::default()));
        at_rest(cx);
        assert_eq!(seen(cx), Some(("up", Placed::THERE)));
        leave("old", cx);
        assert_eq!(seen(cx), Some(("old", Placed::THERE.reachable(false))));
        assert!(frame(cx, 60 * MS));
        let (_, placed) = seen(cx).unwrap();
        assert!(placed.opacity > 0.1 && placed.opacity < 0.9, "{placed:?}");
        assert!(placed.offset > px(4.) && placed.offset < px(20.));
        at_rest(cx);
        assert_eq!(seen(cx), None);
        assert!(view.read_with(cx, |view, _| view.state.leaving.0.is_none()));
        assert!(!frame(cx, MS));

        // Sent away while it still comes in.
        change(&view, cx, |state| state.up = Some(Ramp::default()));
        frame(cx, 50 * MS);
        let (_, midway) = seen(cx).unwrap();
        assert!(midway.opacity > 0.1 && midway.opacity < 0.9, "{midway:?}");
        leave("newer", cx);
        assert_eq!(seen(cx), Some(("newer", midway.reachable(false))));

        // No frame showed the next one, so it isn't in the way of that.
        view.update(cx, |view, cx| {
            let State { leaving, .. } = &mut view.state;
            leaving.leave("unseen", Ramp::default(), PAGE, cx);
        });
        assert!(frame(cx, MS));
        assert!(matches!(seen(cx), Some(("newer", _))));

        // The window drew nothing for a while.
        frame(cx, 5000 * MS);
        assert_eq!(seen(cx), None);
        change(&view, cx, |state| state.up = Some(Ramp::default()));
        at_rest(cx);
        view.update(cx, |view, cx| {
            let up = view.state.up.take().unwrap();
            view.state.leaving.leave("late", up, PAGE, cx);
        });
        cx.executor().advance_clock(5000 * MS);
        change(&view, cx, |_| {});
        assert_eq!(seen(cx), None);
    }

    #[gpui::test]
    fn the_pointer_goes_through_what_is_out_of_reach(cx: &mut TestAppContext) {
        /// Whether the upper box can be reached, and the clicks on each.
        type State = (bool, Rc<Cell<[usize; 2]>>);
        let (view, cx) = stage(cx, State::default(), |(reachable, clicks), _, _| {
            let [lower, upper] = [0, 1].map(|index| {
                let clicks = clicks.clone();
                div()
                    .id(("box", index))
                    .absolute()
                    .size_8()
                    .occlude()
                    .debug_selector(|| "box".into())
                    .on_click(move |_, _, _| {
                        let mut now = clicks.get();
                        now[index] += 1;
                        clicks.set(now);
                    })
            });
            let upper = PAGE.at(1.).reachable(*reachable).apply(upper);
            div().child(lower).child(upper).into_any_element()
        });
        for (reachable, clicks) in [(false, [1, 0]), (true, [1, 1]), (false, [2, 1])] {
            change(&view, cx, |state| state.0 = reachable);
            let place = cx.debug_bounds("box").unwrap().center();
            cx.simulate_click(place, Modifiers::default());
            assert_eq!(view.read_with(cx, |view, _| view.state.1.get()), clicks);
        }
    }

    #[gpui::test]
    fn nothing_moves_without_time_or_with_reduce_motion(cx: &mut TestAppContext) {
        without_motion(cx, |cx| {
            type State = (bool, Ramp, Clock, Leaving<()>, Coming<()>, bool);
            let (view, cx) = stage(cx, State::default(), |state, window, cx| {
                let (on, ramp, clock, leaving, coming, still) = state;
                coming.frame(window, cx);
                let share = ramp.toward(*on, PANEL, window, cx);
                *still = share == f32::from(*on)
                    && clock.cards(window, cx).placed(3) == Placed::THERE
                    && leaving.frame(window, cx).is_none()
                    && coming.0.is_none();
                let it = |name: &'static str| div().size_4().debug_selector(move || name.into());
                div()
                    .child(entering(it("enters"), usize::from(*on), PAGE))
                    .child(arriving(it("arrives"), "arrives", *on, PAGE))
                    .child(gliding(it("glides"), "glides", f32::from(*on), |it, at| {
                        it.ml(px(100. * at))
                    }))
                    .into_any_element()
            });
            assert!(!frame(cx, MS));
            view.update(cx, |view, cx| {
                let (on, _, clock, leaving, coming, _) = &mut view.state;
                *on = true;
                clock.restart();
                leaving.leave((), Ramp::resting(true), PAGE, cx);
                coming.come((), PAGE);
                cx.notify();
            });
            cx.run_until_parked();
            assert!(view.read_with(cx, |view, _| view.state.5));
            // Each 1rem box right under the one before.
            assert_eq!(top(cx, "enters"), 0.);
            assert_eq!(top(cx, "arrives"), 16.);
            let glides = cx.debug_bounds("glides").unwrap();
            assert_eq!(glides.origin.x, px(100.));
            assert!(!frame(cx, MS), "nothing asks for frames");
        });
        without_motion(cx, |cx| {
            let (view, cx) = boxes(cx);
            cx.simulate_mouse_move(FIRST, None, Modifiers::default());
            let heat = view.read_with(cx, |view, _| *view.state.borrow());
            assert_eq!(heat[0].hover, 1.);
            assert!(!frame(cx, MS), "nothing asks for frames");
        });
    }

    #[gpui::test]
    fn a_spinner_turns_without_drawing_the_window(cx: &mut TestAppContext) {
        let (view, cx) = stage(cx, (), |_, _, _| {
            div()
                .child(turning_slowly(svg().size_4()))
                .child(turning_quickly(svg().size_4()))
                .into_any_element()
        });
        let draws = view.read_with(cx, |view, _| view.draws);
        for _ in 0..5 {
            assert!(!frame(cx, 100 * MS));
        }
        assert_eq!(view.read_with(cx, |view, _| view.draws), draws);
    }

    #[gpui::test]
    fn everything_rests_by_the_longest_time(cx: &mut TestAppContext) {
        let slowest = Motion {
            hover: MS * 1000,
            glide: MS * 1000,
            enter: MS * 1000,
            leave: MS * 1000,
            bounce: 1.,
            travel: px(64.),
        };
        let square = Motion {
            bounce: 0.,
            ..Motion::QUADRANT
        };
        for motion in [Motion::QUADRANT, square, slowest] {
            in_look(moving(motion), || {
                let (view, cx) = glides(cx);
                // As far as the rail's marker goes.
                change(&view, cx, |state| state.1 = [1., 5.]);
                frame(cx, longest());
                assert_eq!(
                    view.read_with(cx, |view, _| *view.state.0.borrow()),
                    [1., 5.]
                );
                assert!(!frame(cx, MS), "{motion:?}");
            });
        }
        assert!(longest() < 600 * MS, "{:?}", longest());
    }

    #[test]
    fn the_enter_spring_overshoots_a_little_then_settles() {
        let at = |ms| ENTER_SPRING.remaining(Duration::from_millis(ms));
        assert!((at(0) - 1.).abs() < 1e-6);
        // Underdamped: it passes its place by about an eighth of the way.
        let deepest = (0..400).map(at).fold(f32::MAX, f32::min);
        assert!(deepest < -0.05 && deepest > -0.2, "{deepest}");
        assert!((ENTER_OFFSET * at(ENTER.as_millis() as u64)).abs() < px(0.5));
    }

    #[test]
    fn the_hero_opens_from_the_card_and_closes_into_it() {
        let card = Bounds::new(point(px(400.), px(300.)), size(px(380.), px(167.)));
        let panel = Bounds::new(point(px(120.), px(110.)), size(px(900.), px(420.)));
        let first = hero_open(Duration::ZERO);
        assert_eq!(reveal_window(panel, card, first.remaining), card);
        assert_eq!(
            (first.rest_offset, first.rest_opacity),
            (HERO_REST_OFFSET, 0.)
        );
        // The other panels wait, then rise as they fade in.
        assert_eq!(hero_open(HERO_REST_DELAY).rest_opacity, 0.);
        let later = hero_open(HERO_REST_DELAY + Duration::from_millis(150));
        assert!(later.rest_opacity > 0.5 && later.rest_offset < px(8.));
        // Within half a pixel over the longest way the panel moves.
        let near = hero_open(HERO_EXPAND - Duration::from_millis(1));
        let window = reveal_window(panel, card, near.remaining);
        assert!((window.size.width - panel.size.width).abs() < px(0.5));
        let last = hero_open(HERO_OPEN);
        assert_eq!(last.remaining, 0.);
        assert!(last.rest_opacity > 0.995 && last.rest_offset < px(0.1));

        let start = hero_close(Duration::ZERO);
        assert!(start.remaining.abs() < 1e-3 && start.rest_opacity > 0.999);
        assert!(hero_close(HERO_REST_FADE).rest_opacity.abs() < 1e-3);
        let closed = reveal_window(panel, card, hero_close(HERO_COLLAPSE).remaining);
        assert!((closed.origin.x - card.origin.x).abs() < px(0.01));
        assert!((closed.size.height - card.size.height).abs() < px(0.01));
    }

    #[test]
    fn the_sidebar_folds_its_width_while_its_panel_fades_sooner() {
        let (width, opacity) = sidebar(Duration::ZERO, true);
        assert!(width.abs() < 1e-3 && opacity.abs() < 1e-3);
        let (width, opacity) = sidebar(Duration::ZERO, false);
        assert!(width > 0.999 && opacity > 0.999);
        let (width, opacity) = sidebar(SIDEBAR_FADE, false);
        assert!(width > 0.1 && opacity.abs() < 1e-3, "{width} {opacity}");
        let (width, opacity) = sidebar(SIDEBAR, true);
        assert!(width > 0.999 && opacity > 0.999);
    }
}
