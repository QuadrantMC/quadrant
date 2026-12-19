//! The account's uploaded mods, after the desktop app's `ModUploadsPage`:
//! its usage against its limits, and each file with its download link and a
//! way to delete it.

use gpui::{
    ClipboardItem, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, StatefulInteractiveElement as _, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::account::mod_uploads::{ModUpload, ModUploads};
#[cfg(test)]
use quadrant_core::account::mod_uploads::{UploadLimits, UploadUsage};

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_with},
    loadable::Loadable,
    pages::{
        installed_content::{format_date, format_size},
        mod_uploads::{confirm, usage_line},
    },
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    web,
};

pub struct UploadsSection {
    uploads: Loadable<ModUploads>,
    /// Uploads being deleted, by id.
    deleting: Vec<String>,
    /// Uploads whose tag is being changed, by id.
    tagging: Vec<String>,
    /// The newest listing; replacing it drops a stale answer.
    listing: Task<()>,
}

impl UploadsSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            uploads: Loadable::Loading,
            deleting: Vec::new(),
            tagging: Vec::new(),
            listing: Task::ready(()),
        };
        section.refresh(cx);
        section
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.uploads.reload();
        let task = Backend::global(cx).run(cx, |host| async move { host.get_mod_uploads().await });
        self.listing = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.uploads = Loadable::from_result(result);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        if self.deleting.contains(&id) {
            return;
        }
        self.deleting.push(id.clone());
        let task = Backend::global(cx).run(cx, {
            let id = id.clone();
            move |host| async move { host.delete_mod_upload(id).await }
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

    /// Tags or untags an upload as adult content.
    fn tag(&mut self, id: String, nsfw: bool, cx: &mut Context<Self>) {
        if self.tagging.contains(&id) {
            return;
        }
        self.tagging.push(id.clone());
        let task = Backend::global(cx).run(cx, {
            let id = id.clone();
            move |host| async move { host.tag_mod_upload(id, nsfw).await }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.tagging.retain(|tagging| *tagging != id);
                match result {
                    Ok(tagged) => {
                        if let Loadable::Ready(uploads) = &mut this.uploads
                            && let Some(upload) =
                                uploads.files.iter_mut().find(|upload| upload.id == id)
                        {
                            *upload = tagged;
                        }
                    }
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn render_tag(
        &self,
        index: usize,
        upload: &ModUpload,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let nsfw = upload.nsfw;
        let id = upload.id.clone();
        h_flex()
            .id(("upload-nsfw-row", index))
            .mt_2()
            .gap_2()
            .items_center()
            .text_sm()
            .cursor_pointer()
            .when(self.tagging.contains(&upload.id), |this| this.opacity(0.5))
            .on_click(cx.listener(move |this, _, _, cx| this.tag(id.clone(), !nsfw, cx)))
            .child(theme::checkbox(("upload-nsfw", index), nsfw))
            .child(t("uploadNsfw"))
    }

    /// Opens an upload in the browser, through a link that needs no session.
    fn download(&mut self, id: String, cx: &mut Context<Self>) {
        let task =
            Backend::global(cx).run(cx, |host| async move { host.mod_upload_link(id).await });
        cx.spawn(async move |_, cx| {
            let result = task.await;
            cx.update(|cx| match result {
                Ok(link) => web::open_external(&link, cx),
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
        })
        .detach();
    }

    fn confirm_delete(&mut self, upload: &ModUpload, window: &mut Window, cx: &mut Context<Self>) {
        let section = cx.entity();
        let id = upload.id.clone();
        confirm(
            t_with("uploadedModDeleteTitle", &[("name", &upload.file_name)]),
            t("uploadedModDeleteText"),
            t("delete"),
            move |_, cx| section.update(cx, |section, cx| section.delete(id.clone(), cx)),
            |_, _| {},
            window,
            cx,
        );
    }
}

/// Who decided against or above the owner's own tag, if anyone did: an
/// admin, or the majority of the file's uploaders.
fn decision_key(upload: &ModUpload) -> Option<&'static str> {
    if let Some(nsfw) = upload.nsfw_override {
        return Some(if nsfw {
            "uploadedModAdminNsfw"
        } else {
            "uploadedModAdminNotNsfw"
        });
    }
    match (upload.nsfw, upload.file_nsfw?) {
        (false, true) => Some("uploadedModOutvotedNsfw"),
        (true, false) => Some("uploadedModOutvotedNotNsfw"),
        _ => None,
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
                .child(theme::circular_progress("uploads-progress"))
                .into_any_element(),
            Loadable::Ready(uploads) => {
                let rows = uploads.files.iter().enumerate().map(|(index, upload)| {
                    let deleting = self.deleting.contains(&upload.id);
                    let pressed = upload.clone();
                    let link = upload.download_url.clone();
                    let download = upload.id.clone();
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
                                )
                                .child(self.render_tag(index, upload, cx))
                                .when_some(decision_key(upload), |this, key| {
                                    this.child(
                                        div()
                                            .mt_1()
                                            .text_xs()
                                            .text_color(p.text_muted)
                                            .child(t(key)),
                                    )
                                }),
                        )
                        .child(
                            h_flex()
                                .flex_wrap()
                                .gap_2()
                                .child(
                                    theme::small_pill_button(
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
                                    theme::small_pill_button(
                                        ("download-upload", index),
                                        Tone::Neutral,
                                        t("uploadedModDownload"),
                                        Some(MdIcon::Download),
                                        cx,
                                    )
                                    .h_9()
                                    .on_click(cx.listener(
                                        move |this, _, _, cx| this.download(download.clone(), cx),
                                    )),
                                )
                                .child(
                                    theme::small_pill_button(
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
            deleting: Vec::new(),
            tagging: Vec::new(),
            listing: Task::ready(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn upload() -> ModUpload {
        ModUpload {
            id: "1".into(),
            sha512: "h".into(),
            size: 3 << 20,
            file_name: "Mine.jar".into(),
            created_at: "not a date".into(),
            nsfw: false,
            file_nsfw: None,
            nsfw_override: None,
            download_url: String::new(),
        }
    }

    #[test]
    fn an_upload_reads_as_its_size_and_date() {
        assert_eq!(describe_upload(&upload()), "3MB · not a date");
    }

    #[test]
    fn only_an_outvoted_owner_is_told_so() {
        let told = |nsfw, file_nsfw| {
            decision_key(&ModUpload {
                nsfw,
                file_nsfw,
                ..upload()
            })
        };
        assert_eq!(told(false, Some(true)), Some("uploadedModOutvotedNsfw"));
        assert_eq!(told(true, Some(false)), Some("uploadedModOutvotedNotNsfw"));
        assert_eq!(told(true, Some(true)), None);
        assert_eq!(told(false, Some(false)), None);
        assert_eq!(told(true, None), None);
    }

    #[test]
    fn an_admins_decision_is_named_whatever_the_tag() {
        for (nsfw_override, key) in [
            (true, "uploadedModAdminNsfw"),
            (false, "uploadedModAdminNotNsfw"),
        ] {
            let upload = ModUpload {
                file_nsfw: Some(nsfw_override),
                nsfw_override: Some(nsfw_override),
                ..upload()
            };
            assert_eq!(decision_key(&upload), Some(key));
        }
    }
}
