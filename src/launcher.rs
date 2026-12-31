//! Whether the launcher is shown: the Play page in place of Apply, the Minecraft
//! account and their settings (feature `launcher`), and whether it waits for
//! somebody to sign in. The host decides both; the views ask here, and
//! [`observe`] a change.

#[cfg(feature = "launcher")]
use gpui::Context;
use gpui::{App, Global, Subscription, Window};
#[cfg(feature = "launcher")]
use quadrant_core::events::LauncherAccess;

#[cfg(feature = "launcher")]
use crate::backend::Backend;

/// What there is of the launcher.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Shown {
    is_shown: bool,
    #[cfg(feature = "launcher")]
    needs_sign_in: bool,
}

impl Global for Shown {}

/// Takes over what the host says now.
pub fn follow_host(cx: &mut App) {
    #[cfg(feature = "launcher")]
    show(Backend::global(cx).launcher_access(), cx);
    #[cfg(not(feature = "launcher"))]
    let _ = cx;
}

/// Shows the launcher as a host with this `access` has it. Pictures call it
/// too.
#[cfg(feature = "launcher")]
pub fn show(access: LauncherAccess, cx: &mut App) {
    let shown = Shown {
        is_shown: access.is_shown(),
        needs_sign_in: access == LauncherAccess::NeedsQuadrantId,
    };
    if cx.try_global::<Shown>() != Some(&shown) {
        cx.set_global(shown);
    }
}

pub fn is_shown(cx: &App) -> bool {
    cx.try_global::<Shown>().is_some_and(|shown| shown.is_shown)
}

/// Whether it is shown and plays games and makes instances, too.
pub fn can_play(cx: &App) -> bool {
    #[cfg(feature = "launcher")]
    if needs_sign_in(cx) {
        return false;
    }
    is_shown(cx)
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

/// Runs `hidden` when it isn't shown anymore, as long as the subscription is
/// kept.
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
