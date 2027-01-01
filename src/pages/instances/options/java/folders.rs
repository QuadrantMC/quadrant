//! The folders with Javas of the user's own. They are a setting, and every
//! Java in them is among the versions that can be chosen.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, InteractiveElement as _, IntoElement as _, PathPromptOptions,
    SharedString, Task, Window,
};
use quadrant_core::{
    launcher::java::{self, Java},
    settings::JAVA_FOLDERS,
};

use super::{OptionsForm, described};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    instances,
    loadable::Loadable,
    pages::{dialog_choice, instances::ui, setting_rows},
    snackbar::{self, SnackbarKind},
    theme::Tone,
    widgets::{self, Round},
};

struct Folder {
    path: String,
    javas: Loadable<Vec<Java>>,
}

pub struct Folders {
    known: Vec<Folder>,
    reading: Task<()>,
}

impl Folders {
    pub fn new() -> Self {
        Self {
            known: Vec::new(),
            reading: Task::ready(()),
        }
    }

    /// Each Java once, though one folder can be in another.
    pub fn javas(&self) -> Vec<&Java> {
        let mut javas: Vec<&Java> = Vec::new();
        for folder in &self.known {
            if let Loadable::Ready(found) = &folder.javas {
                for java in found {
                    if javas.iter().all(|other| other.program != java.program) {
                        javas.push(java);
                    }
                }
            }
        }
        javas
    }

    pub fn has(&self, program: &Path) -> bool {
        self.javas().iter().any(|java| java.program == program)
    }
}

impl OptionsForm {
    /// The form is shown again. Meanwhile a folder can have changed, and the
    /// network can be back.
    pub fn revalidate_java(&mut self, cx: &mut Context<Self>) {
        self.java.releases.retry();
        self.read_java_folders(cx);
        cx.notify();
    }

    /// Shows the folders there are now and looks into them. What was found
    /// before stays until then.
    pub(in super::super) fn read_java_folders(&mut self, cx: &mut Context<Self>) {
        let folders = Backend::global(cx).run(cx, |host| async move {
            let mut folders = Vec::new();
            for path in host.setting(&JAVA_FOLDERS)? {
                let javas = java::in_folder(path.as_ref()).await;
                folders.push(Folder {
                    path,
                    javas: Loadable::from_result(javas),
                });
            }
            Ok(folders)
        });
        self.java.folders.reading = cx.spawn(async move |form, cx| {
            let folders = folders.await;
            let _ = form.update(cx, |form, cx| match folders {
                Ok(folders) => {
                    form.java.folders.known = folders;
                    cx.notify();
                }
                Err(error) => log::warn!("Couldn't tell the folders of Javas: {error:#}"),
            });
        });
    }

    fn choose_java_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t("javaFolderAdd")),
        });
        cx.spawn_in(window, async move |form, cx| {
            let chosen = dialog_choice(chosen.await);
            let _ = form.update(cx, |form, cx| match chosen {
                Ok(Some(paths)) => {
                    if let Some(folder) = paths.into_iter().next() {
                        form.add_java_folder(folder, cx);
                    }
                }
                Ok(None) => {}
                Err(error) => instances::fail(error, cx),
            });
        })
        .detach();
    }

    /// Adds `folder` if there is a Java in it.
    pub fn add_java_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        let path = folder.to_string_lossy().into_owned();
        let found = Backend::global(cx).run(cx, |_| async move { java::in_folder(&folder).await });
        cx.spawn(async move |form, cx| {
            let added = match found.await {
                Ok(javas) => {
                    let change = cx.update(|cx| {
                        Backend::global(cx).change_settings(cx, move |values| {
                            let mut folders = JAVA_FOLDERS.read(values);
                            if !folders.contains(&path) {
                                folders.push(path);
                                JAVA_FOLDERS.write(values, folders);
                            }
                        })
                    });
                    change.await.map(|()| listed(&javas))
                }
                Err(error) => Err(error),
            };
            let _ = form.update(cx, |form, cx| form.read_java_folders(cx));
            cx.update(|cx| match added {
                Ok(javas) => {
                    let text = t_with("javaFolderAdded", &[("java", &javas)]);
                    snackbar::show(cx, SnackbarKind::Success, text);
                }
                Err(error) => instances::fail(error, cx),
            });
        })
        .detach();
    }

    /// Takes the folder out of the list. Nothing in it changes.
    fn remove_java_folder(&mut self, path: String, cx: &mut Context<Self>) {
        let change = Backend::global(cx).change_settings(cx, move |values| {
            let mut folders = JAVA_FOLDERS.read(values);
            folders.retain(|folder| *folder != path);
            JAVA_FOLDERS.write(values, folders);
        });
        cx.spawn(async move |form, cx| {
            let removed = change.await;
            let _ = form.update(cx, |form, cx| {
                if let Err(error) = removed {
                    instances::fail(error, cx);
                }
                form.read_java_folders(cx);
            });
        })
        .detach();
    }

    pub(super) fn render_java_folders(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let style = self.style();
        let add = match style {
            ui::Style::Cards => widgets::small_pill_button(
                "add-java-folder",
                Tone::Control,
                t("javaFolderAdd"),
                None,
                cx,
            ),
            ui::Style::Settings => {
                setting_rows::button("add-java-folder", Tone::Control, t("javaFolderAdd"), cx)
            }
        };
        let add = add
            .debug_selector(|| "add-java-folder".into())
            .on_click(cx.listener(|this, _, window, cx| this.choose_java_folder(window, cx)));
        let hint = style.hint(t("javaFoldersHint"));
        let mut rows = vec![style.row(t("javaFolders"), Some(hint), add)];
        for (place, folder) in self.java.folders.known.iter().enumerate() {
            let found = match &folder.javas {
                Loadable::Idle | Loadable::Loading => SharedString::default(),
                Loadable::Ready(javas) => listed(javas),
                Loadable::Failed(error) => error.clone(),
            };
            let path = folder.path.clone();
            let label = t("javaFolderRemove");
            let remove = widgets::round_button(
                ("remove-java-folder", place),
                Tone::Control,
                MdIcon::Close,
                Round::Window,
                cx,
            )
            .debug_selector(move || format!("remove-java-folder-{place}"))
            .accessibility_label(label.clone())
            .tooltip(label)
            .on_click(cx.listener(move |this, _, _, cx| this.remove_java_folder(path.clone(), cx)));
            rows.push(style.row(folder.path.clone().into(), Some(style.hint(found)), remove));
        }
        rows.into_iter().map(|row| row.into_any_element()).collect()
    }
}

/// "Java 21.0.5, GraalVM · Java 17.0.2"
fn listed(javas: &[Java]) -> SharedString {
    let javas: Vec<_> = javas.iter().map(described).collect();
    javas.join(" · ").into()
}
