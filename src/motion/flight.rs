//! A page that grows out of a card, and turns back into it.
//!
//! The card itself makes the way: while it is out, its place in the list stays
//! empty, and what flies is drawn as large as the page is by then. On the first
//! part of the way back the page turns into the card, which then goes home and
//! ends there as it is drawn at rest. The way out is the same, backwards.
//!
//! The view with the list draws each card through [`standing`], under its
//! [`CardId`]. The view with the page keeps a [`Flight`] while either moves, says
//! with [`Flight::moves`] how far it is, before the list is drawn, and draws the
//! page through [`Flight::page`], over the list.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

use gpui::{
    AnyElement, App, BorderStyle, Bounds, ContentMask, Context, Element, ElementId, EntityId,
    GlobalElementId, InspectorElementId, IntoElement, LayoutId, ParentElement as _, Pixels, Rgba,
    SharedString, Style, Styled as _, Window, div, fill, outline, point, px, size,
};

use crate::theme;

/// The one card of a view that stands for `item`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct CardId {
    view: EntityId,
    item: SharedString,
}

impl CardId {
    /// The card for `item` in the view of `cx`.
    pub fn of<V: 'static>(item: impl Into<SharedString>, cx: &Context<V>) -> Self {
        Self {
            view: cx.entity_id(),
            item: item.into(),
        }
    }
}

thread_local! {
    /// The cards that are out, for as long as their page keeps its [`Flight`].
    static OUT: RefCell<HashMap<CardId, Weak<Way>>> = RefCell::default();
}

/// Where a card is that is out.
struct Way {
    /// How far the page is out of the card, from 0 to 1.
    share: Cell<f32>,
    /// Whether the card takes the pointer: once it is the page that goes.
    homing: Cell<bool>,
    /// Its place in the list and how much of the list shows there, as last
    /// drawn.
    home: Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>>,
    /// Whether the last frame didn't find it. Nobody sees it take over then, and
    /// the page fades away instead.
    lost: Cell<bool>,
    /// Whether this frame found the card on screen.
    seen: Cell<bool>,
    /// Where the page is at rest.
    area: Cell<Bounds<Pixels>>,
}

impl Way {
    /// Where the card and the page both are now.
    fn window(&self) -> Bounds<Pixels> {
        let area = self.area.get();
        let home = self.home.get().map_or(area, |(home, _)| home);
        between(home, area, self.share.get())
    }

    /// How much of the window they show in: at home no more than the list
    /// shows of the card.
    fn mask(&self) -> ContentMask<Pixels> {
        let area = self.area.get();
        let shows = self.home.get().map_or(area, |(_, shows)| shows);
        ContentMask {
            bounds: between(shows, area, self.share.get()),
        }
    }

    /// How opaque the page and the card are. They take turns on one ground:
    /// what the card says is gone before the page says it elsewhere.
    fn opacity(&self) -> (f32, f32) {
        if self.lost.get() {
            return (self.share.get(), 0.);
        }
        let turned = turned(self.share.get());
        ((2. * turned - 1.).max(0.), (1. - 2. * turned).max(0.))
    }

    /// How opaque the ground is that both are on.
    fn ground(&self) -> f32 {
        match self.lost.get() {
            true => self.share.get(),
            // At home it is the card's own.
            false => f32::from(self.share.get() > 0.),
        }
    }

    /// How opaque the edge is that sets them off from the list. Neither has it
    /// at rest.
    fn edge(&self) -> f32 {
        let share = self.share.get();
        (4. * share * (1. - share)).clamp(0., 1.)
    }

    fn radius(&self) -> Pixels {
        theme::radius_card().to_pixels(theme::rem()) * (1. - turned(self.share.get()))
    }
}

/// The way the page takes to turn into its card, or that one into it, as shares
/// of the whole way.
const TURNS: (f32, f32) = (0.4, 0.9);

/// How much of a page a card is that is `share` of its way out, from 0 to 1.
fn turned(share: f32) -> f32 {
    let (from, to) = TURNS;
    let at = ((share - from) / (to - from)).clamp(0., 1.);
    at * at * (3. - 2. * at)
}

/// How opaque what lies under a page is that is `share` of its way out of its
/// card. It is gone before the page says anything: in a theme that shows what is
/// behind the window, nothing else keeps the two apart.
pub fn beneath(share: f32) -> f32 {
    let (from, to) = TURNS;
    (1. - 2. * share / (from + to)).clamp(0., 1.)
}

/// The bounds `share` of the way from `home` to `area`.
fn between(home: Bounds<Pixels>, area: Bounds<Pixels>, share: f32) -> Bounds<Pixels> {
    let at = |home: Pixels, area: Pixels| home + (area - home) * share;
    Bounds {
        origin: point(
            at(home.origin.x, area.origin.x),
            at(home.origin.y, area.origin.y),
        ),
        size: size(
            at(home.size.width, area.size.width),
            at(home.size.height, area.size.height),
        ),
    }
}

/// A page on its way out of the card it was opened from, or back into it.
pub struct Flight {
    card: CardId,
    way: Rc<Way>,
}

impl Flight {
    pub fn out_of(card: CardId) -> Self {
        let way = Rc::new(Way {
            share: Cell::new(0.),
            homing: Cell::new(false),
            home: Cell::default(),
            lost: Cell::new(false),
            seen: Cell::new(true),
            area: Cell::default(),
        });
        OUT.with_borrow_mut(|out| {
            out.retain(|_, way| way.strong_count() > 0);
            out.insert(card.clone(), Rc::downgrade(&way));
        });
        Self { card, way }
    }

    pub fn card(&self) -> &CardId {
        &self.card
    }

    /// Puts both where they are this frame: `share` of the way out, as a
    /// [`super::Ramp`] says that plays [`super::GROW`], and `homing` or not.
    pub fn moves(&self, share: f32, homing: bool) {
        self.way.share.set(share.clamp(0., 1.));
        self.way.homing.set(homing);
        self.way.lost.set(!self.way.seen.replace(false));
    }

    /// `page`, which fills the box it is put in, as far as it is out.
    pub fn page(&self, page: impl IntoElement) -> impl IntoElement {
        let (opacity, _) = self.way.opacity();
        let page = div().size_full().opacity(opacity).child(page);
        OutOfCard {
            page: page.into_any_element(),
            way: self.way.clone(),
        }
    }
}

struct OutOfCard {
    page: AnyElement,
    way: Rc<Way>,
}

impl Element for OutOfCard {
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
        (self.page.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        area: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.way.area.set(area);
        let shown = self.way.window();
        window.with_element_offset(shown.origin - area.origin, |window| {
            window.with_content_mask(Some(ContentMask { bounds: shown }), |window| {
                self.page.prepaint(window, cx)
            })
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
        if self.way.ground() == 0. {
            return;
        }
        let (page, _) = self.way.opacity();
        let shown = self.way.window();
        let turned = turned(self.way.share.get());
        let p = theme::palette();
        let mut ground = theme::mix(p.card, theme::page_cover().unwrap_or(CLEAR), turned);
        ground.a *= self.way.ground();
        let radius = self.way.radius();
        window.with_content_mask(Some(self.way.mask()), |window| {
            window.paint_quad(fill(shown, ground).corner_radii(radius));
            if page > 0. {
                window.with_content_mask(Some(ContentMask { bounds: shown }), |window| {
                    self.page.paint(window, cx)
                });
            }
        });
    }
}

const CLEAR: Rgba = Rgba {
    r: 0.,
    g: 0.,
    b: 0.,
    a: 0.,
};

/// `placed`, the card `id` in its place in the list. While it is out, `flying`
/// draws it again, stretched to where it is, and only that one is seen.
/// `drawn` hears of a card that is on screen, out or not.
pub fn standing(
    id: &CardId,
    placed: impl IntoElement,
    flying: impl FnOnce() -> AnyElement,
    drawn: impl FnOnce() + 'static,
) -> impl IntoElement {
    let way = OUT.with_borrow(|out| out.get(id).and_then(Weak::upgrade));
    Standing {
        placed: placed.into_any_element(),
        flying: way.map(|way| (flying(), way)),
        drawn: Some(drawn),
    }
}

/// A card that is out, over everything else.
struct Flying {
    card: AnyElement,
    way: Rc<Way>,
}

impl Element for Flying {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    /// Takes no room: how large the card is isn't known before the prepaint.
    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (window.request_layout(Style::default(), [], cx), ())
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
        let shown = self.way.window();
        // The pointer finds nothing of what is laid out in an empty mask.
        let mask = match self.way.homing.get() {
            true => self.way.mask(),
            false => ContentMask::default(),
        };
        window.with_content_mask(Some(mask), |window| {
            let room = shown.size.map(Into::into);
            self.card.prepaint_as_root(shown.origin, room, window, cx);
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
        let p = theme::palette();
        // Most themes' cards have none, and not all stand out from the page.
        let mut edge = if p.card_border.a > 0. {
            p.card_border
        } else {
            p.control
        };
        edge.a *= self.way.edge();
        let edge = outline(self.way.window(), edge, BorderStyle::default())
            .corner_radii(self.way.radius());
        window.with_content_mask(Some(self.way.mask()), |window| {
            self.card.paint(window, cx);
            window.paint_quad(edge);
        });
    }
}

struct Standing<F> {
    placed: AnyElement,
    flying: Option<(AnyElement, Rc<Way>)>,
    drawn: Option<F>,
}

impl<F: FnOnce() + 'static> Element for Standing<F> {
    type RequestLayoutState = ();
    /// Whether the card is in its place.
    type PrepaintState = bool;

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
        (self.placed.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        home: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> bool {
        let shows = window.content_mask().bounds;
        let on_screen = shows.intersects(&home);
        if let Some(drawn) = self.drawn.take().filter(|_| on_screen) {
            drawn();
        }
        let Some((flying, way)) = self.flying.take() else {
            self.placed.prepaint(window, cx);
            return true;
        };
        if !on_screen {
            return false;
        }
        way.home.set(Some((home, shows)));
        way.seen.set(true);
        // Drawn after all else, so once the page says where it is, and over it.
        let (_, opacity) = way.opacity();
        // A grid stretches what is in it both ways.
        let card = div()
            .grid()
            .grid_cols(1)
            .grid_rows(1)
            .size_full()
            .opacity(opacity)
            .child(flying);
        let mut flying = Flying {
            card: card.into_any_element(),
            way,
        }
        .into_any_element();
        flying.layout_as_root(size(px(0.), px(0.)).map(Into::into), window, cx);
        window.defer_draw(flying, point(px(0.), px(0.)), 0, None);
        false
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        stands: &mut bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        if *stands {
            self.placed.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_starts_as_the_card_and_ends_as_the_page() {
        let home = Bounds::new(point(px(400.), px(300.)), size(px(380.), px(187.)));
        let area = Bounds::new(point(px(60.), px(70.)), size(px(900.), px(120.)));
        let way = Way {
            share: Cell::new(0.),
            homing: Cell::new(false),
            home: Cell::new(Some((home, home))),
            lost: Cell::new(false),
            seen: Cell::new(true),
            area: Cell::new(area),
        };
        assert_eq!((way.window(), way.opacity()), (home, (0., 1.)));
        way.share.set(1.);
        assert_eq!((way.window(), way.opacity()), (area, (1., 0.)));
        for step in 0..=100 {
            way.share.set(step as f32 / 100.);
            let (page, card) = way.opacity();
            assert_eq!(page * card, 0., "only one is read at {step}%");
            let beneath = beneath(way.share.get());
            assert!(page * beneath < 1e-3, "two pages show at {step}%");
            assert!(
                way.ground().max(card) == 1.,
                "nothing shows through at {step}%"
            );
        }
        way.lost.set(true);
        way.share.set(0.);
        assert_eq!(way.opacity(), (0., 0.), "it fades away without its card");
    }
}
