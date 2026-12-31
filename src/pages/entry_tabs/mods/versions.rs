//! The dialog that puts another version of a mod in the place of the one a
//! modpack has.

use std::sync::Arc;

use gpui::{
    AnyElement, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Task,
    Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{WindowExt as _, h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    install::FileChoice,
    models::{InstalledMod, LocalModpack},
    modpacks::items::PackItem,
    providers::{FileQuery, ProjectFile},
};

use super::{
    ModsTab,
    changelog::{dialog_height, note},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{Ask, Ready},
    i18n::{describe, t, t_with},
    installs::{InstallRequest, ModOp},
    loadable::Loadable,
    ops::InFlight,
    pages::{
        content_words::kind_of,
        mod_install::files::{file_row, misfit_note},
    },
    snackbar::{self, SnackbarKind},
    theme::Tone,
    widgets,
};

struct Versions {
    pack: Arc<LocalModpack>,
    entry: InstalledMod,
    /// The id of the file the modpack has, if its address says it.
    installed: Option<String>,
    /// Whether it lists the files for other versions and loaders too.
    all: bool,
    files: Loadable<Vec<Arc<ProjectFile>>>,
    /// Where the files that aren't listed yet start.
    next: Option<u32>,
    picked: Option<Arc<ProjectFile>>,
    scroll: ScrollHandle,
    /// The request for files that runs.
    asking: Option<Task<()>>,
}

/// Opens the dialog for the mod `item`.
pub fn open(tab: &mut ModsTab, item: &PackItem, window: &mut Window, cx: &mut Context<ModsTab>) {
    let row = tab.row(item);
    let Some((row, listed)) = row.and_then(|row| Some((row, row.listed.as_ref()?))) else {
        return;
    };
    let Some(pack) = tab.pack.clone() else {
        return;
    };
    let title = t_with("changeVersionOf", &[("name", &row.name)]);
    let entry = listed.entry.clone();
    let versions = cx.new(|cx| Versions::new(pack, entry, cx));
    let (shown, asked, confirmed) = (versions.clone(), versions.clone(), versions);
    let tab = cx.weak_entity();
    Ask::new(title, t("packInstall")).open_form(
        move |_, _| shown.clone(),
        move |cx| match asked.read(cx).picked {
            Some(_) => Ready::Yes,
            None => Ready::No,
        },
        move |id, window, cx| {
            let refuses = tab.update(cx, |tab, cx| tab.refuses(cx)).unwrap_or(true);
            if let Some(op) = confirmed.read(cx).install().filter(|_| !refuses) {
                window.close_dialog_by_id(id, cx);
                InFlight::start(op, cx);
            }
        },
        window,
        cx,
    );
}

impl Versions {
    fn new(pack: Arc<LocalModpack>, entry: InstalledMod, cx: &mut Context<Self>) -> Self {
        let provider = entry.source.provider().ok();
        let mut versions = Self {
            installed: provider.and_then(|provider| provider.file_id_in(&entry.download_url)),
            pack,
            entry,
            all: false,
            files: Loadable::Loading,
            next: None,
            picked: None,
            scroll: ScrollHandle::new(),
            asking: None,
        };
        versions.ask(0, cx);
        versions
    }

    /// The install of the picked file.
    fn install(&self) -> Option<ModOp> {
        Some(ModOp::Install(InstallRequest {
            id: self.entry.id.clone(),
            source: self.entry.source.clone(),
            mod_type: self.entry.content_type(),
            file: FileChoice::Exact(self.picked.as_ref()?.id.clone()),
            modpack: Some(self.pack.name.clone()),
            content_location: None,
            extras: Vec::new(),
            one_of_many: false,
            is_quick: false,
        }))
    }

    fn ask(&mut self, offset: u32, cx: &mut Context<Self>) {
        let query = match self.all {
            true => FileQuery {
                offset,
                ..FileQuery::default()
            },
            false => FileQuery {
                minecraft: Some(self.pack.version.clone()),
                loader: kind_of(&self.entry)
                    .is_none()
                    .then_some(self.pack.mod_loader),
                offset,
            },
        };
        let (source, id) = (self.entry.source.clone(), self.entry.id.clone());
        let task = Backend::global(cx).run(cx, move |_| async move {
            source.provider()?.files(&id, query).await
        });
        self.asking = Some(cx.spawn(async move |this, cx| {
            let page = task.await;
            let _ = this.update(cx, |this, cx| {
                this.asking = None;
                match (page, &mut this.files) {
                    (Ok(page), files) => {
                        let found = page.files.into_iter().map(Arc::new);
                        match files {
                            Loadable::Ready(files) => files.extend(found),
                            _ => *files = Loadable::Ready(found.collect()),
                        }
                        this.next = page.next;
                    }
                    // What is listed already stays, to ask for the rest again.
                    (Err(error), Loadable::Ready(_)) => {
                        snackbar::show(cx, SnackbarKind::Error, describe(error));
                    }
                    (Err(error), files) => *files = Loadable::Failed(describe(error)),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn list_all(&mut self, all: bool, cx: &mut Context<Self>) {
        self.all = all;
        self.files = Loadable::Loading;
        self.next = None;
        self.picked = None;
        self.scroll.set_offset(gpui::Point::default());
        self.ask(0, cx);
    }

    fn render_file(
        &self,
        index: usize,
        file: &Arc<ProjectFile>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let picked = self.picked.as_ref().is_some_and(|it| it.id == file.id);
        let is_there = self.installed.as_ref() == Some(&file.id);
        let row = file_row(index, file, picked, is_there);
        if is_there || !file.distributable {
            return row.cursor_default().into_any_element();
        }
        let file = file.clone();
        row.tab_index(0)
            .focus_visible(|this| this.border_color(crate::theme::palette().primary))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.picked = (!picked).then(|| file.clone());
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let files = match &self.files {
            Loadable::Ready(files) => files,
            Loadable::Failed(error) => return note(error.clone()).into_any_element(),
            Loadable::Idle | Loadable::Loading => {
                return h_flex()
                    .p_8()
                    .justify_center()
                    .child(widgets::circular_progress("versions-progress"))
                    .into_any_element();
            }
        };
        if files.is_empty() && self.next.is_none() {
            return note(t("noVersion")).into_any_element();
        }
        let more = self.next.map(|next| {
            let button = widgets::small_pill_button(
                "more-versions",
                Tone::Control,
                t("moreFiles"),
                Some(MdIcon::ExpandMore),
                cx,
            )
            .loading(self.asking.is_some())
            .on_click(cx.listener(move |this, _, _, cx| this.ask(next, cx)));
            h_flex().justify_center().child(button)
        });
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
}

impl Render for Versions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let all = self.all;
        let every = widgets::tick_row("all-versions", t("allFiles"), all.into())
            .debug_selector(|| "all-versions".into())
            .on_click(cx.listener(move |this, _, _, cx| this.list_all(!all, cx)))
            .child(
                div()
                    .min_w_0()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child(t("allFiles")),
            );
        let picked = self.picked.as_deref();
        let misfit = picked.and_then(|file| misfit_note(file, &self.pack));
        let height = dialog_height(window);
        v_flex()
            .gap_3()
            .min_w_0()
            .child(every)
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .id("versions")
                            .h(height)
                            .overflow_y_scroll()
                            .track_scroll(&self.scroll)
                            .pr_3()
                            .child(self.render_files(cx)),
                    )
                    .vertical_scrollbar(&self.scroll),
            )
            .when_some(misfit, |this, misfit| this.child(widgets::note(misfit)))
    }
}
