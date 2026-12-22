//! Windows Linux can hide. Wayland has no way to hide a window, so hiding one
//! means destroying it, and GPUI drops everything a window shows along with
//! it: the pages, half-filled forms, and the tasks they started.
//!
//! [`open`] puts a stand-in between GPUI and the system window. [`hide`]
//! destroys the system window but keeps the stand-in, so GPUI's window lives
//! on without a frame to draw; [`show`] opens a new system window behind it,
//! where the last one was, and hands it everything GPUI had set up.

use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    sync::{Arc, Mutex},
};

use anyhow::{Context as _, Result};
use futures::channel::oneshot;
use gpui::{
    A11yCallbacks, AnyWindowHandle, AtlasKey, AtlasTextureId, AtlasTile, Bounds, Capslock, Corners,
    Decorations, DevicePixels, DispatchEventResult, ExternalDragPayload, GpuSpecs, Modifiers,
    Pixels, Platform, PlatformAtlas, PlatformDisplay, PlatformInput, PlatformInputHandler,
    PlatformWindow, Point, PromptButton, PromptLevel, RequestFrameOptions, ResizeEdge, Scene, Size,
    TitlebarOptions, WindowAppearance, WindowBackgroundAppearance, WindowBounds, WindowControlArea,
    WindowControls, WindowDecorations, WindowId, WindowKind, WindowParams, WindowVisibility,
};
use raw_window_handle::{
    DisplayHandle, HandleError, HasDisplayHandle, HasWindowHandle, WindowHandle,
};

thread_local! {
    /// The windows [`hide`] and [`show`] can find. All on the main thread.
    static WINDOWS: RefCell<HashMap<WindowId, Rc<Hideable>>> = RefCell::default();
}

/// Opens a window that [`hide`] and [`show`] work on.
#[expect(
    clippy::arc_with_non_send_sync,
    reason = "GPUI hands atlases out in an `Arc` and stays on the main thread"
)]
pub fn open(
    platform: Rc<dyn Platform>,
    handle: AnyWindowHandle,
    params: WindowParams,
) -> Result<Box<dyn PlatformWindow>> {
    if !matches!(params.kind, WindowKind::Normal) {
        return platform.open_window(handle, params);
    }
    let setup = Setup {
        title: params
            .titlebar
            .as_ref()
            .and_then(|titlebar| titlebar.title.as_ref().map(ToString::to_string)),
        app_id: params.app_id.clone(),
        min_size: params.window_min_size,
        icon: params.icon.clone(),
        decorations: WindowDecorations::Server,
        background: WindowBackgroundAppearance::default(),
        inset: None,
        corner_radii: None,
    };
    let window = platform.open_window(handle, params)?;
    let hideable = Rc::new(Hideable {
        platform,
        handle,
        atlas: Arc::new(SwappableAtlas {
            current: RefCell::new(window.sprite_atlas()),
            swapped: Cell::new(false),
        }),
        waker: Rc::new(RefCell::new(window.frame_waker())),
        last: RefCell::new(Snapshot::of(&*window)),
        setup: RefCell::new(setup),
        callbacks: Rc::default(),
        input_handler: RefCell::default(),
        live: RefCell::default(),
        window: RefCell::default(),
    });
    hideable.connect(window);
    WINDOWS.with_borrow_mut(|windows| windows.insert(handle.window_id(), hideable.clone()));
    Ok(Box::new(HideableWindow(hideable)))
}

/// Takes the window off the screen. GPUI mustn't be in the middle of an
/// update: this tells it that the window is no longer visible.
pub fn hide(window: AnyWindowHandle) {
    if let Some(hideable) = find(window) {
        hideable.hide();
    }
}

/// Puts a hidden window back where it was, under the same condition as
/// [`hide`]. The caller refreshes it, as nothing it drew before is left.
pub fn show(window: AnyWindowHandle) -> Result<()> {
    find(window).context("the window is gone")?.show()
}

fn find(window: AnyWindowHandle) -> Option<Rc<Hideable>> {
    WINDOWS.with_borrow(|windows| windows.get(&window.window_id()).cloned())
}

/// What GPUI set on the window, for the next one.
struct Setup {
    title: Option<String>,
    app_id: Option<String>,
    min_size: Option<Size<Pixels>>,
    icon: Option<Arc<image::RgbaImage>>,
    decorations: WindowDecorations,
    background: WindowBackgroundAppearance,
    inset: Option<Pixels>,
    corner_radii: Option<Corners<Pixels>>,
}

/// What a hidden window answers with: how the system window last was.
struct Snapshot {
    bounds: Bounds<Pixels>,
    window_bounds: WindowBounds,
    inner_window_bounds: WindowBounds,
    content_size: Size<Pixels>,
    scale_factor: f32,
    appearance: WindowAppearance,
    decorations: Decorations,
    controls: WindowControls,
    subpixel: bool,
}

impl Snapshot {
    fn of(window: &dyn PlatformWindow) -> Self {
        Self {
            bounds: window.bounds(),
            window_bounds: window.window_bounds(),
            inner_window_bounds: window.inner_window_bounds(),
            content_size: window.content_size(),
            scale_factor: window.scale_factor(),
            appearance: window.appearance(),
            decorations: window.window_decorations(),
            controls: window.window_controls(),
            subpixel: window.is_subpixel_rendering_supported(),
        }
    }
}

type Slot<F> = RefCell<Option<Box<F>>>;

/// GPUI's callbacks, which it registers once and each system window calls.
#[derive(Default)]
struct Callbacks {
    request_frame: Slot<dyn FnMut(RequestFrameOptions)>,
    input: Slot<dyn FnMut(PlatformInput) -> DispatchEventResult>,
    active: Slot<dyn FnMut(bool)>,
    visibility: Slot<dyn FnMut(WindowVisibility)>,
    hover: Slot<dyn FnMut(bool)>,
    resize: Slot<dyn FnMut(Size<Pixels>, f32)>,
    moved: Slot<dyn FnMut()>,
    display: Slot<dyn FnMut()>,
    should_close: Slot<dyn FnMut() -> bool>,
    hit_test: Slot<dyn FnMut() -> Option<WindowControlArea>>,
    close: Slot<dyn FnOnce()>,
    appearance: Slot<dyn FnMut()>,
    button_layout: Slot<dyn FnMut()>,
    /// The adapters call these from their own threads.
    accessibility: RefCell<Option<Arc<Mutex<A11yCallbacks>>>>,
}

/// Calls a callback out of its slot, as it may lead back to the same one.
fn call<F: ?Sized, R>(slot: &Slot<F>, run: impl FnOnce(&mut F) -> R) -> Option<R> {
    let mut callback = slot.borrow_mut().take()?;
    let result = run(&mut callback);
    slot.borrow_mut().get_or_insert(callback);
    Some(result)
}

/// [`PlatformWindow::frame_waker`]'s.
type Waker = Option<Rc<dyn Fn()>>;

struct Hideable {
    platform: Rc<dyn Platform>,
    handle: AnyWindowHandle,
    atlas: Arc<SwappableAtlas>,
    waker: Rc<RefCell<Waker>>,
    last: RefCell<Snapshot>,
    setup: RefCell<Setup>,
    callbacks: Rc<Callbacks>,
    /// The focused field's input handler, while there is no window to hold it.
    input_handler: RefCell<Option<PlatformInputHandler>>,
    /// Whether the system window's callbacks still count. A destroyed one
    /// reports that it closed, which would close GPUI's window too.
    live: RefCell<Rc<Cell<bool>>>,
    /// The system window; `None` while hidden.
    window: RefCell<Option<Box<dyn PlatformWindow>>>,
}

impl Hideable {
    /// Puts `window` behind GPUI's.
    fn connect(&self, mut window: Box<dyn PlatformWindow>) {
        let live = Rc::new(Cell::new(true));
        macro_rules! forward {
            ($register:ident, $slot:ident, $args:tt) => {
                forward!($register, $slot, $args, Default::default())
            };
            ($register:ident, $slot:ident, ($($arg:ident),*), $default:expr) => {{
                let (live, callbacks) = (live.clone(), self.callbacks.clone());
                window.$register(Box::new(move |$($arg),*| {
                    if !live.get() {
                        return $default;
                    }
                    call(&callbacks.$slot, |callback| callback($($arg),*)).unwrap_or($default)
                }));
            }};
        }
        forward!(on_request_frame, request_frame, (options));
        forward!(on_input, input, (input));
        forward!(on_active_status_change, active, (active));
        forward!(on_visibility_change, visibility, (visibility));
        forward!(on_hover_status_change, hover, (hovered));
        forward!(on_resize, resize, (size, scale));
        forward!(on_moved, moved, ());
        forward!(on_display_changed, display, ());
        forward!(on_should_close, should_close, (), true);
        forward!(on_hit_test_window_control, hit_test, ());
        forward!(on_appearance_changed, appearance, ());
        forward!(on_button_layout_changed, button_layout, ());
        let (closing, callbacks) = (live.clone(), self.callbacks.clone());
        window.on_close(Box::new(move || {
            if closing.get()
                && let Some(close) = callbacks.close.take()
            {
                close();
            }
        }));
        if let Some(accessibility) = self.callbacks.accessibility.borrow().clone() {
            window.a11y_init(forward_accessibility(accessibility));
        }
        if let Some(handler) = self.input_handler.take() {
            window.set_input_handler(handler);
        }
        self.waker.replace(window.frame_waker());
        self.live.replace(live);
        self.window.replace(Some(window));
    }

    fn hide(&self) {
        let Some(mut window) = self.window.take() else {
            return;
        };
        self.live.borrow().set(false);
        self.waker.take();
        self.last.replace(Snapshot::of(&*window));
        self.input_handler.replace(window.take_input_handler());
        drop(window);
        call(&self.callbacks.hover, |changed| changed(false));
        call(&self.callbacks.active, |changed| changed(false));
        call(&self.callbacks.visibility, |changed| {
            changed(WindowVisibility::Hidden)
        });
    }

    fn show(&self) -> Result<()> {
        if self.window.borrow().is_some() {
            return Ok(());
        }
        let bounds = self.last.borrow().window_bounds;
        let setup = self.setup.borrow();
        let mut window = self.platform.open_window(
            self.handle,
            WindowParams {
                bounds: bounds.get_bounds(),
                titlebar: Some(TitlebarOptions {
                    title: setup.title.clone().map(Into::into),
                    ..Default::default()
                }),
                kind: WindowKind::Normal,
                is_movable: true,
                app_owns_titlebar_drag: false,
                is_resizable: true,
                is_minimizable: true,
                focus: true,
                show: true,
                icon: setup.icon.clone(),
                display_id: None,
                app_id: setup.app_id.clone(),
                window_min_size: setup.min_size,
            },
        )?;
        // In the order GPUI sets up a new window.
        window.request_decorations(setup.decorations);
        window.set_background_appearance(setup.background);
        match bounds {
            WindowBounds::Fullscreen(_) => window.toggle_fullscreen(),
            WindowBounds::Maximized(_) => window.zoom(),
            WindowBounds::Windowed(_) => {}
        }
        if let Some(title) = &setup.title {
            window.set_title(title);
        }
        if let Some(app_id) = &setup.app_id {
            window.set_app_id(app_id);
        }
        if let Some(inset) = setup.inset {
            window.set_client_inset(inset);
        }
        if let Some(radii) = setup.corner_radii {
            window.set_client_corner_radii(radii);
        }
        drop(setup);
        self.atlas.swap(window.sprite_atlas());
        let (size, scale) = (window.content_size(), window.scale_factor());
        self.connect(window);
        if let Some(window) = self.window.borrow_mut().as_mut() {
            window.map_window()?;
        }
        call(&self.callbacks.visibility, |changed| {
            changed(WindowVisibility::Visible)
        });
        call(&self.callbacks.resize, |resized| resized(size, scale));
        call(&self.callbacks.appearance, |changed| changed());
        Ok(())
    }
}

fn forward_accessibility(callbacks: Arc<Mutex<A11yCallbacks>>) -> A11yCallbacks {
    let (activation, action, deactivation) = (callbacks.clone(), callbacks.clone(), callbacks);
    A11yCallbacks {
        activation: Box::new(move || (activation.lock().ok()?.activation)()),
        action: Box::new(move |request| {
            if let Ok(callbacks) = action.lock() {
                (callbacks.action)(request)
            }
        }),
        deactivation: Box::new(move || {
            if let Ok(callbacks) = deactivation.lock() {
                (callbacks.deactivation)()
            }
        }),
    }
}

/// The system window's atlas. GPUI asks for it once, and each system window
/// has its own.
struct SwappableAtlas {
    current: RefCell<Arc<dyn PlatformAtlas>>,
    /// Whether GPUI has yet to hear that the glyphs it put in are gone.
    swapped: Cell<bool>,
}

impl SwappableAtlas {
    fn swap(&self, atlas: Arc<dyn PlatformAtlas>) {
        self.current.replace(atlas);
        self.swapped.set(true);
    }

    fn current(&self) -> Arc<dyn PlatformAtlas> {
        self.current.borrow().clone()
    }
}

impl PlatformAtlas for SwappableAtlas {
    fn get_or_insert_with<'a>(
        &self,
        key: AtlasKey,
        build: &mut dyn FnMut() -> Result<Option<(Size<DevicePixels>, Cow<'a, [u8]>)>>,
    ) -> Result<Option<AtlasTile>> {
        self.current().get_or_insert_with(key, build)
    }

    fn remove(&self, key: &AtlasKey) {
        self.current().remove(key)
    }

    fn remove_where(&self, predicate: &mut dyn FnMut(&AtlasKey) -> bool) {
        self.current().remove_where(predicate)
    }

    fn texture_bytes(&self, texture_id: AtlasTextureId) -> usize {
        self.current().texture_bytes(texture_id)
    }

    fn take_glyphs_invalidated(&self) -> bool {
        // Both, so neither is left to clear a later frame's glyphs.
        self.current().take_glyphs_invalidated() | self.swapped.take()
    }
}

/// GPUI's end of a [`Hideable`].
struct HideableWindow(Rc<Hideable>);

impl Drop for HideableWindow {
    fn drop(&mut self) {
        WINDOWS.with_borrow_mut(|windows| windows.remove(&self.0.handle.window_id()));
    }
}

impl HideableWindow {
    /// `read` of the system window, or `hidden` of how it last was.
    fn read<R>(
        &self,
        read: impl FnOnce(&dyn PlatformWindow) -> R,
        hidden: impl FnOnce(&Snapshot) -> R,
    ) -> R {
        match &*self.0.window.borrow() {
            Some(window) => read(&**window),
            None => hidden(&self.0.last.borrow()),
        }
    }

    /// Does nothing while hidden.
    fn tell(&self, tell: impl FnOnce(&dyn PlatformWindow)) {
        if let Some(window) = &*self.0.window.borrow() {
            tell(&**window)
        }
    }
}

impl HasWindowHandle for HideableWindow {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let window = self.0.window.borrow();
        let raw = window
            .as_ref()
            .ok_or(HandleError::Unavailable)?
            .window_handle()?
            .as_raw();
        // SAFETY: the window lives until the next `hide`, which only runs
        // between GPUI's updates, where nothing holds a handle.
        Ok(unsafe { WindowHandle::borrow_raw(raw) })
    }
}

impl HasDisplayHandle for HideableWindow {
    fn display_handle(&self) -> Result<DisplayHandle<'_>, HandleError> {
        let window = self.0.window.borrow();
        let raw = window
            .as_ref()
            .ok_or(HandleError::Unavailable)?
            .display_handle()?
            .as_raw();
        // SAFETY: the connection to the display server outlives its windows.
        Ok(unsafe { DisplayHandle::borrow_raw(raw) })
    }
}

/// Every method a Linux window implements; the others keep their defaults,
/// as they do there.
impl PlatformWindow for HideableWindow {
    fn bounds(&self) -> Bounds<Pixels> {
        self.read(|window| window.bounds(), |last| last.bounds)
    }

    fn is_maximized(&self) -> bool {
        self.read(
            |window| window.is_maximized(),
            |last| matches!(last.window_bounds, WindowBounds::Maximized(_)),
        )
    }

    fn window_bounds(&self) -> WindowBounds {
        self.read(|window| window.window_bounds(), |last| last.window_bounds)
    }

    fn inner_window_bounds(&self) -> WindowBounds {
        self.read(
            |window| window.inner_window_bounds(),
            |last| last.inner_window_bounds,
        )
    }

    fn content_size(&self) -> Size<Pixels> {
        self.read(|window| window.content_size(), |last| last.content_size)
    }

    fn resize(&mut self, size: Size<Pixels>) {
        if let Some(window) = self.0.window.borrow_mut().as_mut() {
            window.resize(size)
        }
    }

    fn scale_factor(&self) -> f32 {
        self.read(|window| window.scale_factor(), |last| last.scale_factor)
    }

    fn appearance(&self) -> WindowAppearance {
        self.read(|window| window.appearance(), |last| last.appearance)
    }

    fn display(&self) -> Option<Rc<dyn PlatformDisplay>> {
        self.read(|window| window.display(), |_| None)
    }

    fn mouse_position(&self) -> Point<Pixels> {
        self.read(|window| window.mouse_position(), |_| Point::default())
    }

    fn modifiers(&self) -> Modifiers {
        self.read(|window| window.modifiers(), |_| Modifiers::default())
    }

    fn capslock(&self) -> Capslock {
        self.read(|window| window.capslock(), |_| Capslock::default())
    }

    fn set_input_handler(&mut self, input_handler: PlatformInputHandler) {
        match self.0.window.borrow_mut().as_mut() {
            Some(window) => window.set_input_handler(input_handler),
            None => {
                self.0.input_handler.replace(Some(input_handler));
            }
        }
    }

    fn take_input_handler(&mut self) -> Option<PlatformInputHandler> {
        match self.0.window.borrow_mut().as_mut() {
            Some(window) => window.take_input_handler(),
            None => self.0.input_handler.take(),
        }
    }

    fn prompt(
        &self,
        level: PromptLevel,
        msg: &str,
        detail: Option<&str>,
        answers: &[PromptButton],
    ) -> Option<oneshot::Receiver<usize>> {
        self.read(
            |window| window.prompt(level, msg, detail, answers),
            |_| None,
        )
    }

    fn activate(&self) {
        self.tell(|window| window.activate())
    }

    fn request_attention(&self) {
        self.tell(|window| window.request_attention())
    }

    fn is_active(&self) -> bool {
        self.read(|window| window.is_active(), |_| false)
    }

    fn visibility(&self) -> WindowVisibility {
        self.read(|window| window.visibility(), |_| WindowVisibility::Hidden)
    }

    fn is_hovered(&self) -> bool {
        self.read(|window| window.is_hovered(), |_| false)
    }

    fn background_appearance(&self) -> WindowBackgroundAppearance {
        self.0.setup.borrow().background
    }

    fn set_title(&mut self, title: &str) {
        self.0.setup.borrow_mut().title = Some(title.to_string());
        if let Some(window) = self.0.window.borrow_mut().as_mut() {
            window.set_title(title)
        }
    }

    fn set_background_appearance(&self, background: WindowBackgroundAppearance) {
        self.0.setup.borrow_mut().background = background;
        self.tell(|window| window.set_background_appearance(background))
    }

    fn minimize(&self) {
        self.tell(|window| window.minimize())
    }

    fn zoom(&self) {
        self.tell(|window| window.zoom())
    }

    fn toggle_fullscreen(&self) {
        self.tell(|window| window.toggle_fullscreen())
    }

    fn is_fullscreen(&self) -> bool {
        self.read(
            |window| window.is_fullscreen(),
            |last| matches!(last.window_bounds, WindowBounds::Fullscreen(_)),
        )
    }

    fn frame_waker(&self) -> Option<Rc<dyn Fn()>> {
        let waker = self.0.waker.clone();
        let present = waker.borrow().is_some();
        present.then(|| {
            Rc::new(move || {
                let wake = waker.borrow().clone();
                if let Some(wake) = wake {
                    wake()
                }
            }) as Rc<dyn Fn()>
        })
    }

    fn on_request_frame(&self, callback: Box<dyn FnMut(RequestFrameOptions)>) {
        self.0.callbacks.request_frame.replace(Some(callback));
    }

    fn on_input(&self, callback: Box<dyn FnMut(PlatformInput) -> DispatchEventResult>) {
        self.0.callbacks.input.replace(Some(callback));
    }

    fn on_active_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.0.callbacks.active.replace(Some(callback));
    }

    fn on_visibility_change(&self, callback: Box<dyn FnMut(WindowVisibility)>) {
        self.0.callbacks.visibility.replace(Some(callback));
    }

    fn on_hover_status_change(&self, callback: Box<dyn FnMut(bool)>) {
        self.0.callbacks.hover.replace(Some(callback));
    }

    fn on_resize(&self, callback: Box<dyn FnMut(Size<Pixels>, f32)>) {
        self.0.callbacks.resize.replace(Some(callback));
    }

    fn on_moved(&self, callback: Box<dyn FnMut()>) {
        self.0.callbacks.moved.replace(Some(callback));
    }

    fn on_display_changed(&self, callback: Box<dyn FnMut()>) {
        self.0.callbacks.display.replace(Some(callback));
    }

    fn on_should_close(&self, callback: Box<dyn FnMut() -> bool>) {
        self.0.callbacks.should_close.replace(Some(callback));
    }

    fn on_hit_test_window_control(&self, callback: Box<dyn FnMut() -> Option<WindowControlArea>>) {
        self.0.callbacks.hit_test.replace(Some(callback));
    }

    fn on_close(&self, callback: Box<dyn FnOnce()>) {
        self.0.callbacks.close.replace(Some(callback));
    }

    fn on_appearance_changed(&self, callback: Box<dyn FnMut()>) {
        self.0.callbacks.appearance.replace(Some(callback));
    }

    fn on_button_layout_changed(&self, callback: Box<dyn FnMut()>) {
        self.0.callbacks.button_layout.replace(Some(callback));
    }

    fn draw(&self, scene: &Scene) {
        self.tell(|window| window.draw(scene))
    }

    fn schedule_frame(&self) {
        self.tell(|window| window.schedule_frame())
    }

    fn sprite_atlas(&self) -> Arc<dyn PlatformAtlas> {
        self.0.atlas.clone()
    }

    fn is_subpixel_rendering_supported(&self) -> bool {
        self.read(
            |window| window.is_subpixel_rendering_supported(),
            |last| last.subpixel,
        )
    }

    fn request_decorations(&self, decorations: WindowDecorations) {
        self.0.setup.borrow_mut().decorations = decorations;
        self.tell(|window| window.request_decorations(decorations))
    }

    fn show_window_menu(&self, position: Point<Pixels>) {
        self.tell(|window| window.show_window_menu(position))
    }

    fn start_window_move(&self) {
        self.tell(|window| window.start_window_move())
    }

    fn can_start_external_drag(&self) -> bool {
        self.read(|window| window.can_start_external_drag(), |_| false)
    }

    fn start_external_drag(&self, payload: &ExternalDragPayload) -> bool {
        self.read(|window| window.start_external_drag(payload), |_| false)
    }

    fn start_window_resize(&self, edge: ResizeEdge) {
        self.tell(|window| window.start_window_resize(edge))
    }

    fn set_input_region(&self, region: Option<&[Bounds<Pixels>]>) {
        self.tell(|window| window.set_input_region(region))
    }

    fn window_decorations(&self) -> Decorations {
        self.read(
            |window| window.window_decorations(),
            |last| last.decorations,
        )
    }

    fn set_app_id(&mut self, app_id: &str) {
        self.0.setup.borrow_mut().app_id = Some(app_id.to_string());
        if let Some(window) = self.0.window.borrow_mut().as_mut() {
            window.set_app_id(app_id)
        }
    }

    fn map_window(&mut self) -> Result<()> {
        match self.0.window.borrow_mut().as_mut() {
            Some(window) => window.map_window(),
            None => Ok(()),
        }
    }

    fn window_controls(&self) -> WindowControls {
        self.read(|window| window.window_controls(), |last| last.controls)
    }

    fn set_client_inset(&self, inset: Pixels) {
        self.0.setup.borrow_mut().inset = Some(inset);
        self.tell(|window| window.set_client_inset(inset))
    }

    fn set_client_corner_radii(&self, radii: Corners<Pixels>) {
        self.0.setup.borrow_mut().corner_radii = Some(radii);
        self.tell(|window| window.set_client_corner_radii(radii))
    }

    fn gpu_specs(&self) -> Option<GpuSpecs> {
        self.read(|window| window.gpu_specs(), |_| None)
    }

    fn update_ime_position(&self, bounds: Bounds<Pixels>) {
        self.tell(|window| window.update_ime_position(bounds))
    }

    fn play_system_bell(&self) {
        self.tell(|window| window.play_system_bell())
    }

    fn a11y_init(&self, callbacks: A11yCallbacks) {
        let callbacks = Arc::new(Mutex::new(callbacks));
        self.0
            .callbacks
            .accessibility
            .replace(Some(callbacks.clone()));
        self.tell(|window| window.a11y_init(forward_accessibility(callbacks)))
    }

    fn a11y_tree_update(&self, tree_update: gpui::accesskit::TreeUpdate) {
        self.tell(|window| window.a11y_tree_update(tree_update))
    }

    fn a11y_update_window_bounds(&self) {
        self.tell(|window| window.a11y_update_window_bounds())
    }
}
