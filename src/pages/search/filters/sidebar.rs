//! How the filters sidebar is drawn.

use gpui::{
    AnyElement, App, Context, Div, Empty, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Rems, Render, Rgba, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Icon, h_flex, scroll::ScrollableElement as _, select::Select, tooltip::Tooltip, v_flex,
};
use quadrant_core::{providers::Provider, search::MergedCategory};

use super::{
    super::{
        controls,
        logic::{ContentType, Filters, loader_options},
    },
    FiltersPanel,
};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    motion::{FOLD, PART, arriving},
    pages::mod_ui,
    theme::{self, Colors},
    widgets,
};

/// `w-79`: the panel.
const WIDTH: Rems = rems(19.75);

/// The space it takes when open: itself and a gap to the results.
const SPACE: Rems = rems(20.75);

impl Render for FiltersPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let share = self.unfolded.toward(self.open, FOLD, window, cx);
        if share == 0. {
            return Empty.into_any_element();
        }
        let panel = self.render_panel(cx);
        // The space it takes grows or shrinks around the panel, which keeps its
        // full width and is clipped.
        div()
            .debug_selector(|| "filters".into())
            .flex_none()
            .h_full()
            .w(SPACE.to_pixels(theme::rem()) * share)
            .when(share < 1., |this| this.overflow_hidden())
            .child(FOLD.at(share).reachable(self.open).apply(panel))
            .into_any_element()
    }
}

impl FiltersPanel {
    fn render_panel(&self, cx: &mut Context<Self>) -> Div {
        let chips = self.chips().len();
        let collapse = div()
            .id("collapse-filters")
            .tooltip(|window, cx| Tooltip::new(t("collapseFilters")).build(window, cx))
            .cursor_pointer();
        let header = h_flex()
            .flex_none()
            .justify_between()
            .items_center()
            .px_6()
            .pt_5()
            .pb_3()
            .child(
                h_flex()
                    .min_w_0()
                    .gap_2()
                    .items_center()
                    .child(
                        Icon::new(MdIcon::FilterAlt)
                            .flex_none()
                            .size(rems(1.125))
                            .text_color(theme::palette().text_badge),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(rems(17. / theme::FONT_SIZE))
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(t("filter")),
                    )
                    .when(chips > 0, |this| this.child(controls::count_badge(chips))),
            )
            .child(
                h_flex()
                    .gap_3()
                    .items_center()
                    .when(chips > 0, |this| {
                        let clear_all = div()
                            .id("clear-all")
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .cursor_pointer();
                        this.child(
                            widgets::glow(clear_all, lit(theme::palette().text_danger))
                                .child(t("clearAll"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.change(window, cx, Filters::clear_all)
                                })),
                        )
                    })
                    .child(
                        widgets::glow(collapse, lit(theme::palette().text_bright))
                            .child(Icon::new(MdIcon::ChevronLeft).size_5())
                            .on_click(cx.listener(|this, _, _, cx| this.set_open(false, cx))),
                    ),
            );

        widgets::panel()
            .w(WIDTH)
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("filters-scroll")
                            .size_full()
                            .track_scroll(&self.scroll)
                            .overflow_y_scroll()
                            .px_6()
                            .pb_6()
                            .child(self.render_sources(cx))
                            .child(self.render_content_types(cx))
                            .children(self.render_target(cx))
                            .children(self.render_install_to(cx))
                            .child(self.render_version())
                            .children(self.render_loaders(cx))
                            .children(self.render_facets(cx))
                            .child(self.render_open_source(cx)),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
    }

    fn render_sources(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let categories = self.categories();
        let filters = &self.filters;
        let lock = filters.lock(categories);
        let active = filters.active_providers(categories);
        v_flex()
            .mb_6()
            .child(controls::filter_label(t("source")))
            .child(
                h_flex()
                    .gap_2()
                    .children(Provider::available().iter().map(|&provider| {
                        let disabled = filters.source_disabled(provider, categories);
                        let dot = match provider {
                            Provider::CurseForge => theme::CURSEFORGE_DOT,
                            Provider::Modrinth => theme::MODRINTH_DOT,
                        };
                        controls::source_toggle(
                            SharedString::from(format!("source-{}", provider.label())),
                            provider.label(),
                            dot,
                            active.contains(&provider),
                            disabled,
                        )
                        .when(!disabled, |this| {
                            this.on_click(cx.listener(move |this, _, window, cx| {
                                this.change(window, cx, |filters| filters.toggle_source(provider))
                            }))
                        })
                    })),
            )
            .when_some(lock, |this, lock| {
                this.child(div().mt_2p5().child(widgets::note(t_with(
                    "sourceLockHint",
                    &[("source", lock.label())],
                ))))
            })
    }

    fn render_content_types(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let filters = &self.filters;
        v_flex()
            .mb_6()
            .child(controls::filter_label(t("contentType")))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_1p5()
                    .children(ContentType::ALL.map(|content| {
                        controls::option_chip(
                            SharedString::from(format!("content-{content:?}")),
                            t(content.label_key()),
                            Some(content.icon()),
                            filters.content == content,
                            false,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| this.select_content(content, window, cx),
                        ))
                    })),
            )
    }

    /// Where what is installed from the results goes.
    pub(super) fn target_hint(&self, cx: &App) -> SharedString {
        let filters = &self.filters;
        let is_mods = filters.content == ContentType::Mods;
        if self.install_location(cx).is_some() {
            let install_to = t("installedContentInstallTo");
            return t_with("installPacksElsewhereHint", &[("installTo", &install_to)]);
        }
        t(match (filters.target.is_some(), is_mods) {
            (true, true) => "installIntoHint",
            (true, false) => "installPacksIntoHint",
            (false, true) => "noTargetModpackHint",
            (false, false) => "noTargetPacksHint",
        })
    }

    fn render_target(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let filters = &self.filters;
        if !filters.content.has_target() {
            return None;
        }
        let no_modpacks = self.packs.read(cx).listed().next().is_none();
        let p = theme::palette();
        let (fill, label) = if filters.target.is_some() {
            (p.primary, p.on_primary)
        } else {
            (p.control, p.text)
        };
        let section = v_flex()
            .mb_6()
            .child(controls::filter_label(t("installInto")))
            .child(
                picker(Select::new(&self.target_picker).disabled(no_modpacks))
                    .bg(fill)
                    .text_color(label),
            )
            .child(
                div()
                    .mt_1p5()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::palette().text_subtle)
                    .text_center()
                    .child(self.target_hint(cx)),
            );
        Some(section)
    }

    /// Which location a quick-installed pack goes to, when there is a choice.
    fn render_install_to(&self, cx: &App) -> Option<impl IntoElement> {
        let select = self.install_to.read(cx).select()?;
        Some(
            v_flex()
                .mb_6()
                .child(controls::filter_label(t("installedContentInstallTo")))
                .child(picker(select)),
        )
    }

    fn render_version(&self) -> impl IntoElement {
        v_flex()
            .mb_6()
            .child(controls::filter_label(t("minecraftVersion")))
            .child(picker(Select::new(&self.version_picker)))
    }

    /// Resource and shader packs have no loader, so the section is absent for
    /// them.
    fn render_loaders(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let categories = self.categories();
        let filters = &self.filters;
        filters.content.has_loader().then(|| {
            let providers = filters.active_providers(categories);
            v_flex()
                .mb_6()
                .child(controls::filter_label(t("loader")))
                .child(h_flex().flex_wrap().gap_1p5().children(
                    loader_options(&providers).into_iter().map(|loader| {
                        let picked = filters.loader == Some(loader);
                        controls::option_chip(
                            SharedString::from(format!("loader-{loader:?}")),
                            loader.to_string(),
                            None,
                            picked,
                            false,
                        )
                        .px_3p5()
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.pick_loader((!picked).then_some(loader), window, cx)
                            },
                        ))
                    }),
                ))
        })
    }

    fn render_facets(&self, cx: &mut Context<Self>) -> Vec<impl IntoElement> {
        let categories = self.categories();
        let lock = self.filters.lock(categories);
        self.facets
            .iter()
            .enumerate()
            .map(|(index, section)| {
                let folded = self.folded.contains(&section.header);
                let header = section.header.clone();
                let options: Vec<AnyElement> = section
                    .options
                    .iter()
                    .filter_map(|&option| Some((option, categories.get(option)?)))
                    .map(|(option, category)| {
                        self.render_category(option, category, section.pills, lock, cx)
                    })
                    .collect();
                v_flex()
                    .border_t_1()
                    .border_color(theme::palette().rule)
                    .pt_4()
                    .mb_3p5()
                    .child(
                        h_flex()
                            .id(("section", index))
                            .w_full()
                            .pb_3()
                            .justify_between()
                            .items_center()
                            .cursor_pointer()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(rems(15. / theme::FONT_SIZE))
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .child(section.title()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(theme::palette().text_muted)
                                    .child(widgets::fold_arrow("arrow", folded, rems(1.0625))),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                match this.folded.iter().position(|h| h == &header) {
                                    Some(index) => {
                                        this.folded.remove(index);
                                    }
                                    None => this.folded.push(header.clone()),
                                }
                                cx.notify();
                            })),
                    )
                    .child({
                        let unfolds = if section.pills {
                            h_flex().flex_wrap().gap_1p5()
                        } else {
                            v_flex().gap(px(1.))
                        };
                        let shown = (!folded).then_some(options);
                        let unfolds = unfolds.children(shown.into_iter().flatten());
                        arriving(unfolds, ("options", index), !folded, PART)
                    })
            })
            .collect()
    }

    fn render_open_source(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let open_source = self.filters.open_source;
        v_flex()
            .border_t_1()
            .border_color(theme::palette().rule)
            .pt_4()
            .child(
                h_flex()
                    .id("open-source")
                    .w_full()
                    .gap_2()
                    .justify_between()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::palette().text_soft)
                            .child(t("openSourceOnly")),
                    )
                    .child(controls::filter_switch("switch", open_source))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let categories = this.categories().to_vec();
                        this.change(window, cx, |filters| {
                            filters.toggle_open_source(&categories)
                        })
                    })),
            )
    }

    /// Category `index` of the loaded ones; `lock` is the filters' lock.
    fn render_category(
        &self,
        index: usize,
        category: &MergedCategory,
        pill: bool,
        lock: Option<Provider>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picked = self.filters.selected.contains(&category.key);
        let disabled = self.filters.category_disabled(category, lock);
        let key = category.key.clone();
        let toggle = cx.listener(move |this, _, window, cx| {
            this.change(window, cx, |filters| filters.toggle_category(&key))
        });
        let id = ("category", index);
        if pill {
            return controls::option_chip(
                id,
                category.name.clone(),
                None,
                picked && !disabled,
                disabled,
            )
            .px_3p5()
            .when(!disabled, |this| this.on_click(toggle))
            .into_any_element();
        }
        let label_color = if disabled {
            theme::palette().text_disabled
        } else if picked {
            theme::palette().text
        } else {
            theme::palette().text_soft
        };
        let row = h_flex()
            .id(id)
            .debug_selector(|| format!("category-{}", category.key))
            .w_full()
            .px_2()
            .py_1p5()
            .gap_2p5()
            .items_center()
            .rounded(theme::radius(0.75))
            .when(disabled, |this| this.opacity(0.55))
            .when(!disabled, |this| this.cursor_pointer().on_click(toggle));
        let hover = theme::palette().option_hover;
        widgets::glow(
            row,
            Colors::new(hover.alpha(0.), hover, theme::palette().text),
        )
        .still(disabled)
        .child(controls::filter_checkbox("check", picked, disabled))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(rems(13.5 / theme::FONT_SIZE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(label_color)
                .child(category.name.clone()),
        )
        .when_some(category.only_on(), |this, provider| {
            let label = if provider == Provider::CurseForge {
                "CF"
            } else {
                "MR"
            };
            this.child(
                mod_ui::source_pill(label, &provider.into())
                    .text_size(px(9.5))
                    .px_1p5()
                    .rounded(theme::radius(0.375)),
            )
        })
        .into_any_element()
    }
}

/// Muted text without a fill, in `label`'s color under the pointer.
fn lit(label: Rgba) -> Colors {
    let none = label.alpha(0.);
    Colors {
        hover_label: label,
        ..Colors::new(none, none, theme::palette().text_muted)
    }
}

/// A sidebar select: an `h-11` pill.
fn picker<E: gpui::Styled>(select: E) -> E {
    theme::field(select)
        .h(rems(2.75))
        .px_2()
        .rounded(theme::radius_pill())
        .text_sm()
        .font_weight(FontWeight::BOLD)
}
