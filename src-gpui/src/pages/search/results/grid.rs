//! The page of cards the results show, and the pager under it.

use std::rc::Rc;

use gpui::{
    Animation, AnimationExt as _, AnyElement, Context, Div, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div,
    prelude::FluentBuilder as _, px,
};
use gpui_component::{Disableable as _, Icon, h_flex, tooltip::Tooltip, v_flex};

use super::{
    super::{
        controls,
        found::{Found, More},
        logic::{PAGE_SIZE, page_count},
    },
    SearchResults, result_columns,
};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    motion,
    pages::{
        mod_grid::CardSlot,
        mod_ui::{CardStatus, ModCard, OnCardPress, card_key, mod_card},
    },
    theme,
};

impl SearchResults {
    pub(super) fn render_grid(&self, found: &Found, cx: &mut Context<Self>) -> AnyElement {
        let pages = page_count(found.shown.len());
        let page = self.page.min(pages - 1);
        let on_press: OnCardPress<Self> = Rc::new(|this, press, card, bounds, _, cx| {
            this.press(press, &card.project, bounds, cx)
        });
        let columns = result_columns(self.width.width());
        let shown: Vec<(&ModCard, CardStatus)> = found
            .shown
            .iter()
            .skip(page * PAGE_SIZE)
            .take(PAGE_SIZE)
            .map(|card| (card, self.card_status(&card.project, found, cx)))
            .collect();
        let further = page + 1 >= pages && found.more != More::Exhausted;
        // The cards are measured again for the width the sidebar leaves them,
        // but not on every frame while it moves.
        let sidebar = self.filters.read(cx);
        let sidebar = u64::from(sidebar.is_open()) << 1 | u64::from(sidebar.is_folding()) << 2;
        let row_keys: Vec<u64> = shown
            .chunks(columns)
            .enumerate()
            .map(|(row, cards)| {
                let last = (row + 1) * columns >= shown.len();
                let keys = cards.iter().map(|(card, status)| card_key(card, *status));
                self.row_heights
                    .key(columns, keys, u64::from(last && further) | sidebar)
            })
            .collect();
        let mut cells: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(index, (card, status))| {
                let slot = CardSlot {
                    heights: &self.row_heights,
                    row: row_keys[index / columns],
                    first: index % columns == 0,
                };
                motion::card_at(
                    mod_card(
                        page * PAGE_SIZE + index,
                        card,
                        *status,
                        Some(slot),
                        on_press.clone(),
                        cx,
                    ),
                    self.card_frame,
                )
                .into_any_element()
            })
            .collect();
        if further {
            let loading = found.more == More::Loading;
            cells.push(
                div()
                    .id("search-further")
                    .tooltip(|window, cx| Tooltip::new(t("searchFurther")).build(window, cx))
                    .min_h_32()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!loading, |this| {
                        this.cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| this.search_further(cx)))
                    })
                    .child({
                        let arrow = div()
                            .relative()
                            .size_10()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .bg(theme::palette().positive)
                            .text_color(theme::palette().on_accent)
                            .child(Icon::new(MdIcon::ArrowForward).size_5());
                        // The desktop app's arrow slides away right while
                        // more results load, rather than turning into a
                        // spinner.
                        if loading {
                            arrow
                                .with_animation(
                                    "search-further-slide",
                                    Animation::new(motion::FURTHER_SLIDE),
                                    |this, progress| {
                                        let eased = motion::EASE_IN.ease(progress);
                                        this.left(motion::FURTHER_SLIDE_BY * eased)
                                            .opacity(1. - eased)
                                    },
                                )
                                .into_any_element()
                        } else {
                            arrow.into_any_element()
                        }
                    })
                    .into_any_element(),
            );
        }
        v_flex()
            .child(
                div()
                    .grid()
                    .grid_cols(columns as u16)
                    .gap_3()
                    .children(cells),
            )
            .when(pages > 1, |this| this.child(pager(page, pages, cx)))
            .into_any_element()
    }
}

/// The buttons under the grid: page `page` of `pages`, counted from 0.
fn pager(page: usize, pages: usize, cx: &mut Context<SearchResults>) -> Div {
    h_flex()
        .mt_5()
        .flex_wrap()
        .gap_2()
        .justify_center()
        .items_center()
        .child(
            controls::page_icon_button("first-page", MdIcon::FirstPage, cx)
                .tooltip(t("firstPage"))
                .disabled(page == 0)
                .on_click(cx.listener(|this, _, _, cx| this.set_page(0, cx))),
        )
        .child(
            controls::page_button("previous-page", t("previous"), page == 0).when(
                page > 0,
                |this| {
                    this.on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.set_page(page.saturating_sub(1), cx)
                        }),
                    )
                },
            ),
        )
        .child(
            div()
                .px_2()
                .text_size(px(13.))
                .font_weight(FontWeight::BOLD)
                .text_color(theme::palette().text_muted)
                .child(t_with(
                    "pageOf",
                    &[
                        ("current", &(page + 1).to_string()),
                        ("total", &pages.to_string()),
                    ],
                )),
        )
        .child(
            controls::page_button("next-page", t("next"), page + 1 >= pages).when(
                page + 1 < pages,
                |this| {
                    this.on_click(cx.listener(move |this, _, _, cx| this.set_page(page + 1, cx)))
                },
            ),
        )
        .child(
            controls::page_icon_button("last-page", MdIcon::LastPage, cx)
                .tooltip(t("lastPage"))
                .disabled(page + 1 >= pages)
                .on_click(cx.listener(move |this, _, _, cx| this.set_page(pages - 1, cx))),
        )
}
