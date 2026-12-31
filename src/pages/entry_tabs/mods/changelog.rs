//! What a mod's authors say about its files, and the dialog that shows it.

use gpui::{
    AnyElement, AppContext as _, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _,
    Styled as _, Task, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    models::InstalledMod,
    modpacks::items::PackItem,
    providers::{Block, Changelog, changelog},
};

use super::ModsTab;
use crate::{
    backend::Backend,
    dialog::Ask,
    i18n::{t, t_with},
    loadable::Loadable,
    theme, widgets,
};

/// How many parts of a text a row shows at first, and more on each press.
pub const FOLDED: usize = 24;

/// The first `limit` parts of `changelogs`, each under the name of its file.
/// Answers too whether that is all.
pub fn draw(changelogs: &[Changelog], limit: usize) -> (Div, bool) {
    let p = theme::palette();
    let mut left = limit;
    let mut all = v_flex().gap_3().min_w_0();
    for changelog in changelogs {
        if left == 0 {
            return (all, false);
        }
        let shown = changelog.text.len().min(left);
        let says_nothing = changelog.text.is_empty();
        all = all.child(
            v_flex()
                .gap_1()
                .min_w_0()
                .text_sm()
                .child(
                    div()
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(p.text)
                        .child(changelog.name.clone()),
                )
                .when(says_nothing, |this| {
                    this.child(div().text_color(p.text_muted).child(t("changelogEmpty")))
                })
                .children(changelog.text[..shown].iter().map(block)),
        );
        left -= shown.max(1).min(left);
        if shown < changelog.text.len() {
            return (all, false);
        }
    }
    (all, true)
}

fn block(block: &Block) -> Div {
    let p = theme::palette();
    let line = div().min_w_0().text_color(p.text_soft);
    match block {
        Block::Heading(text) => line
            .pt_1()
            .font_weight(FontWeight::BOLD)
            .child(text.clone()),
        Block::Paragraph(text) => line.child(text.clone()),
        Block::Item { depth, text } => h_flex()
            .items_start()
            .gap_2()
            .pl(rems(0.5 + 1. * *depth as f32))
            .text_color(p.text_soft)
            .child(div().flex_none().child("•"))
            .child(div().flex_1().min_w_0().child(text.clone())),
        Block::Code(text) => line
            .p_2()
            .rounded(theme::radius(0.5))
            .bg(p.control)
            .child(text.clone()),
    }
}

/// Asks for what changed from the file of `entry` to the `offered` one, or for
/// what is new in the file it has.
pub fn ask(
    tab: &ModsTab,
    entry: InstalledMod,
    offered: Option<String>,
    cx: &mut gpui::App,
) -> Task<anyhow::Result<Vec<Changelog>>> {
    let pack = tab.pack.clone();
    Backend::global(cx).run(cx, |host| async move {
        if let (Some(offered), Some(pack)) = (offered, pack) {
            return host.changelogs_since(&pack, &entry, &offered).await;
        }
        let provider = entry.source.provider()?;
        let file = provider
            .file_id_in(&entry.download_url)
            .ok_or(quadrant_core::error::ErrorCode::NotFound)?;
        Ok(vec![changelog(provider, &entry.id, &file).await?])
    })
}

struct WhatsNew {
    text: Loadable<Vec<Changelog>>,
    scroll: ScrollHandle,
    _task: Task<()>,
}

/// Opens a dialog with what is new in the mod `item`.
pub fn open(tab: &mut ModsTab, item: &PackItem, window: &mut Window, cx: &mut Context<ModsTab>) {
    let Some(row) = tab.row(item) else {
        return;
    };
    let Some(listed) = &row.listed else {
        return;
    };
    let offered = tab.updates.offered(item).map(|file| file.id.clone());
    let title = t_with("whatsNewIn", &[("name", &row.name)]);
    let task = ask(tab, listed.entry.clone(), offered, cx);
    let shown = cx.new(|cx: &mut Context<WhatsNew>| WhatsNew {
        text: Loadable::Loading,
        scroll: ScrollHandle::new(),
        _task: cx.spawn(async move |this, cx| {
            let text = task.await;
            let _ = this.update(cx, |this, cx| {
                this.text = Loadable::from_result(text);
                cx.notify();
            });
        }),
    });
    Ask::new(title, t("missingDone")).open(move |_, _| shown.clone(), |_, _| {}, window, cx);
}

impl Render for WhatsNew {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let content: AnyElement = match &self.text {
            Loadable::Ready(changelogs) => draw(changelogs, usize::MAX)
                .0
                .debug_selector(|| "changelog".into())
                .into_any_element(),
            Loadable::Failed(error) => note(error.clone()).into_any_element(),
            Loadable::Idle | Loadable::Loading => h_flex()
                .p_8()
                .justify_center()
                .child(widgets::circular_progress("changelog-progress"))
                .into_any_element(),
        };
        let height = dialog_height(window);
        div()
            .relative()
            .child(
                div()
                    .id("changelog-scroll")
                    .h(height)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pr_3()
                    .child(content),
            )
            .vertical_scrollbar(&self.scroll)
    }
}

/// A line in the place of what couldn't be had.
pub fn note(text: SharedString) -> Div {
    div()
        .text_sm()
        .text_color(theme::palette().text_muted)
        .child(text)
}

/// How high a list in a dialog is, the same whatever is in it, so that nothing
/// moves when it arrives.
pub fn dialog_height(window: &Window) -> gpui::Pixels {
    let rem = window.rem_size();
    let around = rems(14.) * rem;
    (window.viewport_size().height - around).clamp(rems(8.) * rem, rems(22.) * rem)
}
