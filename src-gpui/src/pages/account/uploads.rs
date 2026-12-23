//! The account's uploaded mods, after the desktop app's `ModUploadsPage`:
//! its usage against its limits, and each file with its download link and a
//! way to delete it.

use gpui::{
    ClipboardItem, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Task, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::account::mod_uploads::{ModUpload, ModUploads};
#[cfg(test)]
use quadrant_core::account::mod_uploads::{UploadLimits, UploadUsage};

use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask},
    i18n::{describe, t, t_with},
    loadable::Loadable,
    pages::{
        installed_content::{format_date, format_size},
        mod_uploads::usage_line,
    },
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    web, widgets,
};

pub struct UploadsSection {
    uploads: Loadable<ModUploads>,
    /// Why the last listing after the first one failed; the list it would
    /// have replaced stays.
    refresh_failed: Option<SharedString>,
    /// Uploads being deleted, by id.
    deleting: Vec<String>,
    /// The newest listing; replacing it drops a stale answer.
    listing: Task<()>,
}

impl UploadsSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            uploads: Loadable::Loading,
            refresh_failed: None,
            deleting: Vec::new(),
            listing: Task::ready(()),
        };
        section.refresh(cx);
        section
    }

    pub fn has_files(&self) -> bool {
        matches!(&self.uploads, Loadable::Ready(uploads) if !uploads.files.is_empty())
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.uploads.reload();
        let task =
            Backend::global(cx).run(
                cx,
                |host| async move { host.account().get_mod_uploads().await },
            );
        self.listing = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.show(result);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn show(&mut self, result: anyhow::Result<ModUploads>) {
        self.refresh_failed = None;
        match (result, &self.uploads) {
            (Err(error), Loadable::Ready(_)) => {
                let message = t_with("uploadRefreshFailed", &[("error", &describe(error))]);
                self.refresh_failed = Some(message);
            }
            (result, _) => self.uploads = Loadable::from_result(result),
        }
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        if self.deleting.contains(&id) {
            return;
        }
        self.deleting.push(id.clone());
        let task = Backend::global(cx).run(cx, {
            let id = id.clone();
            move |host| async move { host.account().delete_mod_upload(&id).await }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.deleting.retain(|deleting| *deleting != id);
                if let Err(error) = result {
                    snackbar::show(cx, SnackbarKind::Error, describe(error));
                }
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn confirm_delete(&mut self, upload: &ModUpload, window: &mut Window, cx: &mut Context<Self>) {
        let section = cx.entity();
        let id = upload.id.clone();
        let title = t_with("uploadedModDeleteTitle", &[("name", &upload.file_name)]);
        Ask::destructive(title, t("delete")).open(
            dialog::text(t("uploadedModDeleteText")),
            move |_, cx| section.update(cx, |section, cx| section.delete(id, cx)),
            window,
            cx,
        );
    }
}

/// "3MB · 12/01/26, 10:00": an upload's size and when it was made.
fn describe_upload(upload: &ModUpload) -> String {
    let created = chrono::DateTime::parse_from_rfc3339(&upload.created_at)
        .ok()
        .and_then(|date| format_date(date.timestamp_millis()))
        .unwrap_or_else(|| upload.created_at.clone());
    format!("{} · {created}", format_size(upload.size))
}

impl Render for UploadsSection {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let body = match &self.uploads {
            Loadable::Failed(error) => div()
                .mt_2()
                .text_center()
                .font_weight(FontWeight::NORMAL)
                .child(error.clone())
                .into_any_element(),
            Loadable::Idle | Loadable::Loading => h_flex()
                .mt_2()
                .justify_center()
                .child(widgets::circular_progress("uploads-progress"))
                .into_any_element(),
            Loadable::Ready(uploads) => {
                let rows = uploads.files.iter().enumerate().map(|(index, upload)| {
                    let deleting = self.deleting.contains(&upload.id);
                    let pressed = upload.clone();
                    let link = upload.download_url.clone();
                    let download = upload.download_url.clone();
                    h_flex()
                        .debug_selector(|| format!("upload-{index}"))
                        .flex_wrap()
                        .items_center()
                        .gap_x_3()
                        .gap_y_2()
                        .p_3()
                        .rounded(rems(1.5))
                        .bg(p.page)
                        .child(
                            v_flex()
                                .flex_1()
                                .flex_basis(rems(15.))
                                .min_w_0()
                                .child(
                                    div()
                                        .font_weight(FontWeight::BOLD)
                                        .child(upload.file_name.clone()),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(p.text_muted)
                                        .child(describe_upload(upload)),
                                ),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    widgets::small_pill_button(
                                        ("copy-upload-link", index),
                                        Tone::Neutral,
                                        t("uploadedModCopyLink"),
                                        Some(MdIcon::ContentCopy),
                                        cx,
                                    )
                                    .h_9()
                                    .on_click(
                                        move |_, _, cx| {
                                            cx.write_to_clipboard(ClipboardItem::new_string(
                                                link.clone(),
                                            ));
                                            snackbar::show(
                                                cx,
                                                SnackbarKind::Success,
                                                t("uploadedModLinkCopied"),
                                            );
                                        },
                                    ),
                                )
                                .child(
                                    widgets::small_pill_button(
                                        ("download-upload", index),
                                        Tone::Neutral,
                                        t("uploadedModDownload"),
                                        Some(MdIcon::Download),
                                        cx,
                                    )
                                    .h_9()
                                    .on_click(move |_, _, cx| web::open_external(&download, cx)),
                                )
                                .child(
                                    widgets::small_pill_button(
                                        ("delete-upload", index),
                                        Tone::Destructive,
                                        t("delete"),
                                        Some(MdIcon::Delete),
                                        cx,
                                    )
                                    .h_9()
                                    .loading(deleting)
                                    .on_click(cx.listener(
                                        move |this, _, window, cx| {
                                            this.confirm_delete(&pressed, window, cx)
                                        },
                                    )),
                                ),
                        )
                });
                v_flex()
                    .font_weight(FontWeight::NORMAL)
                    .child(
                        div()
                            .mt_1()
                            .text_center()
                            .text_sm()
                            .text_color(p.text_muted)
                            .child(usage_line(uploads)),
                    )
                    .when_some(self.refresh_failed.clone(), |this, message| {
                        this.child(
                            div()
                                .mt_3()
                                .text_center()
                                .text_sm()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(p.text_danger)
                                .child(message),
                        )
                    })
                    .child(if uploads.files.is_empty() {
                        div()
                            .mt_3()
                            .text_center()
                            .child(t("uploadedModsEmpty"))
                            .into_any_element()
                    } else {
                        v_flex().mt_3().gap_2().children(rows).into_any_element()
                    })
                    .into_any_element()
            }
        };
        v_flex()
            .w_full()
            .p_4()
            .rounded(theme::radius_card())
            .bg(p.surface)
            .child(body)
    }
}

#[cfg(test)]
impl UploadsSection {
    /// The page with `count` uploads, without asking the server.
    pub fn with_uploads(count: usize) -> Self {
        let files: Vec<_> = (0..count)
            .map(|index| ModUpload {
                id: index.to_string(),
                ..tests::upload()
            })
            .collect();
        Self {
            uploads: Loadable::Ready(ModUploads {
                can_upload: true,
                limits: UploadLimits {
                    max_file_size: 50 << 20,
                    max_file_count: 25,
                    max_total_size: 500 << 20,
                },
                usage: UploadUsage {
                    file_count: count as u64,
                    total_size: files.iter().map(|file| file.size).sum(),
                },
                files,
            }),
            refresh_failed: None,
            deleting: Vec::new(),
            listing: Task::ready(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failed_refresh_keeps_the_list() {
        let mut section = UploadsSection::with_uploads(2);
        section.show(Err(anyhow::anyhow!("offline")));
        assert!(section.has_files());
        assert!(section.refresh_failed.is_some());

        let Loadable::Ready(uploads) = UploadsSection::with_uploads(0).uploads else {
            unreachable!()
        };
        section.show(Ok(uploads));
        assert!(!section.has_files());
        assert!(section.refresh_failed.is_none());
    }

    pub fn upload() -> ModUpload {
        ModUpload {
            id: "1".into(),
            sha512: "h".into(),
            size: 3 << 20,
            file_name: "Mine.jar".into(),
            created_at: "not a date".into(),
            download_url: String::new(),
        }
    }

    #[test]
    fn an_upload_reads_as_its_size_and_date() {
        assert_eq!(describe_upload(&upload()), "3MB · not a date");
    }
}
