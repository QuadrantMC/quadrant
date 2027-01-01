use gpui::{App, ElementId, SharedString};

use crate::{assets::MdIcon, i18n::t, launcher, social};

/// A top-level page, in rail order.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub enum Route {
    Modpacks,
    CurrentModpack,
    Search,
    InstalledContent,
    Friends,
    QuadrantId,
    Settings,
}

impl Route {
    pub const ALL: &[Route] = &[
        Route::Modpacks,
        Route::CurrentModpack,
        Route::Search,
        Route::InstalledContent,
        Route::Friends,
        Route::QuadrantId,
        Route::Settings,
    ];

    /// The pages there are.
    pub fn offered(cx: &App) -> impl Iterator<Item = Route> {
        let all = Self::ALL.iter().copied();
        all.filter(|route| route.is_offered(cx))
    }

    pub fn is_offered(self, cx: &App) -> bool {
        match self {
            // Only another launcher has one.
            Route::CurrentModpack => !launcher::is_only(cx),
            Route::Friends => social::is_shown(cx),
            _ => true,
        }
    }

    /// The page's name, as the `lastPageName` setting keeps it. It is also
    /// the key of the page's title, but for that of the first page while the
    /// launcher is shown.
    pub fn name(self) -> &'static str {
        match self {
            Route::Modpacks => "apply",
            Route::CurrentModpack => "currentModpack",
            Route::Search => "search",
            Route::InstalledContent => "installedContent",
            Route::Friends => "friends",
            Route::QuadrantId => "account",
            Route::Settings => "settings",
        }
    }

    pub fn from_name(name: &str) -> Option<Route> {
        // A page of its own once, which is part of the first one now.
        if name == "instances" {
            return Some(Route::Modpacks);
        }
        Route::ALL
            .iter()
            .copied()
            .find(|route| route.name() == name)
    }

    /// The page title, in the chosen language.
    pub fn label(self, cx: &App) -> SharedString {
        match self {
            Route::Modpacks if launcher::is_shown(cx) => t("playPage"),
            _ => t(self.name()),
        }
    }

    pub fn icon(self, cx: &App) -> MdIcon {
        match self {
            Route::Modpacks if launcher::is_shown(cx) => MdIcon::SportsEsports,
            Route::Modpacks => MdIcon::Check,
            Route::CurrentModpack => MdIcon::Description,
            Route::Search => MdIcon::Search,
            Route::InstalledContent => MdIcon::Folder,
            Route::Friends => MdIcon::Group,
            Route::QuadrantId => MdIcon::AccountCircle,
            Route::Settings => MdIcon::Settings,
        }
    }

    pub fn id(self) -> ElementId {
        ElementId::Name(format!("route-{self:?}").into())
    }
}

/// Back/forward navigation over pages, like a browser's: opening a page drops
/// whatever was ahead of the current one.
#[derive(Debug)]
pub struct History {
    entries: Vec<Route>,
    cursor: usize,
}

impl History {
    pub fn new(start: Route) -> Self {
        Self {
            entries: vec![start],
            cursor: 0,
        }
    }

    pub fn current(&self) -> Route {
        self.entries[self.cursor]
    }

    /// Opens `route`, returning false when it is already the current page.
    pub fn navigate(&mut self, route: Route) -> bool {
        if route == self.current() {
            return false;
        }
        self.entries.truncate(self.cursor + 1);
        self.entries.push(route);
        self.cursor += 1;
        true
    }

    /// Has `instead` wherever `gone` was, which is no page any more.
    pub fn replace(&mut self, gone: Route, instead: Route) {
        let entries = std::mem::take(&mut self.entries);
        let cursor = self.cursor;
        for (place, route) in entries.into_iter().enumerate() {
            let route = if route == gone { instead } else { route };
            if self.entries.last() != Some(&route) {
                self.entries.push(route);
            }
            if place == cursor {
                self.cursor = self.entries.len() - 1;
            }
        }
    }

    pub fn back(&mut self) -> Option<Route> {
        self.cursor = self.cursor.checked_sub(1)?;
        Some(self.current())
    }

    pub fn forward(&mut self) -> Option<Route> {
        if self.cursor + 1 >= self.entries.len() {
            return None;
        }
        self.cursor += 1;
        Some(self.current())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_names_round_trip_as_the_desktop_app_writes_them() {
        for route in Route::ALL {
            assert_eq!(Route::from_name(route.name()), Some(*route));
        }
        assert_eq!(
            Route::from_name("currentModpack"),
            Some(Route::CurrentModpack)
        );
        assert_eq!(Route::from_name("instances"), Some(Route::Modpacks));
        // A legacy numeric `lastPage` matches no name.
        assert_eq!(Route::from_name("2"), None);
    }

    #[test]
    fn back_and_forward_walk_the_visited_pages() {
        let mut history = History::new(Route::Modpacks);
        assert!(history.navigate(Route::Search));
        assert!(history.navigate(Route::Settings));
        assert_eq!(history.back(), Some(Route::Search));
        assert_eq!(history.back(), Some(Route::Modpacks));
        assert_eq!(history.back(), None);
        assert_eq!(history.current(), Route::Modpacks);
        assert_eq!(history.forward(), Some(Route::Search));
        assert_eq!(history.forward(), Some(Route::Settings));
        assert_eq!(history.forward(), None);
    }

    #[test]
    fn navigating_after_going_back_drops_the_forward_pages() {
        let mut history = History::new(Route::Modpacks);
        history.navigate(Route::Search);
        history.navigate(Route::Settings);
        history.back();
        assert!(history.navigate(Route::QuadrantId));
        assert_eq!(history.forward(), None);
        assert_eq!(history.back(), Some(Route::Search));
    }

    #[test]
    fn reopening_the_current_page_is_not_a_step() {
        let mut history = History::new(Route::Modpacks);
        assert!(!history.navigate(Route::Modpacks));
        assert_eq!(history.back(), None);
    }

    #[gpui::test]
    fn titles_come_from_the_desktop_strings(cx: &mut gpui::TestAppContext) {
        let titles = |cx: &App| Route::ALL.iter().map(|route| route.label(cx)).collect();
        let hidden: Vec<_> = cx.update(|cx| titles(cx));
        assert_eq!(
            hidden,
            [
                "Apply",
                "Current modpack",
                "Search",
                "Resource packs and shaders",
                "Friends",
                "Account",
                "Settings"
            ]
        );
    }
}
