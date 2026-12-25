//! Installing a Quadrant Sync or Quadrant Share pack, after the desktop app's
//! `useReviewedModpackInstall`: first the question whether it may replace a
//! local pack, then the one about the files it brings.

use std::{collections::HashSet, rc::Rc};

use gpui::{App, Context, ElementId, Entity, SharedString, Window};
use gpui_component::button::Button;
use quadrant_core::{
    events::HostEvent,
    install::modpack::Replaced,
    models::{CloudLink, InstalledModpack},
};

use super::{
    op::Op,
    review::{self, Review},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask},
    events::HostEvents,
    i18n::{describe, t, t_with},
    ops::{Ended, InFlight},
    snackbar::{self, SnackbarKind},
    theme::Tone,
    widgets,
};

pub struct Installer {
    /// How far the running download is, from the host's progress events.
    progress: Option<f64>,
    /// Counts the installs asked for and the views left since, so a question
    /// whose answer comes too late isn't asked.
    asked: usize,
}

impl Installer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            // Quadrant Sync may be updating another modpack meanwhile.
            if let HostEvent::ModpackDownloadProgress { modpack, progress } = event
                && installs(modpack, cx)
            {
                // Only the op's own answer confirms success.
                this.progress = Some(progress.unfinished().fraction());
                cx.notify();
            }
        })
        .detach();
        let ops = InFlight::global(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
            if matches!(ended.op, Op::Install { .. }) {
                this.progress = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            progress: None,
            asked: 0,
        }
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
        let (tone, label) = if installs(name, cx) {
            let progress = this.read(cx).progress.unwrap_or_default();
            (Tone::Neutral, format!("{:.2}%", progress * 100.).into())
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
                Ask::destructive(title, t("replace")).open(
                    dialog::text(t_with("replaceModpackText", &[("name", &name)])),
                    move |window, cx| start_reviewed(op, &name, review, window, cx),
                    window,
                    cx,
                );
            });
        })
        .detach();
    }
}

/// Whether a pack named `name` is being installed.
fn installs(name: &str, cx: &mut App) -> bool {
    InFlight::global(cx)
        .read(cx)
        .any(|op| matches!(op, Op::Install { modpack, .. } if modpack.name == name))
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
    Ask::new(title, t("reviewInstallAnyway")).open(
        move |_, _| review::warnings("install-review", &review),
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
    fn only_the_installed_modpacks_download_moves_its_progress(cx: &mut gpui::TestAppContext) {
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
            installer.read_with(&cx, |installer, _| installer.progress)
        };

        assert_eq!(shown_after("Alpha", Progress::new(0.25)), Some(0.25));
        assert_eq!(shown_after("Beta", Progress::new(0.75)), Some(0.25));
        assert_eq!(shown_after("Beta", Progress::DONE), Some(0.25));
        assert_eq!(shown_after("Alpha", Progress::DONE), Some(0.99));
    }
}
