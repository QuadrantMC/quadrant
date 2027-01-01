//! What only the pictures do to the window. It is hidden, so nothing draws it
//! but the frames asked for here.

use std::{sync::Arc, time::Duration};

use anyhow::{Context as _, Result};
use gpui::{
    Context, Entity, Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    PlatformInput, Point, Size, Window, point, px, size,
};
use gpui_component::WindowExt as _;
use quadrant_core::models::LocalModpack;

use super::{Stage, WINDOW, samples};
#[cfg(feature = "launcher")]
use crate::pages::AccountPage;
use crate::{
    harness::stage::{move_pointer, scroll},
    local_packs::LocalPacks,
    motion,
    pages::{CurrentModpackPage, InstalledContentPage, ModpacksPage, Page, SettingsPage},
    route::Route,
    session::Session,
};

/// The empty corner above the rail.
pub const CORNER: Point<Pixels> = point(px(1.), px(1.));

/// One method per page: opens it and runs `f` on it.
macro_rules! pages {
    ($($method:ident: $variant:ident($page:ty)),* $(,)?) => {$(
        // Some are only for what the launcher adds.
        #[cfg_attr(not(feature = "launcher"), allow(dead_code))]
        pub fn $method<R>(
            &self,
            f: impl FnOnce(&mut $page, &mut Window, &mut Context<$page>) -> R,
        ) -> Result<R> {
            let pick = |page| -> Option<Entity<$page>> {
                match page {
                    Page::$variant(page) => Some(page),
                    _ => None,
                }
            };
            self.on(Route::$variant, pick, f)
        }
    )*};
}

#[cfg(feature = "launcher")]
impl Stage {
    pages! {
        account: QuadrantId(AccountPage),
    }
}

impl Stage {
    pages! {
        settings: Settings(SettingsPage),
        modpacks: Modpacks(ModpacksPage),
        current_modpack: CurrentModpack(CurrentModpackPage),
        installed_content: InstalledContent(InstalledContentPage),
    }

    /// Puts the window back as a run opens it.
    pub async fn reset(&self) -> Result<()> {
        self.close_dialogs().await?;
        self.resize(WINDOW)?;
        self.modpacks(|page, _, cx| page.back(cx))?;
        Ok(())
    }

    /// Runs `f` on the list of modpacks and the modpack `name` in it.
    pub fn on_modpack(
        &self,
        name: &str,
        f: impl FnOnce(&mut ModpacksPage, Arc<LocalModpack>, &mut Window, &mut Context<ModpacksPage>),
    ) -> Result<()> {
        self.modpacks(|page, window, cx| {
            let modpack = LocalPacks::global(cx).read(cx).named(name).cloned();
            let modpack = modpack.with_context(|| format!("{name} is not listed"))?;
            f(page, modpack, window, cx);
            Ok(())
        })?
    }

    /// Opens the Details of the modpack `name`.
    pub fn open_details(&self, name: &str) -> Result<()> {
        self.on_modpack(name, |page, modpack, window, cx| {
            page.open_details(modpack, window, cx)
        })
    }

    pub fn resize(&self, size: Size<Pixels>) -> Result<()> {
        self.update(|window, _| window.resize(size))
    }

    /// Resizes the window to `height` at its usual width.
    pub fn resize_height(&self, height: f32) -> Result<()> {
        self.resize(size(WINDOW.width, px(height)))
    }

    /// The left button pressed and released at `position`, as the
    /// `click_count`th press in a row.
    pub fn press(&self, position: Point<Pixels>, click_count: usize) -> Result<()> {
        self.point(position)?;
        self.button_down(position, click_count)?;
        self.button_up(position, click_count)
    }

    pub fn point(&self, position: Point<Pixels>) -> Result<()> {
        self.update(|window, cx| move_pointer(position, window, cx))
    }

    pub fn button_down(&self, position: Point<Pixels>, click_count: usize) -> Result<()> {
        let down = MouseDownEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count,
            first_mouse: false,
        };
        self.update(|window, cx| {
            window.dispatch_event(PlatformInput::MouseDown(down), cx);
        })
    }

    pub fn button_up(&self, position: Point<Pixels>, click_count: usize) -> Result<()> {
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position,
            modifiers: Modifiers::default(),
            click_count,
        };
        self.update(|window, cx| {
            window.dispatch_event(PlatformInput::MouseUp(up), cx);
        })
    }

    /// Presses `keys` one after another, with a frame after each.
    pub fn press_keys(&self, keys: &'static str) -> Result<()> {
        for key in keys.split(' ') {
            let keystroke = Keystroke::parse(key)?;
            self.update(|window, cx| window.dispatch_keystroke(keystroke, cx))?;
            self.draw()?;
        }
        Ok(())
    }

    /// A wheel event over the middle of the window that moves the content
    /// down by `dy`.
    pub fn wheel(&self, dy: f32) -> Result<()> {
        self.update(|window, cx| {
            let size = window.viewport_size();
            scroll(point(size.width / 2., size.height / 2.), dy, window, cx);
        })
    }

    /// Moves the pointer to the empty [`CORNER`], so no tooltip opens over what
    /// a picture shows.
    pub fn park_pointer(&self) -> Result<()> {
        self.point(CORNER)
    }

    /// Draws one frame, for work a view defers until after it renders.
    pub fn draw(&self) -> Result<()> {
        self.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
    }

    /// Lets a resize land and draws one frame at the new size: search results
    /// take their column count from the width the last frame measured.
    pub async fn settle_layout(&self) -> Result<()> {
        self.timer(Duration::from_millis(500)).await;
        self.park_pointer()?;
        self.draw()
    }

    /// Lets a change land and draws the frames the views ask for after it, as
    /// a visible window would: a list hinting its rows at a new width, a grid
    /// following it.
    pub async fn settle_frames(&self) -> Result<()> {
        self.timer(motion::longest() + Duration::from_millis(100))
            .await;
        self.park_pointer()?;
        for _ in 0..3 {
            self.update(|window, cx| window.simulate_next_frame(cx))?;
            self.draw()?;
        }
        Ok(())
    }

    /// Closes every dialog and draws it out of gpui-component's stack: a
    /// dialog still leaving stays there and pushes the next one down. One
    /// frame starts the exit transition and one after it unmounts the dialog.
    pub async fn close_dialogs(&self) -> Result<()> {
        self.update(|window, cx| window.close_all_dialogs(cx))?;
        self.draw()?;
        self.timer(Duration::from_millis(500)).await;
        self.draw()
    }

    /// Signs the sample account in. Nothing is asked of Quadrant ID.
    pub fn sign_in(&self) -> Result<()> {
        self.update(|_, cx| {
            Session::global(cx).update(cx, |session, cx| {
                session.preview_signed_in(samples::account(), cx)
            })
        })
    }

    pub fn sign_out(&self) -> Result<()> {
        self.update(|_, cx| {
            Session::global(cx).update(cx, |session, cx| session.preview_signed_out(cx))
        })
    }
}
