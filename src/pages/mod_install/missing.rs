//! The dialog for the files of a modpack that only its player can download. They
//! can be dropped on it too.

use std::path::PathBuf;

use gpui::{
    AnyElement, App, AppContext as _, Context, ExternalPaths, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::pack_file::missing::MissingFile;

use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{Ask, Ready},
    i18n::{describe, t, t_count, t_with},
    pages::dialog_choice,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    web,
    widgets::{self, Button},
};

/// Lists `files`, which `modpack` misses, and takes them as they arrive. The
/// modpack remembers those that are still missing when the dialog closes.
pub fn open(modpack: String, files: Vec<MissingFile>, window: &mut Window, cx: &mut App) {
    let title = t_count("missingTitle", files.len(), &[]);
    let list = cx.new(|cx| MissingFiles::new(modpack, files, window, cx));
    Ask::new(title, t("missingDone")).open_form(
        move |_, _| list.clone(),
        |_| Ready::Yes,
        |id, window, cx| window.close_dialog_by_id(id, cx),
        window,
        cx,
    );
}

struct Row {
    file: MissingFile,
    is_added: bool,
    /// Whether its page was opened.
    is_awaited: bool,
}

pub struct MissingFiles {
    modpack: String,
    rows: Vec<Row>,
    /// Where the browser puts what it downloads.
    folder: Option<PathBuf>,
    /// While files are looked at.
    is_looking: bool,
}

impl MissingFiles {
    fn new(
        modpack: String,
        files: Vec<MissingFile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Back from the browser, the file may be there.
        cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() && this.rows.iter().any(Row::is_waited_for) {
                this.look(false, cx);
            }
        })
        .detach();
        let row = |file| Row {
            file,
            is_added: false,
            is_awaited: false,
        };
        Self {
            modpack,
            rows: files.into_iter().map(row).collect(),
            folder: dirs::download_dir(),
            is_looking: false,
        }
    }

    fn wanted(&self) -> Vec<MissingFile> {
        let wanted = self.rows.iter().filter(|row| !row.is_added);
        wanted.map(|row| row.file.clone()).collect()
    }

    fn added(&mut self, keys: &[String]) {
        for row in &mut self.rows {
            row.is_added |= keys.contains(&row.file.key);
        }
    }

    /// The first whose page wasn't opened yet, or else the first that is still
    /// missing.
    fn next(&self) -> Option<usize> {
        let has_page = |row: &Row| !row.is_added && row.file.page.is_some();
        let fresh = |row: &Row| has_page(row) && !row.is_awaited;
        let rows = &self.rows;
        rows.iter()
            .position(fresh)
            .or_else(|| rows.iter().position(has_page))
    }

    fn open_page(&mut self, index: usize, cx: &mut Context<Self>) {
        let row = &mut self.rows[index];
        if let Some(page) = &row.file.page {
            web::open_external(page, cx);
            row.is_awaited = true;
            cx.notify();
        }
    }

    /// Looks once whether the folder has any of them. `asked` says so if it
    /// doesn't.
    fn look(&mut self, asked: bool, cx: &mut Context<Self>) {
        let Some(folder) = self.folder.clone().filter(|_| !self.is_looking) else {
            return;
        };
        let (modpack, wanted) = (self.modpack.clone(), self.wanted());
        let task = Backend::global(cx).run(cx, move |host| async move {
            host.look_for_missing_files(modpack, wanted, folder).await
        });
        self.is_looking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.is_looking = false;
                match result {
                    Ok(looked) => {
                        this.added(&looked.taken);
                        if let Some(error) = looked.refused {
                            snackbar::show(cx, SnackbarKind::Error, describe(error));
                        } else if looked.taken.is_empty() && asked {
                            snackbar::show(cx, SnackbarKind::Neutral, t("missingNotFound"));
                        }
                    }
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn choose_folder(&mut self, cx: &mut Context<Self>) {
        self.choose(false, cx, |this, paths, cx| {
            this.folder = paths.into_iter().next();
            this.look(true, cx);
        });
    }

    fn choose_files(&mut self, cx: &mut Context<Self>) {
        self.choose(true, cx, Self::take);
    }

    fn choose(
        &mut self,
        files: bool,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<PathBuf>, &mut Context<Self>) + 'static,
    ) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories: !files,
            multiple: files,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let chosen = dialog_choice(chosen.await);
            let _ = this.update(cx, |this, cx| match chosen {
                Ok(Some(paths)) => then(this, paths, cx),
                Ok(None) => {}
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
        })
        .detach();
    }

    /// Takes each of these files for the missing one that it is.
    fn take(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let (modpack, wanted) = (self.modpack.clone(), self.wanted());
        let task = Backend::global(cx).run(cx, move |host| async move {
            let mut taken = Vec::new();
            let mut refused = None;
            for path in paths {
                match host
                    .take_missing_file(modpack.clone(), wanted.clone(), path)
                    .await
                {
                    Ok(key) => taken.push(key),
                    Err(error) => refused = Some(error),
                }
            }
            Ok((taken, refused))
        });
        self.is_looking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.is_looking = false;
                let refused = match result {
                    Ok((taken, refused)) => {
                        this.added(&taken);
                        refused
                    }
                    Err(error) => Some(error),
                };
                if let Some(error) = refused {
                    snackbar::show(cx, SnackbarKind::Error, describe(error));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Goes without those that are still missing.
    fn leave_out(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let modpack = self.modpack.clone();
        let keys: Vec<_> = self.wanted().into_iter().map(|file| file.key).collect();
        let left_out = keys.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            host.leave_out_missing_files(&modpack, &keys)
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    this.rows.retain(|row| !left_out.contains(&row.file.key));
                    window.close_dialog(cx);
                }
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
        })
        .detach();
    }

    fn render_row(&self, index: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette();
        let status = if row.is_added {
            widgets::badge(
                t("missingAdded"),
                Some(MdIcon::Check),
                p.modrinth_pill_fill,
                p.modrinth_pill_text,
            )
            .into_any_element()
        } else if row.file.page.is_some() {
            widgets::small_pill_button(
                ("missing-page", index),
                if row.is_awaited {
                    Tone::Neutral
                } else {
                    Tone::Control
                },
                t("missingOpenPage"),
                Some(MdIcon::OpenInNew),
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_page(index, cx)))
            .into_any_element()
        } else {
            div().into_any_element()
        };
        let note = if row.is_added {
            None
        } else if !row.file.can_be_taken() {
            Some(t("missingByHand"))
        } else if row.file.page.is_none() {
            Some(t("missingNoPage"))
        } else if row.is_awaited {
            Some(t("missingWaiting"))
        } else {
            None
        };
        let file_name = Some(row.file.file_name.clone())
            .filter(|name| !name.is_empty() && *name != row.file.name);
        h_flex()
            .debug_selector(|| format!("missing-{}", row.file.key))
            .gap_3()
            .p_3()
            .rounded(theme::radius_tile())
            .bg(p.card)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .truncate()
                            .child(row.file.name.clone()),
                    )
                    .children(
                        file_name
                            .map(SharedString::from)
                            .into_iter()
                            .chain(note)
                            .map(|line| div().text_xs().text_color(p.text_muted).child(line)),
                    ),
            )
            .child(status)
            .into_any_element()
    }
}

impl Row {
    fn is_waited_for(&self) -> bool {
        self.is_awaited && !self.is_added
    }
}

impl Render for MissingFiles {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_done = self.rows.iter().all(|row| row.is_added);
        let rows: Vec<_> = self.rows.iter().enumerate().collect();
        let rows: Vec<_> = rows
            .into_iter()
            .map(|(index, row)| self.render_row(index, row, cx))
            .collect();
        let button = |id: &'static str, label: &str, tone: Tone, icon: MdIcon| -> Button {
            widgets::small_pill_button(id, tone, t(label), Some(icon), cx)
                .map(widgets::disabled_when(self.is_looking))
        };
        let next = self.next().map(|index| {
            button(
                "missing-next",
                "missingOpenNext",
                Tone::Primary,
                MdIcon::OpenInNew,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.open_page(index, cx)))
        });
        let actions = h_flex()
            .flex_wrap()
            .gap_2()
            .children(next)
            .when(self.folder.is_some(), |this| {
                this.child(
                    button(
                        "missing-look",
                        "missingLook",
                        Tone::Control,
                        MdIcon::Refresh,
                    )
                    .loading(self.is_looking)
                    .on_click(cx.listener(|this, _, _, cx| this.look(true, cx))),
                )
            })
            .child(
                button(
                    "missing-folder",
                    "missingOtherFolder",
                    Tone::Control,
                    MdIcon::Folder,
                )
                .on_click(cx.listener(|this, _, _, cx| this.choose_folder(cx))),
            )
            .child(
                button(
                    "missing-files",
                    "missingChooseFiles",
                    Tone::Control,
                    MdIcon::FileDownload,
                )
                .on_click(cx.listener(|this, _, _, cx| this.choose_files(cx))),
            )
            .child(
                button(
                    "missing-leave-out",
                    "missingLeaveOut",
                    Tone::Control,
                    MdIcon::Close,
                )
                .on_click(cx.listener(|this, _, window, cx| this.leave_out(window, cx))),
            );
        let looks_in = self.folder.as_ref().map(|folder| {
            t_with(
                "missingLooksIn",
                &[("folder", &folder.display().to_string())],
            )
        });
        let text = if is_done {
            t("missingAllThere")
        } else {
            t("missingText")
        };
        v_flex()
            .debug_selector(|| "missing-files".into())
            .min_w_0()
            .rounded(theme::radius_tile())
            .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(theme::palette().option_hover))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.take(paths.paths().to_vec(), cx);
            }))
            .gap_3()
            .child(text)
            .child(
                v_flex()
                    .id("missing-rows")
                    .max_h(rems(20.))
                    .overflow_y_scroll()
                    .gap_2()
                    .children(rows),
            )
            .when(!is_done, |this| {
                this.children(looks_in.map(|line| {
                    div()
                        .text_xs()
                        .text_color(theme::palette().text_muted)
                        .child(line)
                }))
                .child(actions)
            })
    }
}

#[cfg(test)]
mod tests {
    use gpui::{FileDropEvent, InputEvent as _};
    use quadrant_core::models::ModLoader;

    use super::*;
    use crate::{pages::mod_install::tests::from_host, test_app};

    /// What an import notes of three files with the contents `abc`, `b` and
    /// `c`, all of which the modpack says no address of.
    const NOTED: &str = r#"[
        {"from":"elsewhere","path":"mods/a.jar","size":3,"isOptional":false,
         "sha1":"a9993e364706816aba3e25717850c26c9cd0d89d"},
        {"from":"elsewhere","path":"mods/b.jar","size":1,"isOptional":false,
         "sha1":"e9d71f5ee7c92d6dc9e92ffdad17b8bd49418f98"},
        {"from":"elsewhere","path":"mods/c.jar","size":1,"isOptional":false,
         "sha1":"84a516841ba77a5b4648de2cd0dfcb30ea46dbb4"}
    ]"#;

    #[gpui::test]
    fn what_arrives_in_the_folder_is_added_and_the_rest_can_be_left_out(
        cx: &mut gpui::TestAppContext,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("mc/modpacks/Pack");
        let downloads = dir.path().join("downloads");
        std::fs::create_dir(&downloads).unwrap();
        let (list, mut cx) = test_app::open(dir.path(), cx, |window, cx| {
            MissingFiles::new("Pack".to_string(), Vec::new(), window, cx)
        });
        let cx = &mut cx;
        let noted = pack.join(".quadrantMissing.json");
        let files = from_host(cx, {
            let noted = noted.clone();
            move |host| async move {
                host.create_modpack("Pack".into(), "1.21.1".into(), ModLoader::Fabric)
                    .await?;
                std::fs::write(noted, NOTED)?;
                host.missing_files("Pack").await
            }
        });
        list.update_in(cx, |list, window, cx| {
            *list = MissingFiles::new("Pack".to_string(), files, window, cx);
            list.folder = Some(downloads.clone());
            assert_eq!(list.next(), None, "none has a page");
            for row in &mut list.rows {
                row.file.page = Some("https://www.curseforge.com/projects/1".to_string());
            }
            assert_eq!(list.next(), Some(0));
            list.rows[0].is_awaited = true;
            assert_eq!(list.next(), Some(1), "one that wasn't opened yet");
        });

        std::fs::write(downloads.join("a (1).jar"), "abc").unwrap();
        std::fs::write(downloads.join("b.jar"), "x").unwrap();
        list.update(cx, |list, cx| list.look(true, cx));
        test_app::wait_for(cx, "the file that arrived", |cx| {
            list.read_with(cx, |list, _| list.rows[0].is_added)
        });
        assert_eq!(std::fs::read(pack.join("a.jar")).unwrap(), b"abc");
        assert!(!pack.join("b.jar").exists(), "another file with its name");
        list.read_with(cx, |list, _| assert_eq!(list.wanted().len(), 2));

        let dropped = dir.path().join("elsewhere.jar");
        std::fs::write(&dropped, "b").unwrap();
        let position = cx.debug_bounds("missing-files").unwrap().center();
        let paths = ExternalPaths([dropped].into_iter().collect());
        for event in [
            FileDropEvent::Entered { position, paths },
            FileDropEvent::Submit { position },
        ] {
            cx.update(|window, cx| window.dispatch_event(event.to_platform_input(), cx));
            cx.run_until_parked();
        }
        test_app::wait_for(cx, "the file that was dropped", |cx| {
            list.read_with(cx, |list, _| list.rows[1].is_added)
        });
        assert_eq!(std::fs::read(pack.join("b.jar")).unwrap(), b"b");

        list.update_in(cx, |list, window, cx| list.leave_out(window, cx));
        test_app::wait_for(cx, "the rest to be left out", |cx| {
            list.read_with(cx, |list, _| list.rows.len() == 2)
        });
        assert!(!noted.exists());
    }
}
