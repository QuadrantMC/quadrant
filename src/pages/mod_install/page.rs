//! What the install pages of a mod and of a modpack have in common.

use std::sync::Arc;

use gpui::{
    Context, Div, EventEmitter, FontWeight, InteractiveElement as _, ParentElement as _, Render,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, h_flex, v_flex};
use quadrant_core::providers::Project;

use super::{InstallViewEvent, OpenInstall, transition::Transition};
use crate::{
    assets::MdIcon,
    i18n::{compact_count, t, t_with},
    motion::Placed,
    pages::{
        heart,
        mod_ui::{self, source_label, type_key},
    },
    prefs::Prefs,
    theme, widgets,
};

/// An install page, as itself and the page that shows it use it.
pub trait InstallPage: Render + EventEmitter<InstallViewEvent> + Sized {
    fn item(&self) -> &Project;

    fn transition(&self) -> &Transition;

    fn transition_mut(&mut self) -> &mut Transition;

    /// Whether it is the page `what` asks for.
    fn is_for(&self, what: &OpenInstall) -> bool {
        self.item().id == what.item.id
    }

    /// Leaves the page: one that grew out of a card first shrinks back into it,
    /// any other leaves at once.
    fn close(&mut self, cx: &mut Context<Self>) {
        if self.transition().closing() {
            return;
        }
        if !self.transition_mut().close(cx) {
            cx.emit(InstallViewEvent::Close);
        }
        cx.notify();
    }

    /// Turns the page around if it closes and is what `what` asks for, and
    /// answers whether it did.
    fn reopen(&mut self, what: &OpenInstall, cx: &mut Context<Self>) -> bool {
        let turns = self.is_for(what) && self.transition_mut().reopen(&what.from);
        if turns {
            cx.notify();
        }
        turns
    }

    /// Moves the page on, and starts it with the button that leaves it. Answers
    /// it with where it is, for the transition to draw once it is filled.
    fn open_page(
        &mut self,
        id: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Placed, Stateful<Div>) {
        let place = self.transition_mut().frame(window, cx);
        if self.transition().over() {
            cx.emit(InstallViewEvent::Close);
        }
        let cancel = h_flex().child(
            widgets::cancel_button("cancel", t("cancel"), cx)
                .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
        );
        let page = v_flex()
            .id(id)
            .debug_selector(move || id.into())
            .size_full()
            .overflow_y_scroll()
            .gap_3()
            .px_4()
            .pt_2()
            .pb_5()
            .child(cancel);
        (place, page)
    }
}

/// The head of what a page says about its project: the icon, name, kind,
/// downloads and description, then `below`, with a heart for `records`.
pub(super) fn about<V: 'static>(
    item: &Project,
    records: Vec<Arc<Project>>,
    license: Option<SharedString>,
    below: Option<Div>,
    cx: &mut Context<V>,
) -> Div {
    let clips = Prefs::global(cx).clip_icons;
    let heart = heart::beside_name(records, cx);
    let source = source_label(&item.source);
    h_flex()
        .items_start()
        .gap_4()
        .child(mod_ui::mod_icon(
            &item.mod_icon_url,
            &item.name,
            rems(4.),
            clips,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_1()
                .child(
                    div()
                        .text_xl()
                        .font_weight(FontWeight::BLACK)
                        .child(item.name.clone()),
                )
                .child(
                    h_flex()
                        .flex_wrap()
                        .items_center()
                        .gap_2()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(theme::palette().text_muted)
                        .child(mod_ui::source_pill(
                            t_with(type_key(&item.mod_type), &[("source", &source)]),
                            &item.source,
                        ))
                        .child(
                            h_flex()
                                .gap_1()
                                .items_center()
                                .child(Icon::new(MdIcon::Download).size_3p5())
                                .child(compact_count(item.download_count)),
                        )
                        .children(license),
                )
                .when(!item.description.trim().is_empty(), |this| {
                    this.child(
                        div()
                            .text_sm()
                            .text_color(theme::palette().text_soft)
                            .child(item.description.clone()),
                    )
                })
                .children(below),
        )
        .children(heart)
}
