//! Finding the mod that breaks a game, by playing with some of them at a time
//! (feature `launcher`). The host keeps the search and the temporary game that
//! its rounds are played in; [`Instances`] has what it says.
//!
//! [`open`] shows a search in a dialog, or what one would do. It can be closed at
//! any time, also while a round is played: [`strip`] leads back to it from the
//! entry of the game, and [`round_ended`] from wherever the user is.

mod op;
#[cfg(any(test, feature = "screenshot"))]
pub mod samples;
mod start;
#[cfg(test)]
mod tests;
mod view;
mod words;

use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Styled as _, Window, div,
};
use gpui_component::{WindowExt as _, h_flex};
use quadrant_host::launcher::{InstanceInfo, InstanceState, SearchInfo};

use self::view::{SearchView, is_open};
use crate::{
    backend::Backend,
    dialog::{Ask, Ready},
    i18n::{t, t_with},
    instances::Instances,
    pages::muted,
    sign_in,
    snackbar::{self, Action, Message, Snack, SnackbarKind},
    theme::Tone,
    widgets,
};

/// Whether it can have mods to search among.
pub fn is_for(info: &InstanceInfo) -> bool {
    info.instance.loader.is_some()
}

/// Shows the search among the mods of the instance `id`, or offers to begin one.
pub fn open(id: String, window: &mut Window, cx: &mut App) {
    if sign_in::asks_first(window, cx) || is_open(&id, cx) {
        return;
    }
    let instances = Instances::global(cx);
    match instances.read(cx).search_of(&id) {
        Some(search) => {
            // What it found can have been changed elsewhere.
            if search.search.rounds.search().verdict().is_some() {
                Instances::changed(cx);
            }
            show(id, window, cx)
        }
        None => {
            let title = title(&id, cx);
            start::ask(id, title, window, cx)
        }
    }
}

fn title(id: &str, cx: &mut App) -> SharedString {
    let name = Instances::global(cx).read(cx).name_of(id);
    let name = name.unwrap_or_else(|| id.to_string());
    t_with("brokenModTitle", &[("name", &name)])
}

/// Shows the search that there is.
fn show(id: String, window: &mut Window, cx: &mut App) {
    let title = title(&id, cx);
    let view = cx.new(|cx| SearchView::new(id, cx));
    let (cancelled, confirmed) = (view.clone(), view.clone());
    Ask::reading(title)
        .of_launcher()
        .on_cancel(move |_, cx| cancelled.update(cx, |view, _| view.closed()))
        .open_form(
            move |_, _| view.clone(),
            |_| Ready::Yes,
            move |id, window, cx| {
                confirmed.update(cx, |view, _| view.closed());
                window.close_dialog_by_id(id, cx);
            },
            window,
            cx,
        );
}

/// On the entry of the instance `id`, while its mods are searched: how far that
/// is, and the way back to it.
pub fn strip(id: &str, cx: &mut App) -> Option<AnyElement> {
    let instances = Instances::global(cx);
    let text = words::progress(instances.read(cx).search_of(id)?);
    let id = id.to_string();
    let label = t("brokenModGoOn");
    let button = widgets::small_pill_button("go-on-searching", Tone::Control, label, None, cx)
        .debug_selector(|| "go-on-searching".into())
        .on_click(move |_, window, cx| open(id.clone(), window, cx));
    let strip = h_flex()
        .w_full()
        .flex_wrap()
        .justify_between()
        .gap_x_4()
        .gap_y_2()
        .child(div().min_w_0().child(muted(text)))
        .child(button);
    Some(strip.into_any_element())
}

/// Finds out what follows from the round that just ended in the search among the
/// mods of `id`, and says so unless the user looks at it already.
pub fn round_ended(id: String, cx: &mut App) {
    let task = Backend::global(cx).run(cx, {
        let id = id.clone();
        |host| async move { host.launcher().search_of(&id) }
    });
    cx.spawn(async move |cx| {
        let search = task.await;
        cx.update(|cx| match search {
            Ok(search) => {
                let now = search.clone();
                Instances::global(cx).update(cx, |it, cx| it.searched(&id, now, cx));
                if let Some(search) = search.filter(|_| !is_open(&id, cx)) {
                    tell(&search, cx);
                }
            }
            Err(error) => {
                log::warn!("Can't read the search among the mods of {id:?}: {error:#}");
                Instances::changed(cx);
            }
        });
    })
    .detach();
}

fn tell(search: &SearchInfo, cx: &mut App) {
    // The user may have begun the next one.
    if search.state != InstanceState::Idle {
        return;
    }
    let id = search.of.clone();
    let name = Instances::global(cx).read(cx).name_of(&id);
    let snack = Snack {
        kind: SnackbarKind::Neutral,
        message: Message::Text(words::after_round(search, &name.unwrap_or_default())),
        timeout: Duration::from_secs(15),
        remember: true,
    };
    let go_on = Action::new("brokenModGoOn", move |window, cx| {
        open(id.clone(), window, cx)
    });
    snackbar::put_up(cx, snack, vec![go_on]);
}
