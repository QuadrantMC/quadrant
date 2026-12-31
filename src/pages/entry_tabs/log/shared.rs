//! The logs that were shared from this computer, of every instance and of those
//! that are gone, to open or take back.

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, Styled as _, Window, div, rems, uniform_list,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_host::launcher::SharedLog;

use super::{
    op::{Op, short},
    runs::when,
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{Ask, Ready, text},
    i18n::{t, t_with},
    loadable::{Loadable, Reload},
    ops::{Ended, InFlight},
    pages::muted,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    web,
    widgets::{self, Round},
};

pub fn open(window: &mut Window, cx: &mut App) {
    let list = cx.new(SharedLogs::new);
    Ask::new(t("sharedLogs"), t("missingDone"))
        .of_launcher()
        .open_form(
            move |_, _| list.clone(),
            |_| Ready::Yes,
            |id, window, cx| window.close_dialog_by_id(id, cx),
            window,
            cx,
        );
}

pub struct SharedLogs {
    logs: Loadable<Vec<SharedLog>>,
    reading: Reload,
}

impl SharedLogs {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
            if matches!(ended.op, Op::Unshare(_) | Op::Share { .. }) {
                this.read(cx);
            }
        })
        .detach();
        let mut this = Self {
            logs: Loadable::Loading,
            reading: Reload::default(),
        };
        this.read(cx);
        this
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move { host.launcher().shared_logs() });
        self.reading.start(cx.spawn(async move |this, cx| {
            let logs = task.await;
            let _ = this.update(cx, |this, cx| {
                this.logs = Loadable::from_result(logs);
                cx.notify();
            });
        }));
    }

    fn row(&self, log: &SharedLog, cx: &mut Context<Self>) -> AnyElement {
        let id = log.id.clone();
        let deletes = InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Unshare(it) if *it == id));
        let button = |kind: &'static str, icon, cx: &App| {
            let name = format!("{kind}-{}", log.id);
            let selector = name.clone();
            widgets::round_button(
                gpui::SharedString::from(name),
                Tone::Control,
                icon,
                Round::Step,
                cx,
            )
            .debug_selector(move || selector)
        };
        let named = |key| t_with(key, &[("name", &short(&log.url))]);
        let (opened, copied) = (log.url.clone(), log.url.clone());
        let open = button("open-shared", MdIcon::OpenInNew, cx)
            .accessibility_label(named("openLinkOf"))
            .tooltip(t("openLink"))
            .on_click(move |_, _, cx| web::open_external(&opened, cx));
        let copy = button("copy-shared", MdIcon::ContentCopy, cx)
            .accessibility_label(named("copyLinkOf"))
            .tooltip(t("uploadedModCopyLink"))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                snackbar::show(cx, SnackbarKind::Success, t("uploadedModLinkCopied"));
            });
        let asked = log.clone();
        let delete = button("delete-shared", MdIcon::Delete, cx)
            .loading(deletes)
            .accessibility_label(named("deleteLinkOf"))
            .tooltip(t("deleteFromSite"))
            .on_click(move |_, window, cx| ask_delete(asked.clone(), window, cx));
        let about = format!("{} · {}", when(log.created), short(&log.url));
        let words = v_flex()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .truncate()
                    .font_weight(FontWeight::BOLD)
                    .child(log.instance_name.clone()),
            )
            .child(muted(about).truncate());
        h_flex()
            .h(rems(3.5))
            .gap_2()
            .child(words)
            .child(open)
            .child(copy)
            .child(delete)
            .into_any_element()
    }
}

/// Whoever has the link finds nothing there afterwards.
fn ask_delete(log: SharedLog, window: &mut Window, cx: &mut App) {
    let link = short(&log.url);
    let title = t_with("deleteSharedTitle", &[("link", &link)]);
    Ask::destructive(title, t("delete")).of_launcher().open(
        text(t("deleteSharedText")),
        move |_, cx| {
            InFlight::start(Op::Unshare(log.id), cx);
        },
        window,
        cx,
    );
}

impl Render for SharedLogs {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = match &self.logs {
            Loadable::Failed(error) => div()
                .text_color(theme::palette().text_danger)
                .child(error.clone())
                .into_any_element(),
            Loadable::Ready(logs) if logs.is_empty() => {
                muted(t("sharedLogsNone")).into_any_element()
            }
            Loadable::Ready(logs) => {
                let count = logs.len();
                uniform_list(
                    "shared-logs",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let Loadable::Ready(logs) = &this.logs else {
                            return Vec::new();
                        };
                        let logs: Vec<_> = logs.get(range).unwrap_or_default().to_vec();
                        logs.iter().map(|log| this.row(log, cx)).collect()
                    }),
                )
                .h(rems(3.5 * count.min(5) as f32))
                .into_any_element()
            }
            Loadable::Idle | Loadable::Loading => div().h(rems(3.5)).into_any_element(),
        };
        v_flex()
            .debug_selector(|| "shared-logs".into())
            .gap_3()
            .child(muted(t("sharedLogsHint")))
            .child(list)
    }
}
