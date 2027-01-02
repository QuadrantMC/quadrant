//! The main window: the page rail (`rail`), the title bar with its `title`, and the
//! open page, which comes in from below or, up the rail, from above.

use std::collections::HashMap;

use anyhow::Result;
use futures::{StreamExt as _, channel::mpsc::UnboundedReceiver};
use gpui::{
    AnyElement, AnyView, App, AppContext as _, AsyncApp, Context, DragMoveEvent, Entity,
    ExternalPaths, InteractiveElement as _, IntoElement, KeyBinding, MouseButton,
    NavigationDirection, ParentElement as _, Render, Styled as _, Task, Window, WindowHandle,
    WindowOptions, actions, div, px, size,
};
use gpui_component::{Root, WindowExt as _, h_flex, v_flex};
#[cfg(feature = "launcher")]
use quadrant_core::links::ModLink;
use quadrant_core::{links::Link, settings};
use quadrant_host::{QuadrantHost, single_instance::Message};

use crate::{
    backend::Backend,
    deep_link,
    i18n::t,
    motion::{self, PAGE, Ride},
    notifications::panel::NotificationsPanel,
    oobe,
    pages::{
        ChooseModpack, Page, SearchPage, Target,
        add_files::{self, AddFiles},
        search::logic::ContentType,
    },
    prefs::{self, Prefs},
    route::{History, Route},
    sign_in,
    snackbar::{self, Snackbar, SnackbarKind},
    social, theme, tray,
};
#[cfg(feature = "launcher")]
use crate::{log_window::LogWindow, pages::EntryTab, play_together};

pub mod frame;
mod rail;
mod title;

use frame::{Frame, clickable, zoom_wheel};
use title::Title;

/// The page last picked in the rail, for a window to open on; Apply when
/// nothing readable is saved.
pub fn last_page(host: &QuadrantHost) -> Route {
    host.setting(&settings::LAST_PAGE_NAME)
        .ok()
        .flatten()
        .and_then(|name| Route::from_name(&name))
        .unwrap_or(Route::Modpacks)
}

/// Saves `route` as the page to open next time, as the rail does.
fn remember_page(route: Route, cx: &App) {
    Backend::global(cx).save(cx, "save the last page", move |values| {
        settings::LAST_PAGE_NAME.write(values, Some(route.name().to_string()))
    });
}

/// The main window as the user gets it.
pub fn window_options(cx: &App) -> WindowOptions {
    let (wanted, least) = (size(px(1150.), px(720.)), size(px(800.), px(500.)));
    frame::window_options(crate::PRODUCT_NAME.into(), wanted, least, cx)
}

/// Opens a window with the app in it, on the `start` page.
pub fn open_window(
    options: WindowOptions,
    start: Route,
    cx: &mut App,
) -> Task<Result<WindowHandle<Root>>> {
    cx.open_window(options, move |window, cx| {
        let view = cx.new(|cx| QuadrantApp::new(start, window, cx));
        frame::root(view, window, cx)
    })
}

/// The app in `window`.
pub fn in_window(window: &Window, cx: &App) -> Option<Entity<QuadrantApp>> {
    let root = window.root::<Root>()??;
    root.read(cx).view().clone().downcast::<QuadrantApp>().ok()
}

/// Opens Search for content of this kind that goes into `modpack`.
pub fn add_to(modpack: String, content: ContentType, window: &mut Window, cx: &mut App) {
    on_search(window, cx, move |page, window, cx| {
        page.search_into(modpack, content, window, cx);
    });
}

/// Opens the favorites in Search, to choose some for `modpack`.
pub fn add_favorites_to(modpack: String, window: &mut Window, cx: &mut App) {
    on_search(window, cx, move |page, _, cx| {
        page.favorites_into(modpack, cx)
    });
}

/// Opens `route`, once what is under way with the window is done.
pub fn go_to(route: Route, window: &mut Window, cx: &mut App) {
    in_app(window, cx, move |app, window, cx| {
        app.navigate(route, window, cx)
    });
}

/// Does something with the app in `window`, once what is under way there is
/// done. For a window of something else, the main one comes to the front.
fn in_app(
    window: &mut Window,
    cx: &mut App,
    act: impl FnOnce(&mut QuadrantApp, &mut Window, &mut Context<QuadrantApp>) + 'static,
) {
    window.defer(cx, |window, cx| {
        if let Some(app) = in_window(window, cx) {
            return app.update(cx, |app, cx| act(app, window, cx));
        }
        let main = main_window(cx);
        cx.spawn(async move |cx: &mut AsyncApp| {
            let Some(main) = tray::bring_forward(main, cx).await else {
                return;
            };
            cx.update(|cx| {
                let _ = main.update(cx, |root, window, cx| {
                    if let Ok(app) = root.view().clone().downcast::<QuadrantApp>() {
                        app.update(cx, |app, cx| act(app, window, cx));
                    }
                });
            });
        })
        .detach();
    });
}

/// The window with the app in it, if it is open and not being updated.
fn main_window(cx: &App) -> Option<WindowHandle<Root>> {
    let windows = cx.windows().into_iter();
    windows
        .filter_map(|window| window.downcast::<Root>())
        .find(|window| {
            let root = window.read(cx);
            root.is_ok_and(|root| root.view().clone().downcast::<QuadrantApp>().is_ok())
        })
}

/// Opens Search for content of this kind.
pub fn search_for(content: ContentType, window: &mut Window, cx: &mut App) {
    on_search(window, cx, move |page, window, cx| {
        page.select_content(content, window, cx);
    });
}

/// Opens a tab of the page of the entry that the instance is in, wherever the
/// user is.
#[cfg(feature = "launcher")]
pub fn show_instance(id: String, tab: EntryTab, cx: &mut App) {
    in_every_window(cx, move |app, window, cx| {
        app.open_instance(id.clone(), tab, window, cx)
    });
}

/// [`show_instance`] for a press in `window`, which the user looks at.
#[cfg(feature = "launcher")]
pub fn go_to_instance(id: String, tab: EntryTab, window: &mut Window, cx: &mut App) {
    in_app(window, cx, move |app, window, cx| {
        app.open_instance(id, tab, window, cx)
    });
}

/// Opens the modpack's page, once the modpacks are read again, wherever the
/// user is.
pub fn show_modpack(name: String, cx: &mut App) {
    in_every_window(cx, move |app, window, cx| {
        app.follow(vec![Link::LocalModpack(name.clone())], window, cx);
    });
}

/// [`show_modpack`] for a press in `window`, which the user looks at.
pub fn go_to_modpack(name: String, window: &mut Window, cx: &mut App) {
    in_app(window, cx, move |app, window, cx| {
        app.follow(vec![Link::LocalModpack(name)], window, cx);
    });
}

fn in_every_window(
    cx: &mut App,
    act: impl Fn(&mut QuadrantApp, &mut Window, &mut Context<QuadrantApp>) + 'static,
) {
    cx.defer(move |cx| {
        for window in cx.windows() {
            let Some(window) = window.downcast::<Root>() else {
                continue;
            };
            let _ = window.update(cx, |root, window, cx| {
                if let Ok(app) = root.view().clone().downcast::<QuadrantApp>() {
                    app.update(cx, |app, cx| act(app, window, cx));
                }
            });
        }
    });
}

/// Searches for the mod `name`, to install it into the modpack `pack`.
#[cfg(feature = "launcher")]
pub fn find_mod(name: String, pack: String, window: &mut Window, cx: &mut App) {
    on_search(window, cx, |page, window, cx| {
        page.find_for(pack, name, window, cx);
    });
}

/// Opens the install page of the mod `link` names, for the modpack `pack`.
#[cfg(feature = "launcher")]
pub fn open_mod(link: ModLink, pack: String, window: &mut Window, cx: &mut App) {
    on_search(window, cx, |page, window, cx| {
        page.open_link_for(pack, link, window, cx);
    });
}

/// Opens the Search page, once what is under way with the window is done, and
/// does `then` with it.
fn on_search(
    window: &mut Window,
    cx: &mut App,
    then: impl FnOnce(&mut SearchPage, &mut Window, &mut Context<SearchPage>) + 'static,
) {
    in_app(window, cx, |app, window, cx| {
        app.navigate(Route::Search, window, cx);
        if let Page::Search(page) = app.page(Route::Search, window, cx) {
            page.update(cx, |page, cx| then(page, window, cx));
        }
    });
}

/// Does what each message `inbox` brings asks for, from this launch, a later
/// one or the platform, after bringing the main window back. `window` is the
/// window `main` opened.
pub fn follow_messages(
    mut inbox: UnboundedReceiver<Message>,
    window: Option<WindowHandle<Root>>,
    cx: &mut App,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(message) = inbox.next().await {
            #[cfg(feature = "updater")]
            cx.update(crate::updater::user_is_busy);
            let urls = match message {
                Message::Links(urls) => urls,
                Message::Play { play, modpack } => {
                    log::info!("Playing {play:?} for a shortcut");
                    if let Some(window) = tray::reveal(window, cx).await {
                        cx.update(|cx| {
                            let _ = window.update(cx, |_, window, cx| {
                                play_for_shortcut(play, modpack, window, cx)
                            });
                        });
                    }
                    continue;
                }
            };
            let shown: Vec<_> = urls.iter().map(|url| deep_link::redacted(url)).collect();
            log::info!("Opening {shown:?}");
            let Some(window) = tray::reveal(window, cx).await else {
                continue;
            };
            let links = deep_link::plan(&urls);
            cx.update(|cx| {
                let _ = window.update(cx, |root, window, cx| {
                    if let Ok(app) = root.view().clone().downcast::<QuadrantApp>() {
                        app.update(cx, |app, cx| app.follow(links, window, cx));
                    }
                });
            });
        }
    })
    .detach();
}

/// While the launcher isn't shown, a shortcut only opens the app.
fn play_for_shortcut(id: String, modpack: Option<String>, window: &mut Window, cx: &mut App) {
    #[cfg(feature = "launcher")]
    if !sign_in::asks_first(window, cx) && crate::launcher::is_shown(cx) {
        match modpack {
            Some(pack) => crate::instances::play::play_kept(pack, id, window, cx),
            None => crate::instances::play::play(id, false, window, cx),
        }
    }
    #[cfg(not(feature = "launcher"))]
    let _ = (id, modpack, window, cx);
}

actions!(
    quadrant,
    [ZoomIn, ZoomOut, ResetZoom, FocusSearch, PickFiles]
);

/// Binds the zoom shortcuts: Ctrl (or Cmd) with `+`, `-` and `0`, plus
/// `Ctrl/Cmd+F` to focus the active modpack search box and `Ctrl/Cmd+O` to pick
/// files to add. Ctrl with the wheel is [`zoom_wheel`].
pub fn bind_zoom_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("ctrl-=", ZoomIn, None),
        KeyBinding::new("ctrl-+", ZoomIn, None),
        KeyBinding::new("ctrl--", ZoomOut, None),
        KeyBinding::new("ctrl-_", ZoomOut, None),
        KeyBinding::new("ctrl-0", ResetZoom, None),
        KeyBinding::new("ctrl-f", FocusSearch, None),
        KeyBinding::new("ctrl-o", PickFiles, None),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-_", ZoomOut, None),
        KeyBinding::new("cmd-0", ResetZoom, None),
        KeyBinding::new("cmd-f", FocusSearch, None),
        KeyBinding::new("cmd-o", PickFiles, None),
    ]);
    cx.on_action(|_: &ZoomIn, cx| Prefs::zoom(1, cx));
    cx.on_action(|_: &ZoomOut, cx| Prefs::zoom(-1, cx));
    cx.on_action(|_: &ResetZoom, cx| Prefs::set_ui_scale(prefs::DEFAULT_UI_SCALE.into(), cx));
    cx.on_action(|_: &FocusSearch, cx| {
        in_active_window(cx, QuadrantApp::focus_search);
        #[cfg(feature = "launcher")]
        in_active_window(cx, LogWindow::focus_search);
    });
    cx.on_action(|_: &PickFiles, cx| in_active_window(cx, QuadrantApp::pick_files));
    #[cfg(feature = "launcher")]
    crate::log_window::bind_keys(cx);
}

/// Does what a key asks of the window it was pressed in, if that shows a `V`.
pub fn in_active_window<V: Render>(
    cx: &mut App,
    act: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    // The window is being updated while it dispatches the key.
    cx.defer(|cx| {
        if let Some(window) = cx.active_window() {
            let _ = window.update(cx, |root, window, cx| {
                if let Ok(root) = root.downcast::<Root>()
                    && let Ok(view) = root.read(cx).view().clone().downcast::<V>()
                {
                    view.update(cx, |view, cx| act(view, window, cx));
                }
            });
        }
    });
}

/// The window's content: the page rail, the title bar and the open page.
pub struct QuadrantApp {
    history: History,
    /// Pages built so far. A page is built on first visit and kept, so its
    /// state survives navigating away and back.
    pages: HashMap<Route, Page>,
    frame: Frame,
    snackbar: Entity<Snackbar>,
    add_files: Entity<AddFiles>,
    notifications: Entity<NotificationsPanel>,
    /// Counts page changes, so that each page plays its entrance afresh.
    entrances: usize,
    /// Whether the open page is further up the rail than the one before it, and
    /// so comes from above.
    from_above: bool,
    /// The tile of the open page in the rail.
    rail: Ride,
    title: Title,
}

impl QuadrantApp {
    pub fn new(start: Route, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // The first page has another name and icon while it is shown, and the
        // current modpack has no page while it is the only launcher.
        #[cfg(feature = "launcher")]
        crate::launcher::observe_in(window, cx, |this, window, cx| {
            this.leave_what_is_gone(window, cx);
            oobe::look(window, cx);
            cx.notify();
        });
        social::observe_in(window, cx, |this, window, cx| {
            this.leave_what_is_gone(window, cx);
            oobe::hide_gone(cx);
            oobe::look(window, cx);
            cx.notify();
        });
        oobe::observe_in(window, cx);
        snackbar::speak_in_main(window, cx);
        let start = match start.is_offered(cx) {
            true => start,
            false => Route::Modpacks,
        };
        #[cfg(feature = "updater")]
        if let Some(updater) = crate::updater::Updater::global(cx) {
            cx.observe(&updater, |_, _, cx| cx.notify()).detach();
        }
        Self {
            history: History::new(start),
            pages: HashMap::new(),
            frame: Frame::new(cx),
            snackbar: snackbar::view(cx),
            add_files: add_files::view(cx),
            notifications: cx.new(NotificationsPanel::new),
            entrances: 0,
            from_above: false,
            rail: Ride::default(),
            title: Title::new((start, false)),
        }
    }

    pub fn navigate(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) {
        let left = self.history.current();
        if self.history.navigate(route) {
            self.entered(left, window, cx);
        }
    }

    /// Has the page of `route` as it first opens. One with work under way that
    /// would end with it is kept, and only closes the content of its own.
    fn start_over(&mut self, route: Route, cx: &mut Context<Self>) {
        let Some(page) = self.pages.get(&route).cloned() else {
            return;
        };
        if page.is_working(cx) {
            while page.back(cx) {}
        } else {
            self.pages.remove(&route);
        }
        cx.notify();
    }

    fn leave_what_is_gone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let left = self.history.current();
        for gone in Route::ALL.iter().filter(|route| !route.is_offered(cx)) {
            self.history.replace(*gone, Route::Modpacks);
        }
        if self.history.current() != left {
            self.entered(left, window, cx);
        }
    }

    #[cfg(feature = "launcher")]
    fn open_instance(
        &mut self,
        id: String,
        tab: EntryTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.navigate(Route::Modpacks, window, cx);
        if let Page::Modpacks(page) = self.page(Route::Modpacks, window, cx) {
            page.update(cx, |page, cx| page.open_instance(id, tab, window, cx));
        }
    }

    /// Focuses the open page's search box, when it has one.
    fn focus_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page) = self.pages.get(&self.history.current()).cloned() {
            page.focus_search(window, cx);
        }
    }

    /// What files are for that are added now.
    fn target(&self, cx: &mut App) -> Option<Target> {
        let page = self.pages.get(&self.history.current()).cloned();
        page.and_then(|page| page.target(cx))
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.has_active_dialog(cx) {
            add_files::choose(self.target(cx), window, cx);
        }
    }

    /// Carries out what links ask: a mod's install page on Search, a share
    /// code's import or a local modpack's mods on Apply, the end of a Quadrant ID sign-in.
    fn follow(&mut self, links: Vec<Link>, window: &mut Window, cx: &mut Context<Self>) {
        for link in links {
            log::info!("Following a link to {}", deep_link::describe(&link));
            match link {
                Link::Foreign => {}
                #[cfg(feature = "launcher")]
                Link::Play(code) if social::can_play_together(cx) => {
                    play_together::guest::follow_link(code, window, cx)
                }
                Link::Play(_) => {}
                Link::Unsupported => {
                    snackbar::show(cx, SnackbarKind::Error, t("unsupportedDownload"))
                }
                Link::Mod(link) => {
                    self.navigate(Route::Search, window, cx);
                    if let Page::Search(page) = self.page(Route::Search, window, cx) {
                        page.update(cx, |page, cx| page.open_link(link, window, cx));
                    }
                }
                Link::SharedModpack(code) => {
                    self.navigate(Route::Modpacks, window, cx);
                    if let Page::Modpacks(page) = self.page(Route::Modpacks, window, cx) {
                        page.update(cx, |page, cx| page.import_share(code, cx));
                    }
                }
                Link::LocalModpack(name) => {
                    self.navigate(Route::Modpacks, window, cx);
                    if let Page::Modpacks(page) = self.page(Route::Modpacks, window, cx) {
                        page.update(cx, |page, cx| page.open_named(name, window, cx));
                    }
                }
                Link::SignIn(link) => {
                    let task = Backend::global(cx).run(cx, |host| async move {
                        Ok(host.finish_sign_in(link).await)
                    });
                    cx.spawn(async move |_, cx| {
                        let Err(error) = task.await.unwrap_or_else(|error| Err(error.into()))
                        else {
                            return;
                        };
                        match sign_in::describe(error) {
                            Some(reason) => {
                                cx.update(|cx| snackbar::show(cx, SnackbarKind::Error, reason))
                            }
                            None => log::warn!("Ignored a link that answers no sign-in here"),
                        }
                    })
                    .detach();
                }
            }
        }
    }

    fn step(
        &mut self,
        direction: NavigationDirection,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if direction == NavigationDirection::Back
            && let Some(page) = self.pages.get(&self.history.current()).cloned()
            && page.back(cx)
        {
            cx.notify();
            return;
        }
        let left = self.history.current();
        let moved = match direction {
            NavigationDirection::Back => self.history.back(),
            NavigationDirection::Forward => self.history.forward(),
        };
        if moved.is_some() {
            self.entered(left, window, cx);
        }
    }

    /// Another page is open in place of `left`: it plays its entrance and,
    /// if it was open before, re-reads its host data.
    fn entered(&mut self, left: Route, window: &mut Window, cx: &mut Context<Self>) {
        self.entrances += 1;
        self.from_above = self.history.current() < left;
        if let Some(page) = self.pages.get(&left) {
            page.hidden(cx);
        }
        if let Some(page) = self.pages.get(&self.history.current()) {
            page.shown(window, cx);
        }
        cx.notify();
    }

    pub fn page(&mut self, route: Route, window: &mut Window, cx: &mut Context<Self>) -> Page {
        if let Some(page) = self.pages.get(&route) {
            return page.clone();
        }
        let page = Page::build(route, window, cx);
        if let Page::CurrentModpack(page) = &page {
            cx.subscribe_in(page, window, |this, _, _: &ChooseModpack, window, cx| {
                this.navigate(Route::Modpacks, window, cx);
                // The list, not the modpack that was open there.
                if let Page::Modpacks(page) = this.page(Route::Modpacks, window, cx) {
                    page.update(cx, |page, cx| page.back(cx));
                }
            })
            .detach();
        }
        self.pages.insert(route, page.clone());
        page
    }

    #[cfg(test)]
    pub fn route(&self) -> Route {
        self.history.current()
    }

    /// Drops every built page, so each is built afresh on its next visit.
    #[cfg(feature = "perf")]
    pub fn forget_pages(&mut self) {
        self.pages.clear();
    }

    /// The open page, which fades in as it comes to its place.
    fn render_page(&self, page: AnyView) -> impl IntoElement {
        let page = div()
            .debug_selector(|| "page".into())
            .size_full()
            .child(page);
        motion::entering(
            page,
            ("page-entrance", self.entrances),
            PAGE.from_above_if(self.from_above),
        )
    }

    fn render_title_bar(
        &mut self,
        page: &Page,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let route = self.history.current();
        let opened = page.title(cx);
        let place = (route, opened.is_some());
        let title = opened.unwrap_or_else(|| route.label(cx));
        let title = self.title.render(title, place, window, cx);
        let buttons = watched(h_flex(), "controls").child(self.notifications.clone());
        let buttons = self
            .frame
            .with_window_buttons(buttons, tray::close, window, cx);
        self.frame
            .title_bar(watched(h_flex(), "bar"))
            .child(title)
            .child(
                watched(h_flex(), "cluster")
                    .flex_shrink_0()
                    .gap_4()
                    .children(update_button(cx).map(|button| clickable(div().child(button))))
                    .child(buttons),
            )
    }
}

/// Lets screenshot mode see where `row`, a row of the title bar, puts its
/// parts, so it can check on Windows that they take clicks and the rest drags.
fn watched(row: gpui::Div, name: &'static str) -> gpui::Div {
    #[cfg(feature = "screenshot")]
    let row = crate::harness::screenshot::watched(row, name);
    #[cfg(not(feature = "screenshot"))]
    let _ = name;
    row
}

/// The self-updater's button, while it has something to show.
fn update_button(cx: &App) -> Option<AnyElement> {
    #[cfg(feature = "updater")]
    return crate::updater::title_bar_button(cx);
    #[cfg(not(feature = "updater"))]
    {
        let _ = cx;
        None
    }
}

impl Render for QuadrantApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        #[cfg(feature = "perf")]
        crate::harness::perf::frame_drawn();
        let page = self.page(self.history.current(), window, cx);
        // macOS draws its window buttons over the rail, which reaches them in a
        // low window or at a large UI scale.
        let below_controls = self.frame.is_under_controls();
        let root = h_flex()
            .id("quadrant")
            .size_full()
            // `Root` paints the background; a second coat of a see-through one
            // would hide more than the theme says.
            .text_color(theme::palette().text)
            .font_family(theme::text_family())
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, window, cx| this.step(NavigationDirection::Back, window, cx)),
            )
            .on_mouse_down(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, window, cx| {
                    this.step(NavigationDirection::Forward, window, cx)
                }),
            )
            .child(rail::rail(
                self.history.current(),
                below_controls,
                &self.rail,
                window,
                cx,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_hidden()
                    .child(self.render_title_bar(&page, window, cx))
                    .child(
                        div()
                            .flex_1()
                            .overflow_hidden()
                            .child(self.render_page(page.view())),
                    ),
            )
            .on_drag_move(
                cx.listener(|this, drag: &DragMoveEvent<ExternalPaths>, window, cx| {
                    // A dialog takes them itself, or none.
                    if !window.has_active_dialog(cx) {
                        let (paths, target) = (drag.drag(cx).paths().to_vec(), this.target(cx));
                        this.add_files
                            .update(cx, |files, cx| files.dragged_over(&paths, target, cx));
                    }
                }),
            )
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                add_files::add(paths.paths().to_vec(), this.target(cx), window, cx);
            }))
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                this.add_files.update(cx, |files, cx| files.left(cx));
            }))
            .child(self.snackbar.clone())
            .child(self.add_files.clone())
            .child(zoom_wheel())
            .children(oobe::overlay(cx));
        #[cfg(feature = "perf")]
        let root = root.child(crate::harness::perf::paint_marker());
        root
    }
}

#[cfg(all(test, feature = "launcher"))]
mod friends_tests;
#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Modifiers, TestAppContext, VisualTestContext, point};

    use super::*;
    use crate::{local_packs::LocalPacks, test_app};

    #[gpui::test]
    fn ctrl_f_focuses_the_open_pages_search(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Modpacks, window, cx)
        });
        cx.update(|window, cx| {
            window.activate_window();
            window.blur(cx);
        });
        cx.run_until_parked();
        assert!(cx.update(|window, cx| window.focused(cx).is_none()));
        cx.simulate_keystrokes("ctrl-f");
        cx.run_until_parked();
        assert!(cx.update(|window, cx| window.focused(cx).is_some()));
    }

    #[gpui::test]
    fn back_closes_a_pages_own_content_before_it_leaves_the_page(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("mc/modpacks/Alpha");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(
            pack.join("modConfigV2.json"),
            r#"{"modConfigVersion":"2","name":"Alpha","version":"1.21.1","modLoader":"Fabric","mods":[]}"#,
        )
        .unwrap();
        let (app, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Settings, window, cx)
        });
        let open_page = |cx: &mut VisualTestContext| {
            app.read_with(cx, |app, cx| {
                let route = app.history.current();
                (route, app.pages.get(&route).and_then(|page| page.title(cx)))
            })
        };
        let (page, rail) = (point(px(400.), px(300.)), point(px(4.), px(4.)));
        let press = |at, button, cx: &mut VisualTestContext| {
            test_app::at_rest(cx);
            cx.simulate_mouse_down(at, MouseButton::Navigate(button), Modifiers::default());
            cx.run_until_parked();
        };
        app.update_in(&mut cx, |app, window, cx| {
            app.navigate(Route::Modpacks, window, cx)
        });
        test_app::wait_for(&mut cx, "the pack to be listed", |cx| {
            app.update_in(cx, |app, window, cx| {
                let Page::Modpacks(page) = app.page(Route::Modpacks, window, cx) else {
                    unreachable!();
                };
                page.update(cx, |page, cx| {
                    let alpha = LocalPacks::global(cx).read(cx).named("Alpha").cloned();
                    alpha
                        .map(|alpha| page.open_details(alpha, window, cx))
                        .is_some()
                })
            })
        });
        cx.run_until_parked();
        assert_eq!(open_page(&mut cx), (Route::Modpacks, Some("Alpha".into())));
        press(page, NavigationDirection::Back, &mut cx);
        assert_eq!(open_page(&mut cx), (Route::Modpacks, None));
        for at in [page, rail] {
            press(at, NavigationDirection::Back, &mut cx);
            assert_eq!(open_page(&mut cx), (Route::Settings, None));
            press(at, NavigationDirection::Forward, &mut cx);
            assert_eq!(open_page(&mut cx), (Route::Modpacks, None));
        }
    }

    /// Clicks `button` twice, as fast as for a double click.
    fn double_click(button: &'static str, cx: &mut VisualTestContext) {
        test_app::at_rest(cx);
        let position = cx.debug_bounds(button).expect(button).center();
        for click_count in [1, 2] {
            cx.simulate_event(gpui::MouseDownEvent {
                position,
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
            cx.simulate_event(gpui::MouseUpEvent {
                position,
                button: MouseButton::Left,
                click_count,
                ..Default::default()
            });
        }
        test_app::at_rest(cx);
    }

    #[gpui::test]
    fn a_double_click_in_the_rail_starts_a_page_over(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (app, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Modpacks, window, cx)
        });
        for (route, button) in [
            (Route::Modpacks, "rail-apply"),
            (Route::CurrentModpack, "rail-currentModpack"),
            (Route::Search, "rail-search"),
            (Route::InstalledContent, "rail-installedContent"),
            (Route::QuadrantId, "rail-account"),
            (Route::Settings, "rail-settings"),
        ] {
            let page = |cx: &mut VisualTestContext| {
                app.update_in(cx, |app, window, cx| {
                    app.page(route, window, cx).view().downgrade()
                })
            };
            test_app::press(&mut cx, button);
            let before = page(&mut cx);
            test_app::press(&mut cx, button);
            assert_eq!(page(&mut cx), before, "{route:?}");

            test_app::wait_for(&mut cx, "the host", test_app::has_answers);
            double_click(button, &mut cx);
            assert_ne!(page(&mut cx), before, "{route:?}");
            test_app::wait_for(&mut cx, "the old page to go", |cx| {
                cx.update(|window, _| window.refresh());
                before.upgrade().is_none()
            });
            assert_eq!(app.read_with(&cx, |app, _| app.route()), route);
        }
    }

    #[gpui::test]
    fn a_note_outlives_the_page_that_starts_over(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("mc/modpacks/Alpha");
        std::fs::create_dir_all(&pack).unwrap();
        let manifest = serde_json::json!({
            "name": "Alpha", "version": "1.21.1", "modLoader": "Fabric",
            "modConfigVersion": "2", "mods": [],
        });
        std::fs::write(pack.join("modConfigV2.json"), manifest.to_string()).unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Modpacks, window, cx)
        });
        let cx = &mut cx;
        cx.simulate_resize(size(px(1150.), px(1900.)));
        cx.update(|window, _| window.activate_window());
        let too_long = "a".repeat(2001);
        for (typed, is_kept) in [("No shaders", true), (&too_long, false)] {
            test_app::click(cx, "pack-0");
            test_app::click(cx, "tabManage");
            test_app::click(cx, "note-text");
            cx.simulate_keystrokes("secondary-a backspace");
            cx.simulate_input(typed);
            double_click("rail-apply", cx);
            test_app::wait_for(cx, "the list", |cx| {
                cx.debug_bounds("manage").is_none() && cx.debug_bounds("pack-0").is_some()
            });
            let notes = pack.join(".quadrantNotes.json");
            test_app::wait_for(cx, "the note", |_| {
                std::fs::read_to_string(&notes).is_ok_and(|notes| notes.contains("No shaders"))
            });
            let told = cx.update(|_, cx| crate::snackbar::text(cx));
            assert_eq!(told.is_none(), is_kept, "{told:?}");
        }
        test_app::click(cx, "pack-0");
        test_app::click(cx, "tabManage");
        test_app::wait_for(cx, "what is typed", |cx| {
            cx.debug_bounds("note-unsaved").is_some()
        });
    }

    #[gpui::test]
    fn a_page_is_not_dropped_with_a_change_that_waits(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (app, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Settings, window, cx)
        });
        app.update_in(&mut cx, |app, window, cx| {
            let Page::Settings(page) = app.page(Route::Settings, window, cx) else {
                unreachable!();
            };
            page.update(cx, |page, cx| page.change_twice(cx));
            app.start_over(Route::Settings, cx);
            let kept = app.pages.get(&Route::Settings).map(Page::view);
            assert_eq!(kept.map(|view| view.entity_id()), Some(page.entity_id()));
        });
        test_app::wait_for(&mut cx, "both changes", |cx| {
            app.update_in(cx, |app, window, cx| {
                !app.page(Route::Settings, window, cx).is_working(cx)
            })
        });
        app.update(&mut cx, |app, cx| {
            app.start_over(Route::Settings, cx);
            assert!(!app.pages.contains_key(&Route::Settings));
        });
    }

    #[gpui::test]
    fn a_page_and_its_title_come_from_where_they_are_in_the_rail(cx: &mut TestAppContext) {
        const MS: Duration = Duration::from_millis(1);
        let dir = tempfile::tempdir().unwrap();
        let (app, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Search, window, cx)
        });
        test_app::at_rest(&mut cx);
        let tops = |cx: &mut VisualTestContext| {
            ["page", "page-title"].map(|name| cx.debug_bounds(name).expect(name).top())
        };
        let rest = tops(&mut cx);
        type Go = fn(&mut QuadrantApp, &mut Window, &mut Context<QuadrantApp>);
        let ways: [(Go, bool); 4] = [
            (
                |app, window, cx| app.navigate(Route::Settings, window, cx),
                false,
            ),
            (
                |app, window, cx| app.navigate(Route::QuadrantId, window, cx),
                true,
            ),
            // Back to a page further down.
            (
                |app, window, cx| app.step(NavigationDirection::Back, window, cx),
                false,
            ),
            (
                |app, window, cx| app.step(NavigationDirection::Back, window, cx),
                true,
            ),
        ];
        for (index, (go, from_above)) in ways.into_iter().enumerate() {
            app.update_in(&mut cx, go);
            cx.run_until_parked();
            let start = tops(&mut cx);
            assert!(test_app::frame(&mut cx, 30 * MS));
            let midway = tops(&mut cx);
            for part in 0..2 {
                assert_eq!(start[part] < rest[part], from_above, "{index}");
                let (before, after) = (start[part] - rest[part], midway[part] - rest[part]);
                assert!(
                    after.abs() < before.abs(),
                    "{index}: {after} after {before}"
                );
            }
            test_app::at_rest(&mut cx);
            assert_eq!(tops(&mut cx), rest, "{index}");
            assert!(
                !test_app::frame(&mut cx, 40 * MS),
                "nothing asks for frames"
            );
        }
        cx.update(|_, cx| cx.set_reduce_motion(true));
        app.update_in(&mut cx, |app, window, cx| {
            app.navigate(Route::Settings, window, cx)
        });
        cx.run_until_parked();
        assert_eq!(tops(&mut cx), rest);
    }

    #[gpui::test]
    fn without_an_applied_modpack_the_page_leads_to_the_list(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("mc/modpacks/Alpha")).unwrap();
        let (app, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::CurrentModpack, window, cx)
        });
        test_app::wait_for(&mut cx, "the button", |cx| {
            cx.debug_bounds("choose-modpack").is_some()
        });
        test_app::at_rest(&mut cx);
        let button = cx.debug_bounds("choose-modpack").unwrap().center();
        cx.simulate_click(button, Modifiers::default());
        cx.run_until_parked();
        assert_eq!(
            app.read_with(&cx, |app, _| app.history.current()),
            Route::Modpacks
        );
    }

    #[gpui::test]
    fn a_link_to_a_local_modpack_shows_its_mods(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("mc/modpacks/Alpha & co");
        std::fs::create_dir_all(&pack).unwrap();
        let (app, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Settings, window, cx)
        });
        let follow = |name: &str, cx: &mut VisualTestContext| {
            let links = deep_link::plan(&[quadrant_core::links::local_modpack_link(name)]);
            app.update_in(cx, |app, window, cx| app.follow(links, window, cx));
        };
        follow("Alpha & co", &mut cx);
        test_app::wait_for(&mut cx, "the modpack to open", |cx| {
            app.read_with(cx, |app, cx| {
                let page = app.pages.get(&Route::Modpacks);
                app.history.current() == Route::Modpacks
                    && page.and_then(|page| page.title(cx)) == Some("Alpha & co".into())
            })
        });
        follow("Gone", &mut cx);
        test_app::wait_for(&mut cx, "the missing modpack to be reported", |cx| {
            cx.update(|_, cx| snackbar::text(cx)) == Some(t("errorModpackMissing"))
        });
    }

    #[gpui::test]
    fn the_bell_opens_its_panel_and_a_press_outside_closes_it(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (app, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            QuadrantApp::new(Route::Modpacks, window, cx)
        });
        cx.run_until_parked();
        let bell = cx.debug_bounds("bell").expect("the bell").center();
        let open = |cx: &mut VisualTestContext| {
            app.read_with(cx, |app, cx| app.notifications.read(cx).is_open())
        };
        for _ in 0..2 {
            cx.simulate_click(bell, Modifiers::default());
            assert!(open(&mut cx));
            cx.simulate_click(point(px(400.), px(400.)), Modifiers::default());
            assert!(!open(&mut cx));
        }
    }

    #[gpui::test]
    fn the_page_picked_in_the_rail_opens_next_time(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        assert_eq!(last_page(&host), Route::Modpacks);
        cx.update(|_, cx| remember_page(Route::Settings, cx));
        test_app::wait_for(&mut cx, "the page to be saved", |_| {
            last_page(&host) == Route::Settings
        });
        host.set_config_value("lastPageName", 2.into()).unwrap();
        assert_eq!(last_page(&host), Route::Modpacks, "a legacy page number");
    }
}
