//! The Installed content page: resource packs and shader packs in the
//! Minecraft folder and in each Prism Launcher instance, after
//! `InstalledContentPage` in the desktop app.

use gpui::{
    AnyElement, AppContext as _, Context, ElementId, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, Render, StatefulInteractiveElement as _, Styled as _,
    Window, div, list, prelude::FluentBuilder as _, px,
};
use gpui_component::{button::Button, h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::content::{ContentFile, ContentLocation, ContentLocationKind, ContentSection};

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_count, t_with},
    loadable::{Loadable, Reload},
    ops::{Ended, InFlight},
    pages::mod_grid::HintedList,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Round},
};
use actions::Actions;
use model::{
    Content, Control, Folds, Part, Place, Row, SectionRef, Selection, describe_file, place, rows,
    section_title,
};
use op::Op;

mod actions;
pub mod model;
pub mod op;
#[cfg(feature = "screenshot")]
mod preview;

pub use model::{format_date, format_size, location_title};

/// About one file row, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(64.);

pub struct InstalledContentPage {
    content: Content,
    folds: Folds,
    actions: Entity<Actions>,
    /// The newest listing request; replacing it drops a stale one's answer.
    listing: Reload,
    list: HintedList,
    rows: Vec<Row>,
}

impl InstalledContentPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let ops = InFlight::global(cx);
        // Also after a failure: an earlier group may already have moved.
        cx.subscribe(&ops, |this: &mut Self, _, _: &Ended<Op>, cx| {
            this.reload(cx)
        })
        .detach();
        let mut page = Self {
            content: Content {
                locations: Loadable::Idle,
                selection: Selection::default(),
            },
            folds: Folds::default(),
            actions: cx.new(Actions::new),
            listing: Reload::default(),
            list: HintedList::new(ROW_HINT),
            rows: Vec::new(),
        };
        page.reload(cx);
        page
    }

    /// Replaces the listing in place, so the sections the user opened stay open.
    fn reload(&mut self, cx: &mut Context<Self>) {
        self.content.locations.reload();
        let task =
            Backend::global(cx).run(cx, |host| async move { host.get_installed_content(true) });
        self.listing.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Ok(locations) = &result {
                    this.content.selection.keep_listed(locations);
                }
                this.content.locations = Loadable::from_result(result);
                if this.listing.landed() {
                    this.reload(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// Lists the content again as the page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        if self.listing.ask() {
            self.reload(cx);
        }
    }

    fn open_folder(&mut self, section: SectionRef, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, move |host| async move {
            let folder = host.content_folder(&section.location, section.mod_type)?;
            std::fs::create_dir_all(&folder)?;
            Ok(folder)
        });
        cx.spawn(async move |_, cx| match task.await {
            Ok(folder) => cx.update(|cx| cx.open_with_system(&folder)),
            Err(error) => cx.update(|cx| snackbar::show(cx, SnackbarKind::Error, describe(error))),
        })
        .detach();
    }

    /// The menu that copies from `control`, while there is another location.
    fn copy_menu(&self, control: Control, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let page = cx.entity();
        (self.content.listed().len() > 1).then(|| {
            self.actions.update(cx, |actions, cx| {
                actions.copy_menu(control, &self.content, page, cx)
            })
        })
    }

    fn delete_button(&self, control: Control, cx: &mut Context<Self>) -> Button {
        self.actions.update(cx, |actions, cx| {
            actions.delete_button(control, &self.content, cx)
        })
    }

    fn render_selection_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let count = self.content.selection.count();
        h_flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .mx_6()
            .mt_1()
            .px_4()
            .py_3()
            .rounded(theme::radius_card())
            .bg(theme::palette().page)
            .child(
                div()
                    .mr_auto()
                    .text_sm()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(t_count("installedContentSelected", count, &[])),
            )
            .child(
                widgets::small_pill_button(
                    "clear-selection",
                    Tone::Control,
                    t("installedContentClearSelection"),
                    None,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.content.selection.clear();
                    cx.notify();
                })),
            )
            .children(self.copy_menu(Control::Selection, cx))
            .child(self.delete_button(Control::Selection, cx))
    }

    fn render_file(
        &self,
        section: SectionRef,
        file: &ContentFile,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let selected = self.content.selection.contains(&section, &file.file_name);
        let control = Control::File(section.clone(), file.file_name.clone());
        let name = file.file_name.clone();
        h_flex()
            .items_center()
            .gap_3()
            .my_1()
            .px_4()
            .py_2()
            .rounded(theme::radius_card())
            .bg(theme::palette().page)
            .child(
                widgets::checkbox(control.id("tick"), selected).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.content.selection.toggle(&section, &name);
                        cx.notify();
                    },
                )),
            )
            .child(
                v_flex()
                    .min_w_0()
                    .flex_1()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(file.file_name.clone()),
                    )
                    .child(
                        div()
                            .text_color(theme::palette().text_muted)
                            .child(describe_file(file)),
                    ),
            )
            .children(self.copy_menu(control.clone(), cx))
            .child(self.delete_button(control, cx))
    }

    /// A section's header and, while it is open, its select-all button or
    /// the note that it is empty. Its files are rows of their own.
    fn render_section_head(
        &self,
        location: &ContentLocation,
        section: &ContentSection,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let files = &section.files;
        let section = SectionRef::new(location, section);
        let open = self.folds.section_open(&section);
        let title = section_title(section.mod_type);
        let name = location_title(location);
        let named: [(&str, &str); 2] = [("section", &title), ("name", &name)];
        let header = h_flex()
            .flex_wrap()
            .items_center()
            .gap_x_3()
            .gap_y_2()
            .child(
                h_flex()
                    .id(Control::CopyAll(section.clone()).id("fold"))
                    .min_w_0()
                    .flex_1()
                    .flex_basis(gpui::rems(12.))
                    .items_center()
                    .gap_x_3()
                    .cursor_pointer()
                    .on_click(cx.listener({
                        let section = section.clone();
                        move |this, _, _, cx| {
                            this.folds.toggle_section(section.clone());
                            cx.notify();
                        }
                    }))
                    .child(
                        div()
                            .min_w_0()
                            .text_lg()
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(title.clone()),
                    )
                    .child(
                        div()
                            .text_color(theme::palette().text_muted)
                            .child(files.len().to_string()),
                    )
                    .child(widgets::fold_arrow(open).size_5()),
            )
            .when(!files.is_empty(), |this| {
                this.children(self.copy_menu(Control::CopyAll(section.clone()), cx))
            })
            .child(
                widgets::small_pill_button(
                    Control::CopyAll(section.clone()).id("open"),
                    Tone::Control,
                    t("installedContentOpenFolder"),
                    Some(MdIcon::Folder),
                    cx,
                )
                .accessibility_label(t_with("installedContentOpenFolderLabel", &named))
                .on_click(cx.listener({
                    let section = section.clone();
                    move |this, _, _, cx| this.open_folder(section.clone(), cx)
                })),
            );
        let body = if !open {
            None
        } else if files.is_empty() {
            Some(
                div()
                    .mt_3()
                    .text_color(theme::palette().text_muted)
                    .child(t("installedContentEmpty"))
                    .into_any_element(),
            )
        } else {
            Some(
                h_flex()
                    .mt_3()
                    .child(
                        widgets::small_pill_button(
                            Control::CopyAll(section.clone()).id("select-all"),
                            Tone::Control,
                            t("installedContentSelectAll"),
                            None,
                            cx,
                        )
                        .accessibility_label(t_with("installedContentSelectAllLabel", &named))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.content.select_all(&section);
                            cx.notify();
                        })),
                    )
                    .into_any_element(),
            )
        };
        v_flex().child(header).children(body)
    }

    /// A location card's title, which folds the card after the first.
    fn render_location_title(
        &self,
        locations: &[ContentLocation],
        index: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let location = &locations[index];
        let collapsible = index > 0;
        let open = self.folds.location_open(locations, index);
        let header = v_flex()
            .min_w_0()
            .flex_1()
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_x_3()
                    .gap_y_1()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(location_title(location)),
                    )
                    .when(location.kind == ContentLocationKind::Prism, |this| {
                        this.child(
                            div()
                                .px_3()
                                .py_1()
                                .rounded_full()
                                .bg(theme::palette().control)
                                .text_xs()
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .text_color(theme::palette().text_soft)
                                .child(t("prismLauncher")),
                        )
                    }),
            )
            .child(
                div()
                    .text_color(theme::palette().text_muted)
                    .child(location.path.clone()),
            );
        if collapsible {
            let id = location.id.clone();
            h_flex()
                .id(ElementId::Name(format!("location:{id}").into()))
                .w_full()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.folds.toggle_location(&id);
                    cx.notify();
                }))
                .child(header)
                .child(widgets::fold_arrow(open).size_6())
                .into_any_element()
        } else {
            header.into_any_element()
        }
    }

    /// Item `ix` of the list. A location's items are slices of the panel
    /// the cards sit on, of its card and of its sections, each with the top
    /// of what it starts and the bottom of what it ends.
    fn render_row(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let row = |ix: Option<usize>| ix.and_then(|ix| self.rows.get(ix)).copied();
        let (Some(current), before, after) =
            (row(Some(ix)), row(ix.checked_sub(1)), row(Some(ix + 1)))
        else {
            return div().into_any_element();
        };
        match (current, &self.content.locations) {
            (Row::Header, _) => div().child(self.render_header(cx)).into_any_element(),
            (Row::SelectionBar, _) => div()
                .child(self.render_selection_bar(cx))
                .into_any_element(),
            // A failed load leaves the page usable; refresh is the retry.
            (Row::Status, Loadable::Failed(error)) => h_flex()
                .p_8()
                .justify_center()
                .text_color(theme::palette().text_muted)
                .child(error.clone())
                .into_any_element(),
            (Row::Status, _) => h_flex()
                .p_8()
                .justify_center()
                .child(widgets::circular_progress("progress"))
                .into_any_element(),
            (Row::Location { location, part }, Loadable::Ready(locations)) => {
                self.render_slice(locations, location, part, (place(before), place(after)), cx)
            }
            (Row::Location { .. }, _) => div().into_any_element(),
        }
    }

    fn render_slice(
        &self,
        locations: &[ContentLocation],
        index: usize,
        part: Part,
        (before, after): (Option<Place>, Option<Place>),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let location = &locations[index];
        let first_in_panel = before.is_none();
        let last_in_panel = after.is_none();
        let first_in_card = part == Part::Title;
        let last_in_card = after.is_none_or(|(next, _)| next != index);
        let content = match part {
            Part::Title => self.render_location_title(locations, index, cx),
            Part::Section(section_index)
            | Part::File {
                section: section_index,
                ..
            } => {
                let section = &location.sections[section_index];
                let first_in_section = matches!(part, Part::Section(_));
                let last_in_section = after != Some((index, Some(section_index)));
                let inner = match part {
                    // A flex wrapper keeps the row's margins inside the item.
                    Part::File { file, .. } => v_flex()
                        .when(file == 0, |this| this.pt_3())
                        .child(self.render_file(
                            SectionRef::new(location, section),
                            &section.files[file],
                            cx,
                        ))
                        .into_any_element(),
                    Part::Title | Part::Section(_) => self
                        .render_section_head(location, section, cx)
                        .into_any_element(),
                };
                div()
                    .when(first_in_section, |this| this.pt_3())
                    .when(last_in_section, |this| this.pb_3())
                    .child(
                        div()
                            .px_4()
                            .bg(theme::palette().surface)
                            .when(first_in_section, |this| {
                                this.pt_4().rounded_t(theme::radius_card())
                            })
                            .when(last_in_section, |this| {
                                this.pb_4().rounded_b(theme::radius_card())
                            })
                            .child(inner),
                    )
                    .into_any_element()
            }
        };
        // The panel's `my_4` and the `h_1` after it, the cards' `my_5`.
        div()
            .when(first_in_panel, |this| this.pt_4())
            .when(last_in_panel, |this| this.pb_5())
            .child(
                div()
                    .mx_6()
                    .bg(theme::palette().surface)
                    .when(first_in_panel, |this| this.rounded_t(theme::radius_card()))
                    .when(last_in_panel, |this| this.rounded_b(theme::radius_card()))
                    .when(first_in_card, |this| this.pt_5())
                    .when(last_in_card, |this| this.pb_5())
                    .child(
                        div()
                            .mx_5()
                            .px_4()
                            .bg(theme::palette().page)
                            .when(first_in_card, |this| {
                                this.pt_4().rounded_t(theme::radius_card())
                            })
                            .when(last_in_card, |this| {
                                this.pb_4().rounded_b(theme::radius_card())
                            })
                            .child(content),
                    ),
            )
            .into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .items_center()
            .gap_2()
            .mx_8()
            .my_4()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_2xl()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(t("installedContent")),
            )
            .child(
                widgets::round_button(
                    "refresh",
                    Tone::Control,
                    MdIcon::Refresh,
                    Round::Toolbar,
                    cx,
                )
                .tooltip(t("installedContentRefresh"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.content.locations = Loadable::Loading;
                    this.content.selection.clear();
                    this.reload(cx)
                })),
            )
    }
}

impl Render for InstalledContentPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = rows(&self.content, &self.folds);
        self.list.show(&mut self.rows, rows);
        div()
            .size_full()
            .relative()
            .child(
                list(
                    self.list.state.clone(),
                    cx.processor(|this, ix, window, cx| this.render_row(ix, window, cx)),
                )
                .size_full(),
            )
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(&self.list.state)
    }
}
