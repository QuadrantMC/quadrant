//! What an author wrote about a version of a pack.

use gpui::{
    AnyElement, App, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window,
    div, rems,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    loose::LooseProject,
    providers::{Block, Changelog, changelog},
};

use super::model::format_date;
use crate::{
    backend::Backend, dialog::Ask, i18n::t, loadable::Loadable, pages::pack_ui::muted, theme,
    widgets,
};

/// Asks the website of `project` for it, in a dialog.
pub fn open(project: &LooseProject, file_id: String, window: &mut Window, cx: &mut App) {
    let title = project.name.clone();
    let view = cx.new(|cx| ChangelogView::new(project.clone(), file_id, cx));
    Ask::show(title, move |_, _| view.clone(), window, cx);
}

struct ChangelogView {
    text: Loadable<Changelog>,
    scroll: ScrollHandle,
}

impl ChangelogView {
    fn new(project: LooseProject, file_id: String, cx: &mut Context<Self>) -> Self {
        let task = Backend::global(cx).run(cx, move |_| async move {
            changelog(project.source.provider()?, &project.id, &file_id).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.text = Loadable::from_result(result);
                cx.notify();
            });
        })
        .detach();
        Self {
            text: Loadable::Loading,
            scroll: ScrollHandle::new(),
        }
    }
}

fn draw(block: &Block) -> AnyElement {
    let p = theme::palette();
    match block {
        Block::Heading(text) => div()
            .pt_2()
            .font_weight(FontWeight::EXTRA_BOLD)
            .child(text.clone())
            .into_any_element(),
        Block::Paragraph(text) => div().child(text.clone()).into_any_element(),
        Block::Item { depth, text } => h_flex()
            .items_start()
            .gap_2()
            .pl(rems(*depth as f32))
            .child(div().text_color(p.text_muted).child("•"))
            .child(div().flex_1().min_w_0().child(text.clone()))
            .into_any_element(),
        Block::Code(text) => div()
            .p_3()
            .rounded(theme::radius_tile())
            .bg(p.card)
            .text_sm()
            .child(text.clone())
            .into_any_element(),
    }
}

impl Render for ChangelogView {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let text = match &self.text {
            Loadable::Idle | Loadable::Loading => {
                return h_flex()
                    .p_8()
                    .justify_center()
                    .child(widgets::circular_progress("changelog-progress"));
            }
            Loadable::Failed(error) => return muted(error.clone()),
            Loadable::Ready(text) => text,
        };
        let date = format_date(text.published.timestamp_millis()).unwrap_or_default();
        let version = v_flex()
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .truncate()
                    .child(text.name.clone()),
            )
            .child(muted(date));
        let blocks: Vec<_> = match &text.text[..] {
            [] => vec![muted(t("packNoChangelog")).into_any_element()],
            blocks => blocks.iter().map(draw).collect(),
        };
        // What the dialog has around it, and the window's edges.
        let around = rems(18.) * window.rem_size();
        let room = window.viewport_size().height - around;
        let blocks = v_flex()
            .id("changelog")
            .debug_selector(|| "changelog".into())
            .max_h(room.clamp(around / 4., rems(26.) * window.rem_size()))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .gap_2()
            .pr_3()
            .children(blocks);
        v_flex().gap_3().child(version).child(
            div()
                .relative()
                .child(blocks)
                .vertical_scrollbar(&self.scroll),
        )
    }
}
