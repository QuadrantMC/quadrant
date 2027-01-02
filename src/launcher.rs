//! Whether the launcher is shown: the Play page in place of Apply, the Minecraft
//! account and their settings (feature `launcher`), whether it waits for
//! somebody to sign in, and whether it is the only one there is. The host decides
//! all of it; the views ask here, and [`observe`] a change.

use gpui::{App, Global};
#[cfg(feature = "launcher")]
use gpui::{Context, Subscription, Window};
#[cfg(feature = "launcher")]
use quadrant_core::events::LauncherAccess;
use quadrant_core::models::ModLoader;
#[cfg(feature = "launcher")]
use quadrant_host::launcher::PackGame;

#[cfg(feature = "launcher")]
use crate::backend::Backend;

/// What there is of the launcher.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Shown {
    is_shown: bool,
    #[cfg(feature = "launcher")]
    has_switch: bool,
    #[cfg(feature = "launcher")]
    needs_sign_in: bool,
    #[cfg(feature = "launcher")]
    is_only: bool,
}

impl Global for Shown {}

/// Takes over what the host says now.
pub fn follow_host(cx: &mut App) {
    #[cfg(feature = "launcher")]
    {
        let (access, is_only) = Backend::global(cx).launcher_access();
        set(access, is_only, cx);
    }
    #[cfg(not(feature = "launcher"))]
    let _ = cx;
}

/// Shows the launcher as a host with this `access` has it.
#[cfg(all(feature = "launcher", any(test, feature = "screenshot")))]
pub fn show(access: LauncherAccess, cx: &mut App) {
    set(access, false, cx);
}

#[cfg(feature = "launcher")]
fn set(access: LauncherAccess, is_only: bool, cx: &mut App) {
    let shown = Shown {
        is_shown: access.is_shown(),
        has_switch: access != LauncherAccess::Hidden,
        needs_sign_in: access == LauncherAccess::NeedsQuadrantId,
        is_only,
    };
    if cx.try_global::<Shown>() != Some(&shown) {
        cx.set_global(shown);
    }
}

pub fn is_shown(cx: &App) -> bool {
    cx.try_global::<Shown>().is_some_and(|shown| shown.is_shown)
}

/// Whether the user can turn it on and off, which they can while it is off, too.
pub fn has_switch(cx: &App) -> bool {
    #[cfg(feature = "launcher")]
    return cx
        .try_global::<Shown>()
        .is_some_and(|shown| shown.has_switch);
    #[cfg(not(feature = "launcher"))]
    {
        let _ = cx;
        false
    }
}

/// Whether it is shown and plays games and makes instances, too.
pub fn can_play(cx: &App) -> bool {
    #[cfg(feature = "launcher")]
    if needs_sign_in(cx) {
        return false;
    }
    is_shown(cx)
}

/// Whether a modpack for this game gets an instance here, which its settings,
/// resource packs and shaders go into. Without one they are left out.
pub fn makes_game(minecraft: Option<&str>, loader: ModLoader, cx: &App) -> bool {
    #[cfg(feature = "launcher")]
    if can_play(cx) {
        return PackGame::stated(minecraft.unwrap_or_default(), loader).is_ok();
    }
    let _ = (minecraft, loader, cx);
    false
}

/// Whether everybody has the launcher and nobody is signed in. It is shown
/// then, but the host refuses to play, not even a demo, and to make an
/// instance. So such a button is a `sign_in::to_play`, or isn't there, and what
/// else would do it begins with `sign_in::asks_first`. Applying a modpack to
/// Minecraft Launcher is the main thing to do then, unless the user has chosen
/// Prism Launcher.
#[cfg(feature = "launcher")]
pub fn needs_sign_in(cx: &App) -> bool {
    cx.try_global::<Shown>()
        .is_some_and(|shown| shown.needs_sign_in)
}

/// Whether the user only plays in Quadrant. Minecraft Launcher and Prism
/// Launcher are no places then: nothing offers them, and the host lists nothing
/// of theirs and refuses to change it.
pub fn is_only(cx: &App) -> bool {
    #[cfg(feature = "launcher")]
    return cx.try_global::<Shown>().is_some_and(|shown| shown.is_only);
    #[cfg(not(feature = "launcher"))]
    {
        let _ = cx;
        false
    }
}

/// Runs `hidden` when it isn't shown anymore, as long as the subscription is
/// kept.
#[cfg(feature = "launcher")]
pub fn on_hidden(
    window: &mut Window,
    cx: &mut App,
    hidden: impl Fn(&mut Window, &mut App) + 'static,
) -> Subscription {
    window.observe_global::<Shown>(cx, move |window, cx| {
        if !is_shown(cx) {
            hidden(window, cx);
        }
    })
}

#[cfg(feature = "launcher")]
pub fn observe<V: 'static>(
    cx: &mut Context<V>,
    changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
) {
    cx.observe_global::<Shown>(changed).detach();
}

#[cfg(feature = "launcher")]
pub fn observe_in<V: 'static>(
    window: &Window,
    cx: &mut Context<V>,
    changed: impl FnMut(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    cx.observe_global_in::<Shown>(window, changed).detach();
}
