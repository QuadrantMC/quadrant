//! Whether the launcher is shown: the Instances page, Play, the Minecraft
//! account and their settings (feature `launcher`). The host decides that; the
//! views ask here, and [`observe`] a change.

use gpui::{App, Global};
#[cfg(feature = "launcher")]
use gpui::{Context, Window};

use crate::backend::Backend;

struct Shown(bool);

impl Global for Shown {}

/// Takes over what the host says now.
pub fn follow_host(cx: &mut App) {
    let shown = Backend::global(cx).shows_launcher();
    if cx.try_global::<Shown>().is_none_or(|last| last.0 != shown) {
        cx.set_global(Shown(shown));
    }
}

pub fn is_shown(cx: &App) -> bool {
    cx.try_global::<Shown>().is_some_and(|shown| shown.0)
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
