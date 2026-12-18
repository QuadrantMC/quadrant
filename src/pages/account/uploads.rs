//! The account's uploaded mods, after the desktop app's `ModUploadsSection`:
//! its usage against its limits, and each file with a way to delete it.

use gpui::{
    Context, FontWeight, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Task,
    Window, div, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::account::mod_uploads::{ModUpload, ModUploads};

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
};

pub struct UploadsSection {
    uploads: Loadable<ModUploads>,
    /// Uploads being deleted, by id.
    deleting: Vec<String>,
    /// The newest listing; replacing it drops a stale answer.
    listing: Task<()>,
}

impl UploadsSection {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut section = Self {
            uploads: Loadable::Loading,
            deleting: Vec::new(),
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

    fn confirm_delete(&mut self, upload: &ModUpload, window: &mut Window, cx: &mut Context<Self>) {
        let section = cx.entity();
        let id = upload.id.clone();
        confirm(
            t_with("uploadedModDeleteTitle", &[("name", &upload.file_name)]),
            t("uploadedModDeleteText"),
            t("delete"),
            move |_, cx| section.update(cx, |section, cx| section.delete(id.clone(), cx)),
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
                .child(theme::circular_progress("uploads-progress"))
                .into_any_element(),
            Loadable::Ready(uploads) => {
                let rows = uploads.files.iter().enumerate().map(|(index, upload)| {
                    let deleting = self.deleting.contains(&upload.id);
                    let pressed = upload.clone();
                    h_flex()
                        .items_center()
                        .gap_3()
                        .p_3()
                        .rounded(rems(1.5))
                        .bg(p.page)
                        .child(
                            v_flex()
                                .flex_1()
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
            .my_4()
            .p_4()
            .rounded(theme::radius_card())
            .bg(p.surface)
            .child(
                div()
                    .text_center()
                    .text_lg()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(SharedString::from(t("uploadedModsTitle"))),
            )
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upload_reads_as_its_size_and_date() {
        let upload = ModUpload {
            id: "1".into(),
            sha512: "h".into(),
            size: 3 << 20,
            file_name: "Mine.jar".into(),
            created_at: "not a date".into(),
            download_url: String::new(),
        };
        assert_eq!(describe_upload(&upload), "3MB · not a date");
    }
}
