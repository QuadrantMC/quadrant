//! Whether friends are shown, and playing together with them. The host decides
//! both; the views ask here, and [`observe_in`] a change. [`friends`] has the
//! friends and what can be done with them, and [`person`] how one is drawn.

use gpui::{App, Context, Global, Subscription, Window};

use crate::backend::Backend;

pub mod friends;
pub mod person;
#[cfg(any(test, feature = "screenshot"))]
pub mod samples;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Shown {
    friends: bool,
    #[cfg(feature = "launcher")]
    play_together: bool,
}

impl Global for Shown {}

/// Takes over what the host says now.
pub fn follow_host(cx: &mut App) {
    let host = Backend::global(cx);
    let shown = Shown {
        friends: host.shows_social(),
        #[cfg(feature = "launcher")]
        play_together: host.shows_play_together(),
    };
    if cx.try_global::<Shown>() != Some(&shown) {
        cx.set_global(shown);
    }
}

pub fn is_shown(cx: &App) -> bool {
    cx.try_global::<Shown>().is_some_and(|shown| shown.friends)
}

/// Whether the user can let friends into a world and go into theirs.
pub fn can_play_together(cx: &App) -> bool {
    #[cfg(feature = "launcher")]
    let can = cx
        .try_global::<Shown>()
        .is_some_and(|shown| shown.play_together);
    #[cfg(not(feature = "launcher"))]
    let can = {
        let _ = cx;
        false
    };
    can
}

/// Runs `hidden` when `is_shown` doesn't hold anymore, as long as the
/// subscription is kept.
pub fn on_hidden(
    is_shown: fn(&App) -> bool,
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

pub fn observe<V: 'static>(
    cx: &mut Context<V>,
    changed: impl FnMut(&mut V, &mut Context<V>) + 'static,
) {
    cx.observe_global::<Shown>(changed).detach();
}

pub fn observe_in<V: 'static>(
    window: &Window,
    cx: &mut Context<V>,
    changed: impl FnMut(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    cx.observe_global_in::<Shown>(window, changed).detach();
}
