//! Installing a Quadrant Sync or Quadrant Share pack: first the question
//! whether it may replace a local pack, then the one about the files it brings.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use gpui::{App, Context, ElementId, Entity, SharedString, Window};
use quadrant_core::{
    events::HostEvent,
    install::modpack::Replaced,
    models::{CloudLink, InstalledModpack},
};

use super::{
    op::{Op, is_downloading},
    review::{self, Review},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask},
    events::HostEvents,
    i18n::{describe, t, t_with},
    local_packs::LocalPacks,
    ops::{Ended, InFlight},
    pages::content_words,
    snackbar::{self, SnackbarKind},
    theme::Tone,
    widgets::{self, Button},
};

pub struct Installer {
    /// How far each running download is, by the modpack's name, from the host's
    /// progress events. Quadrant Sync may be updating modpacks beside the one
    /// install the page runs.
    downloads: HashMap<String, f64>,
    /// Counts the installs asked for and the views left since, so a question
    /// whose answer comes too late isn't asked.
    asked: usize,
}

impl Installer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            match event {
                // Only an op's own answer confirms its success.
                HostEvent::ModpackDownloadProgress { modpack, progress }
                    if !progress.is_done() || is_downloading(modpack, cx) =>
                {
                    let share = progress.unfinished().fraction();
                    this.downloads.insert(modpack.clone(), share);
                }
                HostEvent::ModpackDownloadProgress { modpack, .. }
                | HostEvent::ModpackDownloadFailed { modpack } => {
                    this.downloads.remove(modpack);
                }
                _ => return,
            }
            cx.notify();
        })
        .detach();
        let ops = InFlight::global(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
            if let Op::Install { modpack, .. } = &ended.op {
                this.downloads.remove(&modpack.name);
                cx.notify();
            }
        })
        .detach();
        Self {
            downloads: HashMap::new(),
            asked: 0,
        }
    }

    /// How far the download of the modpack `name` is, from 0 to 1, while there
    /// is one.
    pub fn progress(&self, name: &str, cx: &App) -> Option<f64> {
        let known = self.downloads.get(name).copied();
        known.or_else(|| is_downloading(name, cx).then_some(0.))
    }

    /// Leaves the questions of an install unasked that is still finding out
    /// whether it has any. One without questions goes on.
    pub fn drop_questions(&mut self) {
        self.asked += 1;
    }

    /// The button that installs `modpack` as `name`, showing the download's
    /// progress while it runs.
    pub fn button(
        this: &Entity<Self>,
        id: impl Into<ElementId>,
        label: SharedString,
        modpack: Rc<InstalledModpack>,
        name: &str,
        link: Option<CloudLink>,
        cx: &mut App,
    ) -> Button {
        let (tone, label) = if is_downloading(name, cx) {
            let progress = this.read(cx).progress(name, cx).unwrap_or_default();
            (Tone::Control, format!("{:.2}%", progress * 100.).into())
        } else {
            (Tone::Positive, label)
        };
        let (this, name) = (this.clone(), name.to_string());
        widgets::pill_button(id, tone, label, Some(MdIcon::Download), cx).on_click(
            move |_, window, cx| {
                this.update(cx, |this, cx| {
                    this.install(modpack.clone(), name.clone(), link.clone(), window, cx)
                })
            },
        )
    }

    /// Installs `modpack` as `name` once its questions are answered. A second
    /// press or [`Self::drop_questions`] drops them.
    pub fn install(
        &mut self,
        modpack: Rc<InstalledModpack>,
        name: String,
        link: Option<CloudLink>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ops = InFlight::global(cx);
        let cloud_id = link.as_ref().map(|link| link.modpack_id.clone());
        let op = Op::Install {
            modpack: Box::new(InstalledModpack {
                name: name.clone(),
                ..(*modpack).clone()
            }),
            link,
        };
        if ops.read(cx).waits(&op) {
            return;
        }
        self.asked += 1;
        let asked = self.asked;
        let uploaded = review::has_uploaded_mods(&modpack.mods);
        let folder = name.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            let replaced = host.replaced_by_install(&folder, cloud_id.as_deref())?;
            let own_uploads = match uploaded {
                true => host.account().own_upload_hashes().await,
                false => HashSet::new(),
            };
            let replaces = match replaced {
                Replaced::Nothing | Replaced::OwnCopy => false,
                Replaced::ChangedCopy | Replaced::AnotherPack => true,
            };
            Ok((replaces, own_uploads))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // An install that started meanwhile made the pack's folder.
                if ops.read(cx).waits(&op) {
                    return;
                }
                let (replaces, own_uploads) = match result {
                    Ok(found) => found,
                    Err(error) => {
                        return snackbar::show(cx, SnackbarKind::Error, describe(error));
                    }
                };
                let review = Review::of(&modpack.mods, &own_uploads);
                if (replaces || !review.is_empty()) && this.asked != asked {
                    return;
                }
                if !replaces {
                    return start_reviewed(op, &name, review, window, cx);
                }
                let title = t_with("replaceModpackQuestion", &[("name", &name)]);
                let packs = LocalPacks::global(cx);
                let replaced = packs.read(cx).named(&name);
                let text = match replaced.is_some_and(|it| content_words::holds_packs(it)) {
                    true => "replaceModpackFilesText",
                    false => "replaceModpackText",
                };
                Ask::destructive(title, t("replace")).open(
                    dialog::text(t_with(text, &[("name", &name)])),
                    move |window, cx| start_reviewed(op, &name, review, window, cx),
                    window,
                    cx,
                );
            });
        })
        .detach();
    }
}

fn start_reviewed(op: Op, name: &str, review: Review, window: &mut Window, cx: &mut App) {
    if review.is_empty() {
        InFlight::start(op, cx);
    } else {
        confirm(op, name, review, window, cx);
    }
}

/// Asks before installing the pack `name` that brings files Quadrant can't
/// verify or mods from links.
pub fn confirm(op: Op, name: &str, review: Review, window: &mut Window, cx: &mut App) {
    let title = t_with("reviewInstallTitle", &[("name", name)]);
    let notes = move |_: &App| review::warnings("install-review", &review);
    Ask::new(title, t("reviewInstallAnyway")).notes(notes).open(
        dialog::text(t("reviewInstallText")),
        move |_, cx| {
            InFlight::start(op, cx);
        },
        window,
        cx,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::AppContext as _;
    use quadrant_core::{events::Progress, models::ModLoader};

    #[gpui::test]
    fn each_download_moves_its_own_modpacks_progress(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        let installer = cx.update(|_, cx| {
            let install = Op::Install {
                modpack: Box::new(InstalledModpack {
                    mod_config_version: "2".into(),
                    quadrant_version: String::new(),
                    name: "Alpha".into(),
                    version: "1.21.1".into(),
                    mod_loader: ModLoader::Fabric,
                    mods: Vec::new(),
                    server: None,
                }),
                link: None,
            };
            InFlight::global(cx).update(cx, |ops, cx| ops.preview([install], cx));
            cx.new(Installer::new)
        });
        let mut shown_after = |modpack: &str, progress| {
            let modpack = modpack.to_string();
            let event = HostEvent::ModpackDownloadProgress { modpack, progress };
            crate::events::report(event, &mut cx);
            installer.read_with(&cx, |installer, cx| {
                ["Alpha", "Beta"].map(|name| installer.progress(name, cx))
            })
        };

        // The page installs Alpha, and Quadrant Sync updates Beta meanwhile.
        assert_eq!(
            shown_after("Beta", Progress::new(0.75)),
            [Some(0.), Some(0.75)]
        );
        assert_eq!(
            shown_after("Alpha", Progress::new(0.25)),
            [Some(0.25), Some(0.75)]
        );
        assert_eq!(shown_after("Beta", Progress::DONE), [Some(0.25), None]);
        assert_eq!(shown_after("Alpha", Progress::DONE), [Some(0.99), None]);
    }
}
