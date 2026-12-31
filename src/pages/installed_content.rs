//! The Installed content page: resource packs and shader packs in the
//! Minecraft folder and in each Prism Launcher instance.

use gpui::{
    AnyElement, AppContext as _, Context, Div, ElementId, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, Pixels, Render,
    StatefulInteractiveElement as _, Styled as _, Window, div, list, prelude::FluentBuilder as _,
    px, rems,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::content::{ContentFile, ContentLocation, ContentLocationKind, ContentSection};

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_count, t_with},
    loadable::{Loadable, Reload},
    motion::{Coming, PART},
    ops::{Ended, InFlight},
    pages::mod_grid::HintedList,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Button, Round},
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

/// What just came into the list.
#[derive(PartialEq)]
enum New {
    /// The locations, in place of the spinner.
    All,
    /// What is in the location of this id, which was unfolded.
    Location(String),
    /// What is in this section, which was.
    Section(SectionRef),
}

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
    coming: Coming<New>,
}

impl InstalledContentPage {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let ops = InFlight::global(cx);
        // Also after a failure: an earlier group may already have moved.
        cx.subscribe(&ops, |this: &mut Self, _, _: &Ended<Op>, cx| {
            this.reload(cx)
        })
        .detach();
        #[cfg(feature = "launcher")]
        crate::launcher::observe(cx, |this: &mut Self, cx| this.revalidate(cx));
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
            coming: Coming::default(),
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
                if !matches!(this.content.locations, Loadable::Ready(_)) {
                    this.coming.come(New::All, PART);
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
            .bg(theme::palette().card)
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
            .debug_selector(|| format!("file-{}", file.file_name))
            .items_center()
            .gap_3()
            .my_1()
            .px_4()
            .py_2()
            .rounded(theme::radius_card())
            .bg(theme::palette().card)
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

    /// `element`, which is part of `new`, where that is this frame.
    fn place(&self, element: Div, new: New) -> AnyElement {
        let placed = self.coming.place(element, |came| *came == new);
        placed.into_any_element()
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
                    .debug_selector(|| format!("fold-{}-{:?}", section.location, section.mod_type))
                    .min_w_0()
                    .flex_1()
                    .flex_basis(rems(12.))
                    .items_center()
                    .gap_x_3()
                    .cursor_pointer()
                    .on_click(cx.listener({
                        let section = section.clone();
                        move |this, _, _, cx| {
                            this.folds.toggle_section(section.clone());
                            this.coming.come(New::Section(section.clone()), PART);
                            cx.notify();
                        }
                    }))
                    .child(
                        widgets::heading(title.clone())
                            .min_w_0()
                            .text_lg()
                            .font_weight(FontWeight::EXTRA_BOLD),
                    )
                    .child(
                        div()
                            .text_color(theme::palette().text_muted)
                            .child(files.len().to_string()),
                    )
                    .child(widgets::fold_arrow("arrow", open, rems(1.25))),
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
        let unfolded = New::Section(section.clone());
        let body = if !open {
            None
        } else if files.is_empty() {
            Some(
                div()
                    .mt_3()
                    .text_color(theme::palette().text_muted)
                    .child(t("installedContentEmpty")),
            )
        } else {
            Some(
                h_flex().mt_3().child(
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
                ),
            )
        };
        v_flex()
            .child(header)
            .children(body.map(|body| self.place(body, unfolded)))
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
                        widgets::heading(location_title(location))
                            .text_2xl()
                            .font_weight(FontWeight::EXTRA_BOLD),
                    )
                    .when(location.kind == ContentLocationKind::Prism, |this| {
                        this.child(
                            div()
                                .px_3()
                                .py_1()
                                .rounded(theme::radius_pill())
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
                .debug_selector(|| format!("location-{index}"))
                .w_full()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.folds.toggle_location(&id);
                    this.coming.come(New::Location(id.clone()), PART);
                    cx.notify();
                }))
                .child(header)
                .child(widgets::fold_arrow("arrow", open, rems(1.5)))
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
            (Row::Status, Loadable::Failed(error)) => {
                let error = h_flex()
                    .p_8()
                    .justify_center()
                    .text_color(theme::palette().text_muted)
                    .child(error.clone());
                self.place(error, New::All)
            }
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
                    Part::File { file, .. } => {
                        let unfolded = SectionRef::new(location, section);
                        let row = v_flex()
                            .when(file == 0, |this| this.pt_3())
                            .child(self.render_file(unfolded.clone(), &section.files[file], cx));
                        self.place(row, New::Section(unfolded))
                    }
                    Part::Title | Part::Section(_) => self
                        .render_section_head(location, section, cx)
                        .into_any_element(),
                };
                let slice = div()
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
                    );
                self.place(slice, New::Location(location.id.clone()))
            }
        };
        // The panel's `my_4` and the `h_1` after it, the cards' `my_5`.
        let slice = div()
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
                            .bg(theme::palette().card)
                            .when(first_in_card, |this| {
                                this.pt_4().rounded_t(theme::radius_card())
                            })
                            .when(last_in_card, |this| {
                                this.pb_4().rounded_b(theme::radius_card())
                            })
                            .child(content),
                    ),
            );
        self.place(slice, New::All)
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .items_center()
            .gap_2()
            .mx_8()
            .my_4()
            .child(
                widgets::heading(t("installedContent"))
                    .flex_1()
                    .min_w_0()
                    .text_2xl()
                    .font_weight(FontWeight::EXTRA_BOLD),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.coming.frame(window, cx);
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

#[cfg(test)]
mod tests {
    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    use crate::test_app::{at_rest, comes_in, wait_for, write_instance};

    #[gpui::test]
    fn the_locations_come_in_and_then_what_is_unfolded(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path().join("mc/resourcepacks");
        let prism = dir.path().join("prism");
        let fabric = r#"{"uid":"net.minecraft","version":"1.21.1"}"#;
        let there = write_instance(&prism, "survival", fabric).join("minecraft/resourcepacks");
        for (folder, pack) in [(here, "Here.zip"), (there, "There.zip")] {
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(pack), b"pack").unwrap();
        }
        std::fs::create_dir_all(dir.path().join("data")).unwrap();
        let config = serde_json::json!({ "prismLauncherFolder": prism });
        std::fs::write(dir.path().join("data/config.json"), config.to_string()).unwrap();
        let (_, mut cx) =
            crate::test_app::open(dir.path(), cx, |_, cx| InstalledContentPage::new(cx));
        wait_for(&mut cx, "the locations", |cx| {
            cx.debug_bounds("location-1").is_some()
        });
        let near = |from: f32| assert!((from + 8.).abs() < 1., "{from}");
        near(comes_in("location-1", &mut cx));

        let press = |name: &'static str, cx: &mut VisualTestContext| {
            let at = cx.debug_bounds(name).expect(name).center();
            cx.simulate_click(at, Default::default());
            cx.run_until_parked();
        };
        assert!(cx.debug_bounds("file-Here.zip").is_none());
        press("fold-minecraft-ResourcePack", &mut cx);
        near(comes_in("file-Here.zip", &mut cx));

        // The one below it, and what is in there, while the first stays.
        press("fold-prism:survival-ResourcePack", &mut cx);
        at_rest(&mut cx);
        press("location-1", &mut cx);
        assert!(cx.debug_bounds("file-There.zip").is_none());
        press("location-1", &mut cx);
        let place = |cx: &mut VisualTestContext| cx.debug_bounds("file-Here.zip").unwrap();
        let first = place(&mut cx);
        near(comes_in("file-There.zip", &mut cx));
        assert_eq!(place(&mut cx), first);
    }
}
