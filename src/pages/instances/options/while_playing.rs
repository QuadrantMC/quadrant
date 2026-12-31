//! What Quadrant does while the game runs.

use gpui::{Context, Div, IntoElement as _, StatefulInteractiveElement as _, Window};
use quadrant_core::models::WhilePlaying;

use super::{OptionsForm, on_pick};
use crate::{
    i18n::t,
    instances::Group,
    pages::instances::ui,
    while_playing,
    widgets::{Choice, Picker},
};

fn title(what: WhilePlaying) -> &'static str {
    match what {
        WhilePlaying::Stay => "whilePlayingStay",
        WhilePlaying::Tray => "whilePlayingTray",
        WhilePlaying::Quit => "whilePlayingQuit",
    }
}

/// The same as a sentence.
pub fn summary(what: WhilePlaying) -> &'static str {
    match what {
        WhilePlaying::Stay => "quadrantStays",
        WhilePlaying::Tray => "quadrantWaits",
        WhilePlaying::Quit => "quadrantQuits",
    }
}

pub fn picker(window: &mut Window, cx: &mut Context<OptionsForm>) -> Picker<WhilePlaying> {
    let mut choices = vec![WhilePlaying::Stay, WhilePlaying::Tray];
    if !while_playing::is_flatpak() {
        choices.push(WhilePlaying::Quit);
    }
    let choices = choices
        .into_iter()
        .map(|what| Choice::translated(title(what), what));
    let pick = on_pick(cx, |form, what, cx| {
        form.change(
            Group::WhilePlaying,
            |options| options.while_playing = Some(what),
            cx,
        )
    });
    Picker::new(choices.collect(), &WhilePlaying::Stay, pick, window, cx)
}

impl OptionsForm {
    pub(super) fn fill_while_playing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let what = self.own.while_playing.unwrap_or_default();
        self.while_playing.select(&what, window, cx);
    }

    pub(super) fn render_while_playing(&self, cx: &mut Context<Self>) -> Div {
        let quits = self.own.while_playing == Some(WhilePlaying::Quit);
        let style = self.style();
        let hint = quits.then(|| style.hint(t("whilePlayingQuitHint")));
        let picker = style.picker("while-playing", &self.while_playing);
        let what = match style {
            ui::Style::Cards => "Quadrant".into(),
            ui::Style::Settings => t("optionsWhilePlaying"),
        };
        let opens = self.own.open_log == Some(true);
        let label = t("openLogOnStart");
        let log = style
            .switch("opens-log", label.clone(), opens)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change(
                    Group::WhilePlaying,
                    |options| options.open_log = Some(!opens),
                    cx,
                )
            }));
        let rows = [style.row(what, hint, picker), style.row(label, None, log)];
        style.stack(rows.map(Div::into_any_element))
    }
}
