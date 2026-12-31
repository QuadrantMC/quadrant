//! What Quadrant does while the game runs.

use gpui::{
    Context, Div, InteractiveElement as _, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window,
};
use gpui_component::v_flex;
use quadrant_core::models::WhilePlaying;

use super::{OptionsForm, on_pick};
use crate::{
    i18n::t,
    instances::Group,
    pages::instances::ui,
    while_playing, widgets,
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
        let hint = quits.then(|| widgets::hint(t("whilePlayingQuitHint")));
        let picker = self.while_playing.field();
        let opens = self.own.open_log == Some(true);
        let label = t("openLogOnStart");
        let log = ui::switch("opens-log", label.clone(), opens).on_click(cx.listener(
            move |this, _, _, cx| {
                this.change(
                    Group::WhilePlaying,
                    |options| options.open_log = Some(!opens),
                    cx,
                )
            },
        ));
        v_flex()
            .gap_3()
            .child(ui::row(
                "Quadrant".into(),
                hint,
                ui::wide(picker.debug_selector(|| "while-playing".into())),
            ))
            .child(ui::row(label, None, log))
    }
}
