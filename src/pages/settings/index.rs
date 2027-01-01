//! The sections of the Settings page, the index of them at its side, and the
//! search through what they have.

use std::{cell::RefCell, rc::Rc};

use gpui::{
    AnyElement, App, AppContext as _, Bounds, Context, Div, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Point, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, accesskit::Role, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Icon, h_flex,
    input::{Input, InputEvent, InputState},
    scroll::ScrollableElement as _,
    v_flex,
};

use super::SettingsPage;
use crate::{
    assets::MdIcon,
    i18n::t,
    motion::{self, Ramp, SCROLL},
    pages::{
        mod_grid,
        setting_rows::{self, Query, Row},
    },
    prefs::Prefs,
    theme::{self, Colors},
    widgets,
};

/// The window's width in rems from which the index has room.
const WIDE: f32 = 56.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Appearance,
    Mods,
    QuadrantId,
    Launchers,
    Start,
    Assistants,
    System,
    Usage,
}

impl Section {
    /// In the order the page has them in.
    pub const ALL: [Self; 8] = [
        Self::Appearance,
        Self::Mods,
        Self::QuadrantId,
        Self::Launchers,
        Self::Start,
        Self::Assistants,
        Self::System,
        Self::Usage,
    ];

    fn title(self) -> SharedString {
        match self {
            Self::Appearance => t("settingsAppearance"),
            Self::Mods => t("mods"),
            Self::QuadrantId => "Quadrant ID".into(),
            Self::Launchers => t("settingsLaunchers"),
            Self::Start => t("launcherDefaults"),
            Self::Assistants => t("settingsAssistants"),
            Self::System => t("settingsSystem"),
            Self::Usage => t("settingsUsage"),
        }
    }

    fn icon(self) -> MdIcon {
        match self {
            Self::Appearance => MdIcon::WbSunny,
            Self::Mods => MdIcon::Extension,
            Self::QuadrantId => MdIcon::Sync,
            Self::Launchers => MdIcon::Folder,
            Self::Start => MdIcon::SportsEsports,
            Self::Assistants => MdIcon::SmartToy,
            Self::System => MdIcon::Computer,
            Self::Usage => MdIcon::Lock,
        }
    }

    /// What its place in the index is called in the tests.
    fn id(self) -> &'static str {
        match self {
            Self::Appearance => "go-appearance",
            Self::Mods => "go-mods",
            Self::QuadrantId => "go-quadrant-id",
            Self::Launchers => "go-launchers",
            Self::Start => "go-start",
            Self::Assistants => "go-assistants",
            Self::System => "go-system",
            Self::Usage => "go-usage",
        }
    }
}

/// How wide the rows get in rems: further away, a control no longer seems to be
/// its label's.
const ROWS: f32 = 60.;

/// Where the page is, and what is looked for on it.
pub struct Index {
    search: Entity<InputState>,
    scroll: ScrollHandle,
    /// The section gone to last. The last ones can't reach the top, where the
    /// page would tell which it is at. It counts until the page is scrolled or
    /// searched.
    gone_to: RefCell<Option<GoneTo>>,
    /// Where the places in the index were drawn last.
    places: Places,
}

type Places = Rc<RefCell<Vec<Bounds<Pixels>>>>;

struct GoneTo {
    section: Section,
    /// How far the page was last scrolled for it. Anywhere else, the user has
    /// scrolled since.
    at: Pixels,
    /// Where the page set out from, until it is there.
    way: Option<(Pixels, Ramp)>,
}

impl GoneTo {
    fn is_at(&self, at: Pixels) -> bool {
        (at - self.at).abs() < px(1.)
    }
}

impl Index {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let placeholder = t("settingsSearch");
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
        cx.subscribe(&search, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.index.scroll_to(px(0.));
                this.index.gone_to.take();
                cx.notify();
            }
        })
        .detach();
        // It follows a language change.
        cx.observe_global_in::<Prefs>(window, |this, window, cx| {
            this.index.search.update(cx, |search, cx| {
                search.set_placeholder(t("settingsSearch"), window, cx)
            })
        })
        .detach();
        Self {
            search,
            scroll: ScrollHandle::new(),
            gone_to: RefCell::default(),
            places: Places::default(),
        }
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut App) {
        self.search
            .update(cx, |search, cx| search.focus(window, cx));
    }

    #[cfg(all(feature = "screenshot", feature = "launcher"))]
    pub fn preview_search(&self, text: SharedString, window: &mut Window, cx: &mut App) {
        self.search
            .update(cx, |search, cx| search.set_value(text, window, cx));
    }

    pub fn query(&self, cx: &App) -> Query {
        Query::new(&self.search.read(cx).value())
    }

    fn scroll_to(&self, y: Pixels) {
        self.scroll.set_offset(Point { x: px(0.), y });
    }

    /// Sends the page to `section`, from wherever it is.
    fn go_to(&self, section: Section) {
        let at = self.scroll.offset().y;
        self.gone_to.replace(Some(GoneTo {
            section,
            at,
            way: Some((at, Ramp::resting(false))),
        }));
    }

    /// Scrolls the page on toward the section it was sent to: until that is at
    /// the top, or as close to it as the page can be scrolled.
    fn go_on(&self, shown: &[Section], window: &Window, cx: &App) {
        let mut gone_to = self.gone_to.borrow_mut();
        let Some(gone) = gone_to.as_mut() else {
            return;
        };
        let is_followed = gone.is_at(self.scroll.offset().y);
        let Some((from, ramp)) = &mut gone.way else {
            return;
        };
        let place = shown.iter().position(|section| *section == gone.section);
        let bounds = place.and_then(|place| self.scroll.bounds_for_item(place));
        let Some(bounds) = bounds.filter(|_| is_followed) else {
            gone_to.take();
            return;
        };
        let to = self.scroll.bounds().top() - bounds.top();
        let to = to.clamp(-self.scroll.max_offset().y, px(0.));
        let share = ramp.toward(true, SCROLL, window, cx);
        gone.at = *from + (to - *from) * share;
        if !ramp.moving() {
            gone.way = None;
        }
        self.scroll_to(gone.at);
    }

    /// Which of the `shown` sections the page is at.
    pub fn current(&self, shown: &[Section], window: &Window) -> Option<Section> {
        let at = self.scroll.offset().y;
        let mut gone_to = self.gone_to.borrow_mut();
        gone_to.take_if(|gone| !gone.is_at(at) || !shown.contains(&gone.section));
        if let Some(gone) = &*gone_to {
            return Some(gone.section);
        }
        let end = self.scroll.max_offset().y;
        if end > px(0.) && at <= px(1.) - end {
            return shown.last().copied();
        }
        let line = self.scroll.bounds().top() - at + window.rem_size() * 3.;
        let passed = |place: &usize| {
            let bounds = self.scroll.bounds_for_item(*place);
            bounds.is_some_and(|bounds| bounds.top() <= line)
        };
        let place = (0..shown.len()).rev().find(passed).unwrap_or(0);
        shown.get(place).copied()
    }

    /// The page: the index beside the `sections` that have rows, or only the
    /// search over them where that has no room, and `about` at the end.
    pub fn render(
        &self,
        sections: Vec<(Section, Vec<Row>)>,
        about: Row,
        window: &mut Window,
        cx: &mut Context<SettingsPage>,
    ) -> Div {
        let query = self.query(cx);
        let found: Vec<_> = sections
            .into_iter()
            .filter_map(|(section, rows)| {
                let all = query.is_in(&section.title().to_lowercase());
                let rows = rows.into_iter().filter(|row| all || row.is_found(&query));
                let rows: Vec<_> = rows.map(|row| row.element).collect();
                (!rows.is_empty()).then_some((section, rows))
            })
            .collect();
        let shown: Vec<_> = found.iter().map(|(section, _)| *section).collect();
        let is_wide = mod_grid::at_least(window.viewport_size().width, WIDE);
        self.go_on(&shown, window, cx);
        let current = self.current(&shown, window);
        let about = about.is_found(&query).then_some(about.element);
        let nothing = (shown.is_empty() && about.is_none()).then(|| {
            widgets::empty_state(MdIcon::Search, t("settingsNotFound"), "".into())
                .debug_selector(|| "settings-not-found".into())
        });
        let places = is_wide.then(|| self.render_places(&shown, current, cx));
        let side = v_flex()
            .id("settings-index")
            .flex_none()
            .gap_0p5()
            .px_3()
            .pt_4()
            .when(is_wide, |this| {
                this.w(rems(14.5)).h_full().pb_4().overflow_y_scroll()
            })
            .child(self.render_search())
            .children(places);
        let page = div()
            .id("settings-rows")
            .size_full()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .pt_4()
            .pr_7()
            .pl(rems(if is_wide { 0.5 } else { 1.75 }))
            .children(found.into_iter().map(|(section, rows)| card(section, rows)))
            .children(nothing)
            .children(about.map(|about| div().max_w(rems(ROWS)).child(about)));
        div()
            .size_full()
            .flex()
            .when(!is_wide, |this| this.flex_col())
            .child(side)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(page)
                    .vertical_scrollbar(&self.scroll),
            )
    }

    /// A button per section in `shown`. The tile of the `current` one glides to
    /// the next, and at rest lies under no other.
    fn render_places(
        &self,
        shown: &[Section],
        current: Option<Section>,
        cx: &mut Context<SettingsPage>,
    ) -> impl IntoElement + use<> {
        let buttons: Vec<_> = shown
            .iter()
            .map(|section| place_button(*section, current, cx))
            .collect();
        let place = shown.iter().position(|section| Some(*section) == current);
        // A search changes which section has which place, and nothing glides then.
        let sections = shown
            .iter()
            .fold(0_usize, |all, section| all | 1 << *section as usize);
        let places = self.places.clone();
        motion::gliding(
            div().relative(),
            ("places", sections),
            place.unwrap_or(0) as f32,
            move |column, at| draw_places(column, buttons, places, at),
        )
    }

    fn render_search(&self) -> Div {
        let icon = Icon::new(MdIcon::Search)
            .size_4()
            .text_color(theme::palette().text_muted);
        let field = Input::new(&self.search)
            .aria_label(t("settingsSearch"))
            .appearance(false)
            .prefix(icon)
            .cleanable(true)
            .h_9()
            .text_sm()
            .rounded(theme::radius_pill());
        div()
            .debug_selector(|| "settings-search".into())
            .mb_2()
            .child(theme::field(field))
    }
}

/// The `buttons` in `column`, with the current one's tile `at` this place among
/// them. A long name can make one higher than the others, so the tile goes by
/// where they were drawn last.
fn draw_places(column: Div, buttons: Vec<AnyElement>, places: Places, at: f32) -> Div {
    let fill = theme::palette().rail_button_active;
    let tile = || div().rounded(theme::radius(1.25));
    let is_gliding = at.fract() != 0.;
    let riding = is_gliding.then(|| {
        let places = places.borrow();
        // It may pass the first and the last one a little.
        let index = (at.max(0.) as usize).min(places.len().saturating_sub(2));
        let (here, next) = (places.get(index)?, places.get(index + 1)?);
        let share = at - index as f32;
        let between = |here: Pixels, next: Pixels| here + (next - here) * share;
        Some(
            tile()
                .debug_selector(|| "settings-place".into())
                .absolute()
                .left_0()
                .w_full()
                .top(between(here.top(), next.top()) - places[0].top())
                .h(between(here.size.height, next.size.height))
                .bg(fill),
        )
    });
    let buttons = buttons.into_iter().enumerate().map(|(index, button)| {
        let is_open = !is_gliding && at == index as f32;
        tile()
            .flex_none()
            .when(is_open, |this| this.bg(fill))
            .child(button)
    });
    let buttons = v_flex()
        .gap_0p5()
        .on_children_prepainted(move |drawn, _, _| {
            places.replace(drawn);
        })
        .children(buttons);
    column.children(riding.flatten()).child(buttons)
}

fn place_button(
    section: Section,
    current: Option<Section>,
    cx: &mut Context<SettingsPage>,
) -> AnyElement {
    let p = theme::palette();
    let is_current = current == Some(section);
    let colors = match is_current {
        // Its tile is behind it.
        true => Colors::new(p.surface.alpha(0.), p.surface.alpha(0.), p.text),
        false => Colors::new(p.surface.alpha(0.), p.surface, p.text_soft),
    };
    let button = h_flex()
        .id(section.id())
        .debug_selector(move || section.id().into())
        .role(Role::Button)
        .aria_label(section.title())
        .aria_selected(is_current)
        .tab_index(0)
        .focus_visible(|this| this.bg(p.control))
        .flex_none()
        .w_full()
        .min_h_9()
        .px_3()
        .py_1()
        .gap_3()
        .rounded(theme::radius(1.25))
        .cursor_pointer()
        .text_sm()
        .font_weight(gpui::FontWeight::MEDIUM)
        .on_click(cx.listener(move |this, _, _, cx| {
            this.index.go_to(section);
            cx.notify();
        }));
    let icon = Icon::new(section.icon()).size(rems(1.125));
    widgets::glow(button, colors)
        .child(icon.text_color(p.text_muted))
        .child(div().flex_1().min_w_0().child(section.title()))
        .into_any_element()
}

/// The `rows` of `section` on one card, under its name.
fn card(section: Section, rows: Vec<AnyElement>) -> Div {
    let title = widgets::heading(section.title())
        .px_5()
        .pb_2()
        .font_weight(gpui::FontWeight::BOLD);
    let card = theme::card(v_flex().w_full())
        .bg(theme::palette().surface)
        .rounded(theme::radius(1.5))
        .px_5()
        .py_1()
        .child(setting_rows::stack(rows));
    v_flex()
        .w_full()
        .max_w(rems(ROWS))
        .pb_5()
        .child(title)
        .child(card)
}
