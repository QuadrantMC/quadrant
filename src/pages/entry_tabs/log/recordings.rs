//! The recordings that Java made of an instance's starts.

use std::path::PathBuf;

use chrono::DateTime;
use gpui::{
    App, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    div, rems,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::launcher::recording::Recorded;

use super::{op::Op, runs::when};
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{Ask, Ready, text},
    i18n::{t, t_with},
    loadable::{Loadable, Reload},
    ops::{Ended, InFlight},
    pages::{installed_content::format_size, muted},
    theme::{self, Tone},
    widgets::{self, Round},
};

pub fn open(id: String, window: &mut Window, cx: &mut App) {
    let list = cx.new(|cx| Recordings::new(id, cx));
    Ask::new(t("recordings"), t("missingDone"))
        .of_launcher()
        .open_form(
            move |_, _| list.clone(),
            |_| Ready::Yes,
            |id, window, cx| window.close_dialog_by_id(id, cx),
            window,
            cx,
        );
}

pub struct Recordings {
    id: String,
    found: Loadable<Vec<Recorded>>,
    reading: Reload,
}

impl Recordings {
    fn new(id: String, cx: &mut Context<Self>) -> Self {
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
            if matches!(ended.op, Op::DeleteRecording { .. }) {
                this.read(cx);
            }
        })
        .detach();
        let mut this = Self {
            id,
            found: Loadable::Loading,
            reading: Reload::default(),
        };
        this.read(cx);
        this
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let id = self.id.clone();
        let task =
            Backend::global(cx).run(cx, |host| async move { host.launcher().recordings(&id) });
        self.reading.start(cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                this.found = Loadable::from_result(found);
                cx.notify();
            });
        }));
    }

    fn row(&self, nth: usize, recorded: &Recorded, cx: &App) -> impl IntoElement + use<> {
        let deletes = InFlight::<Op>::is_any(
            cx,
            |op| matches!(op, Op::DeleteRecording { recording, .. } if *recording == recorded.path),
        );
        let made = when(DateTime::from(recorded.made));
        let shown = recorded.path.clone();
        let show = widgets::round_button(
            ("show-recording", nth),
            Tone::Control,
            MdIcon::Folder,
            Round::Step,
            cx,
        )
        .debug_selector(move || format!("show-recording-{nth}"))
        .accessibility_label(t_with("showInFolderOf", &[("name", &made)]))
        .tooltip(t("showInFolder"))
        .on_click(move |_, _, cx| cx.reveal_path(&shown));
        let (id, recording, date) = (self.id.clone(), recorded.path.clone(), made.clone());
        let delete = widgets::round_button(
            ("delete-recording", nth),
            Tone::Control,
            MdIcon::Delete,
            Round::Step,
            cx,
        )
        .debug_selector(move || format!("delete-recording-{nth}"))
        .loading(deletes)
        .accessibility_label(t_with("deleteRecordingOf", &[("name", &made)]))
        .tooltip(t("delete"))
        .on_click(move |_, window, cx| {
            ask_delete(id.clone(), recording.clone(), date.clone(), window, cx)
        });
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(div().font_weight(FontWeight::BOLD).child(made))
            .child(muted(format_size(recorded.bytes)));
        h_flex()
            .h(rems(3.5))
            .flex_shrink_0()
            .gap_2()
            .child(words)
            .child(show)
            .child(delete)
    }
}

fn ask_delete(
    id: String,
    recording: PathBuf,
    made: SharedString,
    window: &mut Window,
    cx: &mut App,
) {
    let title = t_with("deleteRecordingTitle", &[("date", &made)]);
    let op = Op::DeleteRecording { id, recording };
    Ask::destructive(title, t("delete")).of_launcher().open(
        text(t("deleteRecordingText")),
        move |_, cx| {
            InFlight::start(op, cx);
        },
        window,
        cx,
    );
}

impl Render for Recordings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = match &self.found {
            Loadable::Failed(error) => div()
                .text_color(theme::palette().text_danger)
                .child(error.clone())
                .into_any_element(),
            Loadable::Ready(found) if found.is_empty() => {
                muted(t("recordingsNone")).into_any_element()
            }
            // They are up to a gigabyte each, so there never are many.
            Loadable::Ready(found) => {
                let rows = found.iter().enumerate();
                v_flex()
                    .id("recordings-list")
                    .max_h(rems(17.5))
                    .overflow_y_scroll()
                    .children(rows.map(|(nth, recorded)| self.row(nth, recorded, cx)))
                    .into_any_element()
            }
            Loadable::Idle | Loadable::Loading => div().h(rems(3.5)).into_any_element(),
        };
        v_flex()
            .debug_selector(|| "recordings".into())
            .gap_3()
            .child(muted(t("recordingsHint")))
            .child(list)
    }
}
