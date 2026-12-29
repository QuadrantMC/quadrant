//! The app's snackbar: one message at a time, bottom left, replaced by the
//! next and hidden after a timeout or by its clear button.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, App, AppContext as _, Context, ElementId, Entity, FontWeight,
    Global, IntoElement, ParentElement as _, Render, Rgba, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, h_flex};

use crate::{
    assets::MdIcon,
    theme::{self, Palette, Tone},
    widgets::{self, Round},
};

mod history;

use history::History;
pub use history::HistoryEntry;

/// How long a snackbar stays up, unless its [`Snack`] says otherwise.
pub const TIMEOUT: Duration = Duration::from_millis(5000);
/// The entrance: opacity 0 to 1 while rising 24px into place.
pub const ENTER: Duration = Duration::from_millis(300);
const ENTER_RISE: f32 = 24.;

/// What a snackbar reports, which picks its colour and icon.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SnackbarKind {
    /// `bg-slate-700`, as for an export in progress.
    Neutral,
    /// `bg-emerald-600` with a check mark.
    Success,
    /// `bg-emerald-600` without one, as a saved modpack is confirmed.
    Saved,
    /// `bg-emerald-600` with a delete icon and no text, as a deleted
    /// modpack is confirmed.
    Deleted,
    /// `bg-red-700`, for a failure.
    Error,
    /// `bg-amber-600`, as for a sync update that was held back or couldn't be
    /// verified.
    Warning,
}

impl SnackbarKind {
    /// The icon drawn before the message.
    pub fn icon(self) -> Option<MdIcon> {
        match self {
            Self::Success => Some(MdIcon::Check),
            Self::Deleted => Some(MdIcon::Delete),
            Self::Saved | Self::Neutral | Self::Error | Self::Warning => None,
        }
    }

    /// The fill and the text's colour.
    fn colors(self, p: &Palette) -> (Rgba, Rgba) {
        match self {
            Self::Neutral => (p.control, p.text),
            Self::Success | Self::Saved | Self::Deleted => (p.positive, p.on_positive),
            Self::Error => (p.destructive_hover, p.on_danger),
            Self::Warning => (p.caution, p.on_accent),
        }
    }
}

/// What a snackbar says.
#[derive(Clone, PartialEq, Debug)]
pub enum Message {
    Text(SharedString),
    /// The export's "Export [archive] 42%", which carries its own icon in
    /// place of the kind's.
    Export {
        percent: u8,
    },
}

impl From<SharedString> for Message {
    fn from(text: SharedString) -> Self {
        Self::Text(text)
    }
}

impl From<&'static str> for Message {
    fn from(text: &'static str) -> Self {
        Self::Text(text.into())
    }
}

impl From<String> for Message {
    fn from(text: String) -> Self {
        Self::Text(text.into())
    }
}

/// The box a snackbar is drawn in, here and in the notifications panel's
/// history: `p-4 rounded-4xl font-bold` on the kind's colour.
pub fn surface(kind: SnackbarKind) -> gpui::Div {
    let (fill, text) = kind.colors(theme::palette());
    div()
        .p_4()
        .rounded(theme::radius_card())
        .bg(fill)
        .text_color(text)
        .font_weight(FontWeight::BOLD)
}

/// A snackbar's icon and words, as the snackbar and the notifications
/// panel's history both draw them.
pub fn content(kind: SnackbarKind, message: &Message) -> gpui::Div {
    let row = div().flex().min_w_0();
    match message {
        Message::Text(text) => row
            .when_some(kind.icon(), |this, icon| {
                this.child(Icon::new(icon).size_5().mx_2().flex_shrink_0())
            })
            .child(div().min_w_0().child(text.clone())),
        Message::Export { percent } => row
            .items_center()
            .child(crate::i18n::t("export"))
            .child(Icon::new(MdIcon::Archive).size_6().mx_2().flex_shrink_0())
            .child(format!("{percent}%")),
    }
}

/// One snackbar to put up.
#[derive(Clone, PartialEq, Debug)]
pub struct Snack {
    pub kind: SnackbarKind,
    pub message: Message,
    pub timeout: Duration,
    /// Whether the notifications panel lists it.
    pub remember: bool,
}

#[derive(Clone, PartialEq, Debug)]
struct Shown {
    kind: SnackbarKind,
    message: Message,
}

/// The window's snackbar. Every `show` starts a new generation, so the timer
/// of a replaced snackbar cannot hide the one that replaced it.
pub struct Snackbar {
    shown: Option<Shown>,
    generation: u64,
    history: History,
}

impl Snackbar {
    fn new() -> Self {
        Self {
            shown: None,
            generation: 0,
            history: History::default(),
        }
    }

    /// The snackbars shown lately, oldest first.
    pub fn history(&self) -> &[HistoryEntry] {
        self.history.entries()
    }

    pub fn clear_history(&mut self, cx: &mut Context<Self>) {
        self.history.clear();
        cx.notify();
    }

    /// Lists `snackbars` as if they had been shown, for screenshots.
    #[cfg(feature = "screenshot")]
    pub fn preview_history(&mut self, snackbars: &[(SnackbarKind, &str)], cx: &mut Context<Self>) {
        self.history.clear();
        for (kind, message) in snackbars {
            self.history
                .record(*kind, Message::from(message.to_string()));
        }
        cx.notify();
    }

    /// Replaces whatever is up and returns the new snackbar's generation.
    fn replace(&mut self, kind: SnackbarKind, message: Message) -> u64 {
        self.generation += 1;
        self.shown = Some(Shown { kind, message });
        self.generation
    }

    /// Updates an export snackbar that is up with a newer percentage in place
    /// and returns whether it did. The generation stays, so the entrance
    /// doesn't play again and the timer already running still hides it.
    fn update_export(&mut self, kind: SnackbarKind, message: &Message) -> bool {
        match (&mut self.shown, message) {
            (
                Some(Shown {
                    kind: shown_kind,
                    message: shown @ Message::Export { .. },
                }),
                Message::Export { .. },
            ) if *shown_kind == kind => {
                *shown = message.clone();
                true
            }
            _ => false,
        }
    }

    /// Hides the snackbar; returns whether one was up.
    fn hide(&mut self) -> bool {
        self.shown.take().is_some()
    }

    /// Hides the snackbar if it is still the one from `generation`.
    fn expire(&mut self, generation: u64) -> bool {
        generation == self.generation && self.hide()
    }
}

struct GlobalSnackbar(Entity<Snackbar>);

impl Global for GlobalSnackbar {}

/// Creates the app's snackbar. Call once at startup, before `show` or `view`.
pub fn install(cx: &mut App) {
    let snackbar = cx.new(|_| Snackbar::new());
    cx.set_global(GlobalSnackbar(snackbar));
}

/// The snackbar view, for the root to draw over the page.
pub fn view(cx: &App) -> Entity<Snackbar> {
    cx.global::<GlobalSnackbar>().0.clone()
}

/// What the snackbar that is up says.
#[cfg(test)]
pub fn text(cx: &App) -> Option<SharedString> {
    match &view(cx).read(cx).shown.as_ref()?.message {
        Message::Text(text) => Some(text.clone()),
        Message::Export { .. } => None,
    }
}

/// Shows `message`, replacing the current snackbar, and hides it after the
/// timeout. The notifications panel remembers it.
pub fn show(cx: &mut App, kind: SnackbarKind, message: impl Into<SharedString>) {
    present(
        cx,
        Snack {
            kind,
            message: Message::Text(message.into()),
            timeout: TIMEOUT,
            remember: true,
        },
    );
}

/// An amber one that stays longer, for what the user may not have looked at.
pub fn warning(text: SharedString) -> Snack {
    Snack {
        kind: SnackbarKind::Warning,
        message: Message::Text(text),
        timeout: Duration::from_millis(15_000),
        remember: true,
    }
}

/// Puts `snack` up in place of the current snackbar until its timeout.
pub fn present(cx: &mut App, snack: Snack) {
    let Snack {
        kind,
        message,
        timeout,
        remember,
    } = snack;
    let snackbar = view(cx);
    let generation = snackbar.update(cx, |snackbar, cx| {
        if remember {
            snackbar.history.record(kind, message.clone());
        }
        cx.notify();
        (!snackbar.update_export(kind, &message)).then(|| snackbar.replace(kind, message))
    });
    let Some(generation) = generation else {
        return;
    };
    cx.spawn(async move |cx| {
        cx.background_executor().timer(timeout).await;
        snackbar.update(cx, |snackbar, cx| {
            if snackbar.expire(generation) {
                cx.notify();
            }
        });
    })
    .detach();
}

impl Render for Snackbar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(Shown { kind, message }) = self.shown.clone() else {
            return div().absolute().into_any_element();
        };
        let rem = window.rem_size();
        // `bottom-8 left-8 max-w-[min(36rem,calc(100vw-4rem))]`
        let bottom = rems(2.) * rem;
        let max_width = (rems(36.) * rem).min(window.viewport_size().width - rems(4.) * rem);
        surface(kind)
            .absolute()
            .left_8()
            .max_w(max_width)
            .child(
                h_flex().gap_3().child(content(kind, &message)).child(
                    widgets::round_button(
                        "snackbar-clear",
                        Tone::Scrim,
                        MdIcon::Clear,
                        Round::Window,
                        cx,
                    )
                    .flex_shrink_0()
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.hide() {
                            cx.notify();
                        }
                    })),
                ),
            )
            .with_animation(
                ElementId::NamedInteger("snackbar".into(), self.generation),
                Animation::new(ENTER).with_easing(gpui::ease_out_quint()),
                move |this, delta| {
                    this.opacity(delta)
                        .bottom(bottom - px(ENTER_RISE * (1. - delta)))
                },
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_snackbar_replaces_the_current_one() {
        let mut snackbar = Snackbar::new();
        snackbar.replace(SnackbarKind::Error, Message::from("first"));
        snackbar.replace(SnackbarKind::Success, Message::from("second"));
        assert_eq!(
            snackbar.shown,
            Some(Shown {
                kind: SnackbarKind::Success,
                message: Message::from("second"),
            })
        );
    }

    #[test]
    fn a_replaced_snackbars_timer_leaves_its_successor_up() {
        let mut snackbar = Snackbar::new();
        let first = snackbar.replace(SnackbarKind::Success, Message::from("first"));
        let second = snackbar.replace(SnackbarKind::Success, Message::from("second"));
        assert!(!snackbar.expire(first));
        assert!(snackbar.shown.is_some());
        assert!(snackbar.expire(second));
        assert_eq!(snackbar.shown, None);
    }

    #[test]
    fn export_progress_updates_the_snackbar_without_a_new_generation() {
        let mut snackbar = Snackbar::new();
        let export = |percent| Message::Export { percent };
        let generation = snackbar.replace(SnackbarKind::Neutral, export(10));
        assert!(snackbar.update_export(SnackbarKind::Neutral, &export(40)));
        assert_eq!(snackbar.generation, generation);
        assert_eq!(snackbar.shown.as_ref().unwrap().message, export(40));
        // Finishing is a snackbar of its own, and so is any other message.
        assert!(!snackbar.update_export(SnackbarKind::Success, &export(100)));
        assert!(!snackbar.update_export(SnackbarKind::Neutral, &Message::from("text")));
        snackbar.replace(SnackbarKind::Error, Message::from("text"));
        assert!(!snackbar.update_export(SnackbarKind::Neutral, &export(50)));
    }

    #[test]
    fn a_timer_after_dismissal_changes_nothing() {
        let mut snackbar = Snackbar::new();
        let generation = snackbar.replace(SnackbarKind::Neutral, Message::from("event"));
        assert!(snackbar.hide());
        assert!(!snackbar.expire(generation));
    }

    #[test]
    fn snackbar_kinds_use_the_desktop_apps_colors() {
        let fill = |kind: SnackbarKind| kind.colors(&theme::QUADRANT).0;
        // bg-slate-700, bg-emerald-600, bg-red-700, bg-amber-600
        assert_eq!(fill(SnackbarKind::Neutral), gpui::rgb(0x334155));
        assert_eq!(fill(SnackbarKind::Success), gpui::rgb(0x059669));
        assert_eq!(fill(SnackbarKind::Error), gpui::rgb(0xb91c1c));
        assert_eq!(fill(SnackbarKind::Warning), gpui::rgb(0xd97706));
    }

    #[test]
    fn only_success_carries_a_check_mark_and_delete_its_own_icon() {
        assert_eq!(SnackbarKind::Success.icon(), Some(MdIcon::Check));
        assert_eq!(SnackbarKind::Error.icon(), None);
        assert_eq!(SnackbarKind::Saved.icon(), None);
        assert_eq!(SnackbarKind::Deleted.icon(), Some(MdIcon::Delete));
        assert_eq!(SnackbarKind::Neutral.icon(), None);
    }
}
