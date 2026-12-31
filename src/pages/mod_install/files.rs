//! The list of the mod's files on the install page, to install another one than
//! the newest.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _,
};
use gpui_component::{Icon, h_flex, v_flex};
use quadrant_core::{
    models::{LocalModpack, ModLoader, ModType, stated_version},
    providers::{FileQuery, ProjectFile},
};

use super::ModInstallView;
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{compact_count, describe, t, t_with},
    loadable::Loadable,
    pages::{
        installed_content::model::{format_date, format_size},
        mod_ui,
    },
    snackbar::{self, SnackbarKind},
    theme::{self, Colors, Tone},
    widgets,
};

/// What comes after the listed files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Rest {
    Nothing,
    /// Maybe more, from this offset on.
    From(u32),
    Loading,
}

pub(super) struct Files {
    /// Whether the list shows. Nothing is asked before it does.
    open: bool,
    /// Whether it has the files for every version and loader, rather than for
    /// the picked ones.
    all: bool,
    list: Loadable<Vec<Arc<ProjectFile>>>,
    rest: Rest,
    /// The one to install instead of the newest.
    picked: Option<Arc<ProjectFile>>,
    /// Counts the lists asked for, so only the newest one's answer shows.
    asked: usize,
}

impl Files {
    pub fn new() -> Self {
        Self {
            open: false,
            all: false,
            list: Loadable::Idle,
            rest: Rest::Nothing,
            picked: None,
            asked: 0,
        }
    }

    pub fn picked(&self) -> Option<&Arc<ProjectFile>> {
        self.picked.as_ref()
    }

    pub fn pick(&mut self, file: Option<Arc<ProjectFile>>) {
        self.picked = file;
    }
}

/// Whether `file` says it is for another version or loader than `modpack`'s.
fn misfits(file: &ProjectFile, modpack: &LocalModpack) -> bool {
    let loader = modpack.mod_loader;
    let runs = |made_for: &ModLoader| {
        // Quilt runs Fabric's mods.
        *made_for == loader || (loader == ModLoader::Quilt && *made_for == ModLoader::Fabric)
    };
    let other_loader =
        loader != ModLoader::Unknown && !file.loaders.is_empty() && !file.loaders.iter().any(runs);
    let other_version = stated_version(&modpack.version).is_some_and(|version| {
        !file.minecraft_versions.is_empty()
            && !file.minecraft_versions.iter().any(|it| it == version)
    });
    other_loader || other_version
}

/// Says so when `file` isn't for `modpack`.
pub fn misfit_note(file: &ProjectFile, modpack: &LocalModpack) -> Option<SharedString> {
    misfits(file, modpack).then(|| {
        t_with(
            "fileMisfit",
            &[
                ("modpack", &modpack.name),
                ("loader", &modpack.mod_loader.to_string()),
                ("version", &modpack.version),
            ],
        )
    })
}

/// `file` among others to pick from. `is_there` says that it is the one the mod
/// has now.
pub fn file_row(index: usize, file: &ProjectFile, picked: bool, is_there: bool) -> widgets::Glow {
    let p = theme::palette();
    let loaders = file.loaders.iter().map(ToString::to_string);
    let made_for: Vec<String> = loaders.chain(file.minecraft_versions.clone()).collect();
    let facts = [
        format_date(file.published.timestamp_millis()),
        Some(format_size(file.size)),
    ];
    let facts: Vec<String> = facts.into_iter().flatten().collect();
    let row = h_flex()
        .id(("file", index))
        .debug_selector(|| format!("file-{}", file.id))
        .w_full()
        .min_w_0()
        .p_3()
        .gap_3()
        .items_center()
        .rounded(theme::radius_tile())
        .border_2()
        .border_color(if picked {
            p.primary.into()
        } else {
            gpui::transparent_black()
        })
        .map(theme::card);
    widgets::glow(row, Colors::new(p.card, p.card_hover, p.text))
        .still(!file.distributable)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap_0p5()
                .child(
                    h_flex()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_sm()
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .child(file.name.clone()),
                        )
                        .children(
                            mod_ui::release_badge(file.release_type).map(|badge| badge.flex_none()),
                        )
                        .when(is_there, |this| {
                            this.child(
                                widgets::badge(
                                    t("installed"),
                                    Some(MdIcon::Check),
                                    p.modrinth_pill_fill,
                                    p.modrinth_pill_text,
                                )
                                .flex_none(),
                            )
                        }),
                )
                .children([file.file_name.clone(), made_for.join(", ")].map(|line| {
                    div()
                        .truncate()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child(line)
                }))
                .child(
                    h_flex()
                        .gap_1()
                        .text_xs()
                        .text_color(p.text_muted)
                        .child(facts.join(" · "))
                        .child("·")
                        .child(Icon::new(MdIcon::Download).size_3p5())
                        .child(compact_count(file.download_count)),
                )
                .when(!file.distributable, |this| {
                    this.child(
                        div()
                            .text_xs()
                            .text_color(p.text_subtle)
                            .child(t("thirdPartyDownloadDisabled")),
                    )
                }),
        )
        .when(picked, |this| {
            this.child(
                Icon::new(MdIcon::Check)
                    .size_5()
                    .flex_none()
                    .text_color(p.primary),
            )
        })
        .map(|row| match file.distributable {
            true => row.cursor_pointer(),
            false => row.opacity(0.6),
        })
}

impl ModInstallView {
    fn file_query(&self, offset: u32, cx: &App) -> FileQuery {
        if self.files.all {
            return FileQuery {
                offset,
                ..FileQuery::default()
            };
        }
        let version = self.version.read(cx).selected_value();
        let loader = self.loader.read(cx).selected_value();
        FileQuery {
            minecraft: version.filter(|version| !version.is_empty()).cloned(),
            loader: loader
                .copied()
                .filter(|_| self.item.mod_type == ModType::Mod)
                .filter(|loader| *loader != ModLoader::Unknown),
            offset,
        }
    }

    /// Lists the files again, while the list shows: for another version, loader
    /// or provider.
    pub(super) fn list_files(&mut self, cx: &mut Context<Self>) {
        if !self.files.open {
            return;
        }
        self.files.list = Loadable::Loading;
        self.files.rest = Rest::Nothing;
        self.ask_for_files(0, cx);
    }

    fn ask_for_files(&mut self, offset: u32, cx: &mut Context<Self>) {
        self.files.asked += 1;
        let asked = self.files.asked;
        let query = self.file_query(offset, cx);
        let (source, id) = (self.item.source.clone(), self.item.id.clone());
        let task = Backend::global(cx).run(cx, move |_| async move {
            source.provider()?.files(&id, query).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let files = &mut this.files;
                if files.asked != asked {
                    return;
                }
                match (result, &mut files.list) {
                    (Ok(page), list) => {
                        let found = page.files.into_iter().map(Arc::new);
                        match list {
                            Loadable::Ready(list) => list.extend(found),
                            _ => *list = Loadable::Ready(found.collect()),
                        }
                        files.rest = page.next.map_or(Rest::Nothing, Rest::From);
                    }
                    // What is listed already stays, to ask for the rest again.
                    (Err(error), Loadable::Ready(_)) => {
                        files.rest = Rest::From(offset);
                        snackbar::show(cx, SnackbarKind::Error, describe(error));
                    }
                    (Err(error), list) => *list = Loadable::Failed(describe(error)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pick_file(&mut self, file: Option<Arc<ProjectFile>>, cx: &mut Context<Self>) {
        self.files.pick(file);
        self.plan_again(cx);
        cx.notify();
    }

    fn toggle_files(&mut self, cx: &mut Context<Self>) {
        self.files.open = !self.files.open;
        self.list_files(cx);
        cx.notify();
    }

    /// Opens the list of files.
    #[cfg(feature = "screenshot")]
    pub fn show_files(&mut self, cx: &mut Context<Self>) {
        self.files.open = true;
        self.list_files(cx);
    }

    pub(super) fn render_files(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        // Nobody lists the files of a link or an upload.
        self.item.source.site()?;
        let open = self.files.open;
        let header = h_flex()
            .gap_2()
            .items_center()
            .child(Icon::new(MdIcon::ViewList).size_4())
            .child(
                div()
                    .flex_1()
                    .text_size(gpui::px(13.))
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(t("files")),
            )
            .text_color(theme::palette().text_muted)
            .child(
                widgets::small_pill_button(
                    "browse-files",
                    Tone::Control,
                    t(if open { "hideFiles" } else { "browseFiles" }),
                    None,
                    cx,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_files(cx))),
            );
        let all = self.files.all;
        let every = h_flex()
            .id("all-files")
            .gap_2()
            .items_center()
            .cursor_pointer()
            .text_sm()
            .font_weight(FontWeight::BOLD)
            .child(widgets::checkbox("all-files-box", all))
            .child(t("allFiles"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.files.all = !this.files.all;
                this.list_files(cx);
            }));
        Some(
            widgets::panel()
                .p_5()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_3()
                .child(header)
                .when(open, |this| {
                    this.child(every).child(self.render_file_list(cx))
                }),
        )
    }

    fn render_file_list(&self, cx: &mut Context<Self>) -> AnyElement {
        let files = match &self.files.list {
            Loadable::Idle | Loadable::Loading => {
                return h_flex()
                    .p_4()
                    .justify_center()
                    .child(widgets::circular_progress("files-progress"))
                    .into_any_element();
            }
            Loadable::Failed(error) => return widgets::note(error.clone()).into_any_element(),
            Loadable::Ready(files) => files,
        };
        let more = match self.files.rest {
            Rest::Nothing => None,
            Rest::Loading => Some(
                h_flex()
                    .justify_center()
                    .child(widgets::circular_progress("more-files-progress"))
                    .into_any_element(),
            ),
            Rest::From(offset) => Some(
                h_flex()
                    .justify_center()
                    .child(
                        widgets::small_pill_button(
                            "more-files",
                            Tone::Control,
                            t("moreFiles"),
                            Some(MdIcon::ExpandMore),
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.files.rest = Rest::Loading;
                            this.ask_for_files(offset, cx);
                        })),
                    )
                    .into_any_element(),
            ),
        };
        if files.is_empty() && more.is_none() {
            return div()
                .text_sm()
                .text_color(theme::palette().text_muted)
                .child(t("noVersion"))
                .into_any_element();
        }
        let rows: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(index, file)| self.render_file(index, file, cx))
            .collect();
        v_flex()
            .gap_2()
            .children(rows)
            .children(more)
            .into_any_element()
    }

    fn render_file(
        &self,
        index: usize,
        file: &Arc<ProjectFile>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picked = self
            .files
            .picked()
            .is_some_and(|picked| picked.id == file.id);
        let row = file_row(index, file, picked, false);
        if !file.distributable {
            return row.into_any_element();
        }
        let file = file.clone();
        row.on_click(cx.listener(move |this, _, _, cx| {
            // Pressed again, it goes back to the newest.
            this.pick_file((!picked).then(|| file.clone()), cx);
        }))
        .into_any_element()
    }

    /// The picked file, with the way back to the newest one.
    pub(super) fn render_picked_file(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let file = self.files.picked()?;
        let clear = widgets::round_button(
            "newest-file",
            Tone::Control,
            MdIcon::Close,
            widgets::Round::Step,
            cx,
        )
        .tooltip(t("useNewestFile"))
        .on_click(cx.listener(|this, _, _, cx| {
            this.pick_file(None, cx);
        }));
        Some(
            h_flex()
                .gap_2()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::BOLD)
                        .child(file.file_name.clone()),
                )
                .child(clear)
                .into_any_element(),
        )
    }

    /// Says so when the picked file isn't for the picked modpack.
    pub(super) fn misfit_note(&self, cx: &App) -> Option<SharedString> {
        let modpack = self
            .selected_modpack(cx)
            .filter(|_| self.item.mod_type == ModType::Mod)?;
        misfit_note(self.files.picked()?, &modpack)
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::ModSource;

    use super::*;
    use crate::{
        pages::{
            mod_install::{choices::tests::offer_offline, tests::opened},
            mod_ui::tests::file,
            search::logic::tests::{modpack, result},
        },
        test_app,
    };

    #[test]
    fn a_file_for_another_version_or_loader_misfits() {
        let fits = |versions: &[&str], loaders: &[ModLoader], modpack: LocalModpack| {
            let file = ProjectFile {
                minecraft_versions: versions.iter().map(ToString::to_string).collect(),
                loaders: loaders.to_vec(),
                ..file("1")
            };
            !misfits(&file, &modpack)
        };
        use ModLoader::{Fabric, Forge, Quilt, Unknown};
        let pack = |version, loader| modpack("Alpha", version, loader);
        assert!(fits(&["1.21", "1.21.1"], &[Fabric], pack("1.21.1", Fabric)));
        assert!(!fits(&["1.21"], &[Fabric], pack("1.21.1", Fabric)));
        assert!(!fits(&["1.21.1"], &[Forge], pack("1.21.1", Fabric)));
        assert!(fits(&["1.21.1"], &[Fabric], pack("1.21.1", Quilt)));
        // One of them doesn't say.
        assert!(fits(&[], &[], pack("1.21.1", Fabric)));
        assert!(fits(&["1.21.1"], &[Fabric], pack("-", Unknown)));
    }

    #[gpui::test]
    fn a_pressed_file_is_the_one_to_install(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mut item = result("Sodium", ModSource::Modrinth, 0, "");
        // No mod can have this id or slug, so nobody is asked about it.
        (item.id, item.slug) = ("..".into(), String::new());
        let (view, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            ModInstallView::new(opened(item), window, cx)
        });
        let barred = ProjectFile {
            distributable: false,
            ..file("barred")
        };
        view.update_in(&mut cx, |view, window, cx| {
            // The pickers list the files again once they are filled.
            view.packs
                .update(cx, |packs, cx| packs.found(Ok(Vec::new()), cx));
            offer_offline(view, window, cx);
            view.files.open = true;
            view.files.list = Loadable::Ready(vec![file("old").into(), barred.into()]);
            cx.notify();
        });
        test_app::at_rest(&mut cx);
        let mut press = |id: &'static str| {
            let row = cx.debug_bounds(id).expect("the file is listed").center();
            cx.simulate_click(row, gpui::Modifiers::none());
            view.read_with(&cx, |view, _| {
                view.files.picked().map(|file| file.id.clone())
            })
        };
        assert_eq!(press("file-barred"), None);
        assert_eq!(press("file-old").as_deref(), Some("old"));
        assert_eq!(press("file-old"), None, "back to the newest");
    }
}
