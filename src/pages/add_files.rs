//! Files that are dropped on the window or picked: mods, resource packs,
//! shaders, data packs and worlds for the [`Target`] that is open, and modpacks
//! and Prism Launcher's instances, which become ones of Quadrant's.
//!
//! [`look`] finds out what each is. One known mod is then added at once. Of
//! others [`found`] asks which to add, and [`import`] what a modpack is called.
//! [`op`] does it.
//!
//! [`AddFiles`] is drawn over the whole window while files are dragged over it
//! and looked at. There is one, so that a page can start it from a menu.

use std::path::{Path, PathBuf};

use gpui::{
    App, AppContext as _, Context, Entity, ExternalPaths, FocusHandle, FontWeight, Global,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, PathPromptOptions,
    Render, SharedString, Styled as _, Task, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, v_flex};
use quadrant_core::give_up::GiveUp;

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_count, t_with},
    motion::{FADE, Ramp},
    ops::{Ended, InFlight},
    pages::{dialog_choice, target::Target},
    snackbar::{self, SnackbarKind},
    theme::{self, Tone, mix},
    widgets,
};

mod found;
mod import;
mod look;
mod op;

use look::{Becomes, Looked, Place};
use op::{Add, Chosen};

pub struct AddFiles {
    veil: Veil,
    is_up: bool,
    shown: Ramp,
    /// Where a drop goes now.
    target: Option<Target>,
    /// While files are looked at. Dropping it ends that.
    looking: Option<Task<()>>,
    focus: FocusHandle,
    /// What had it before the veil.
    focused: Option<FocusHandle>,
}

/// What it says.
#[derive(Clone, Default, PartialEq)]
struct Veil {
    title: SharedString,
    hint: Option<SharedString>,
}

struct GlobalAddFiles(Entity<AddFiles>);

impl Global for GlobalAddFiles {}

/// Has a view do `then` whenever files were added, or couldn't all be.
pub fn on_added<V: 'static>(cx: &mut Context<V>, then: impl Fn(&mut V, &mut Context<V>) + 'static) {
    let ops = InFlight::<Add>::global(cx);
    cx.subscribe(&ops, move |this, _, _: &Ended<Add>, cx| then(this, cx))
        .detach();
}

/// The one there is, for the window to draw over its page.
pub fn view(cx: &mut App) -> Entity<AddFiles> {
    if let Some(view) = cx.try_global::<GlobalAddFiles>() {
        return view.0.clone();
    }
    let view = cx.new(|cx| AddFiles {
        veil: Veil::default(),
        is_up: false,
        shown: Ramp::default(),
        target: None,
        looking: None,
        focus: cx.focus_handle(),
        focused: None,
    });
    cx.set_global(GlobalAddFiles(view.clone()));
    view
}

/// Has the user pick files to add to `target`, or to whatever is chosen then.
pub fn choose(target: Option<Target>, window: &mut Window, cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: None,
    });
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let chosen = dialog_choice(chosen.await);
        let _ = handle.update(cx, |_, window, cx| match chosen {
            Ok(Some(paths)) => add(paths, target, window, cx),
            Ok(None) => {}
            Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
        });
    })
    .detach();
}

/// Looks at the files and adds them to `target`, or asks what to do with them.
pub fn add(paths: Vec<PathBuf>, target: Option<Target>, window: &mut Window, cx: &mut App) {
    view(cx).update(cx, |this, cx| this.look(paths, target, window, cx));
}

impl AddFiles {
    /// Files are dragged over the window, which shows `target`.
    pub fn dragged_over(
        &mut self,
        paths: &[PathBuf],
        target: Option<Target>,
        cx: &mut Context<Self>,
    ) {
        if self.looking.is_some() {
            return;
        }
        let veil = Veil::over(paths, target.as_ref(), cx);
        self.target = target;
        if !self.is_up || veil != self.veil {
            self.veil = veil;
            self.is_up = true;
            cx.notify();
        }
    }

    /// They left the window again.
    pub fn left(&mut self, cx: &mut Context<Self>) {
        if self.is_up && self.looking.is_none() {
            self.is_up = false;
            cx.notify();
        }
    }

    fn look(
        &mut self,
        paths: Vec<PathBuf>,
        target: Option<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() || self.looking.is_some() {
            return self.left(cx);
        }
        let asks_where = target.is_none();
        let place = Place::new(target.or_else(|| Target::usual(cx)), cx);
        self.veil = Veil {
            title: t_count("filesLooking", paths.len(), &[]),
            hint: None,
        };
        self.is_up = true;
        self.focused = window.focused(cx);
        self.focus.focus(window, cx);
        let task = Backend::global(cx).run(cx, {
            let (place, paths) = (place.clone(), paths.clone());
            |host| place.look(host, paths)
        });
        self.looking = Some(cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.end(window, cx);
                match result {
                    Ok(looked) => ask(paths, place, asks_where, looked, window, cx),
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
            });
        }));
        cx.notify();
    }

    fn end(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.looking = None;
        self.is_up = false;
        if self.focus.is_focused(window)
            && let Some(focused) = self.focused.take()
        {
            focused.focus(window, cx);
        }
        cx.notify();
    }
}

/// Adds what needs no question, and asks about the rest.
fn ask(
    paths: Vec<PathBuf>,
    place: Place,
    asks_where: bool,
    looked: Looked,
    window: &mut Window,
    cx: &mut App,
) {
    let mut items = looked.items.iter();
    if !items.any(look::Item::can_be_added) {
        let reason = match &looked.items[..] {
            [item] => item.note.clone(),
            _ => t("filesNone"),
        };
        return snackbar::show(cx, SnackbarKind::Error, reason);
    }
    let [item] = &looked.items[..] else {
        return found::open(paths, place, asks_where, looked, window, cx);
    };
    match &item.becomes {
        Becomes::Modpack(pack) => {
            import::open(import::Source::Modpack(pack.clone()), window, cx);
        }
        Becomes::Instance => {
            import::open(
                import::Source::Instance(Box::new(item.file.clone())),
                window,
                cx,
            );
        }
        Becomes::Part if item.goes_without_saying() && !asks_where => {
            let chosen = Chosen {
                parts: vec![item.file.clone()],
                ..Chosen::default()
            };
            let add = Add::new(place.target, chosen, GiveUp::default(), window);
            InFlight::start(add, cx);
        }
        _ => found::open(paths, place, asks_where, looked, window, cx),
    }
}

impl Veil {
    fn over(paths: &[PathBuf], target: Option<&Target>, cx: &mut App) -> Self {
        let is_pack = |path: &PathBuf| {
            let extension = Path::extension(path);
            extension.is_some_and(|extension| extension.eq_ignore_ascii_case("mrpack"))
        };
        if !paths.is_empty() && paths.iter().all(is_pack) {
            return Self {
                title: t("filesDropImport"),
                hint: None,
            };
        }
        let title = match target {
            Some(target) => t_with("filesDropTo", &[("name", target.name())]),
            None => t("filesDrop"),
        };
        let kinds = match (target, crate::launcher::is_shown(cx)) {
            (None, _) => "filesKindsAndPacks",
            (Some(_), true) => "filesKindsAndWorlds",
            (Some(_), false) => "filesKinds",
        };
        Self {
            title,
            hint: Some(t(kinds)),
        }
    }
}

impl Render for AddFiles {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let share = self.shown.toward(self.is_up, FADE, window, cx);
        if share == 0. && !self.is_up {
            return div().into_any_element();
        }
        let p = theme::palette();
        let is_looking = self.looking.is_some();
        let mark = if is_looking {
            widgets::spinner().into_any_element()
        } else {
            Icon::new(MdIcon::Add)
                .size(rems(4.))
                .text_color(p.positive)
                .into_any_element()
        };
        let text = v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_4()
            .px_8()
            .text_center()
            .rounded(theme::radius_card())
            .border_2()
            .map(|this| match is_looking {
                true => this.border_color(gpui::transparent_black()),
                false => this.border_dashed().border_color(p.positive),
            })
            // The same height for both, so that the title stays in its place.
            .child(
                div()
                    .h(rems(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(mark),
            )
            .child(
                widgets::heading(self.veil.title.clone())
                    .text_3xl()
                    .font_weight(FontWeight::BLACK),
            )
            .child(
                div()
                    .h_6()
                    .text_color(p.text_muted)
                    .children(self.veil.hint.clone())
                    .when(is_looking, |this| {
                        this.child(
                            widgets::pill_button(
                                "files-cancel",
                                Tone::Neutral,
                                t("cancel"),
                                None,
                                cx,
                            )
                            .debug_selector(|| "files-cancel".into())
                            .on_click(cx.listener(|this, _, window, cx| this.end(window, cx))),
                        )
                    }),
            );
        let fill = mix(p.page, p.positive, 0.12);
        let veil = div()
            .id("add-files")
            .debug_selector(|| "add-files".into())
            .absolute()
            .inset_0()
            .p_6()
            .bg(gpui::Rgba { a: 0.96, ..fill })
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" && this.looking.is_some() {
                    this.end(window, cx);
                }
            }))
            // The platform doesn't always say that the files left.
            .on_mouse_move(cx.listener(|this, _, _, cx| {
                if !cx.has_active_drag() {
                    this.left(cx);
                }
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let target = this.target.take();
                this.look(paths.paths().to_vec(), target, window, cx);
            }))
            .on_file_drop_exit(cx.listener(|this, _, _, cx| this.left(cx)))
            .child(text);
        FADE.at(share)
            .reachable(self.is_up)
            .apply(veil)
            .into_any_element()
    }
}

#[cfg(test)]
mod tests;
