//! Uploading a pack's unknown jars to Quadrant, after the desktop app's
//! `UnknownModUploads`, so sharing or syncing the pack carries them. Only
//! accounts that may upload see it. The host decides what an upload does
//! (`upload_unknown_mod`'s outcome); this module shows it.

use std::collections::HashMap;

use gpui::{
    AnyElement, App, ClickEvent, Context, EventEmitter, FontWeight, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Task, Window, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{
    Disableable as _, Icon, WindowExt as _, dialog::DialogFooter, h_flex, v_flex,
};
use quadrant_core::{
    account::mod_uploads::{
        LimitReason, ModUploads, UnknownModFile, UnknownModFiles, UploadBlocker, UploadLimits,
        UploadOutcome,
    },
    models::{InstalledMod, ModSource},
};
use quadrant_host::QuadrantHost;

use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_with},
    loadable::Loadable,
    pages::installed_content::format_size,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
};

/// What a jar's row offers.
#[derive(Debug)]
pub enum RowAction<'a> {
    /// Nothing: the file can't be uploaded at all.
    Blocked(&'a UploadBlocker),
    /// Adding it from the providers that publish this exact file, or
    /// uploading it anyway once the user confirms.
    Published(&'a [InstalledMod]),
    /// Larger than the account may upload, so only a copy someone else
    /// keeps can be used.
    UseExisting,
    Upload,
}

pub fn row_action<'a>(file: &'a UnknownModFile, limits: &UploadLimits) -> RowAction<'a> {
    if let Some(blocker) = &file.blocker {
        RowAction::Blocked(blocker)
    } else if !file.matches.is_empty() {
        RowAction::Published(&file.matches)
    } else if file.size > limits.max_file_size {
        RowAction::UseExisting
    } else {
        RowAction::Upload
    }
}

/// The files "Upload all" sends: those with nothing to ask about.
pub fn plain_uploads(files: &[UnknownModFile], limits: &UploadLimits) -> Vec<String> {
    files
        .iter()
        .filter(|file| matches!(row_action(file, limits), RowAction::Upload))
        .map(|file| file.file_name.clone())
        .collect()
}

/// Where one jar stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum FileState {
    #[default]
    Idle,
    Working,
    /// In the pack now; the row leaves once the pack is listed again.
    Done,
    /// Over a limit, and someone else keeps a copy the pack could use.
    Offer(LimitReason),
    Failed(SharedString),
}

impl FileState {
    /// What an upload's outcome leaves the file at.
    pub fn after(outcome: &UploadOutcome) -> Self {
        match outcome {
            UploadOutcome::Uploaded { .. }
            | UploadOutcome::AlreadyOwned { .. }
            | UploadOutcome::ReferencedExisting { .. } => Self::Done,
            UploadOutcome::ExistingCopyAvailable { reason } => Self::Offer(*reason),
            UploadOutcome::Refused { reason } => {
                Self::Failed(t_with("uploadRefused", &[("reason", &limit_text(*reason))]))
            }
            UploadOutcome::AlreadyInPack { name } => {
                Self::Failed(t_with("uploadBlockedAlreadyInPack", &[("name", name)]))
            }
        }
    }
}

fn limit_text(reason: LimitReason) -> SharedString {
    t(match reason {
        LimitReason::TooLarge => "uploadOverLimitTooLarge",
        LimitReason::FileCount => "uploadOverLimitFileCount",
        LimitReason::Storage => "uploadOverLimitStorage",
    })
}

fn describe_blocker(blocker: &UploadBlocker) -> SharedString {
    match blocker {
        UploadBlocker::BadName => t("uploadBlockedBadName"),
        UploadBlocker::NotAJar => t("uploadBlockedNotAJar"),
        UploadBlocker::AlreadyInPack { name } => {
            t_with("uploadBlockedAlreadyInPack", &[("name", name)])
        }
    }
}

fn provider_name(source: &ModSource) -> &'static str {
    if *source == ModSource::CurseForge {
        "CurseForge"
    } else {
        "Modrinth"
    }
}

/// "Modrinth, CurseForge": each provider that publishes a file, once.
pub fn provider_names(matches: &[InstalledMod]) -> String {
    let mut names: Vec<&str> = Vec::new();
    for found in matches {
        let name = provider_name(&found.source);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(", ")
}

/// "2 of 20 files · 3MB of 100MB used · up to 50MB per file".
pub fn usage_line(uploads: &ModUploads) -> SharedString {
    t_with(
        "uploadUsage",
        &[
            ("files", &uploads.usage.file_count.to_string()),
            ("maxFiles", &uploads.limits.max_file_count.to_string()),
            ("size", &format_size(uploads.usage.total_size)),
            ("maxSize", &format_size(uploads.limits.max_total_size)),
            ("maxFileSize", &format_size(uploads.limits.max_file_size)),
        ],
    )
}

/// The desktop app's `ConfirmDialog`: a question before an action that
/// can't be undone, its red confirm button beside Cancel.
pub fn confirm(
    title: SharedString,
    message: SharedString,
    confirm_label: SharedString,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let on_confirm = std::rc::Rc::new(on_confirm);
    window.open_dialog(cx, move |dialog, _, cx| {
        let on_confirm = on_confirm.clone();
        theme::dialog_surface(dialog)
            .w(px(560.))
            .title(theme::dialog_title(title.clone()))
            .child(message.clone())
            .footer(
                DialogFooter::new()
                    .w_full()
                    .child(
                        theme::pill_button("confirm", Tone::Alert, confirm_label.clone(), None, cx)
                            .flex_1()
                            .on_click(move |_: &ClickEvent, window, cx| {
                                window.close_dialog(cx);
                                on_confirm(window, cx);
                            }),
                    )
                    .child(
                        theme::cancel_button("cancel", t("cancel"), cx)
                            .flex_1()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    ),
            )
    });
}

/// What can be done with one jar.
#[derive(Clone, Debug)]
enum FileAction {
    Upload {
        reference_existing: bool,
    },
    /// Registers the provider's project that publishes this exact file.
    AddFrom(Box<InstalledMod>),
}

impl FileAction {
    async fn perform(
        self,
        host: QuadrantHost,
        modpack: String,
        file_name: String,
    ) -> anyhow::Result<FileState> {
        match self {
            FileAction::Upload { reference_existing } => {
                let outcome = host
                    .upload_unknown_mod(modpack, file_name, reference_existing)
                    .await?;
                Ok(FileState::after(&outcome))
            }
            FileAction::AddFrom(found) => {
                host.register_mod(*found, modpack).await?;
                Ok(FileState::Done)
            }
        }
    }
}

struct Listing {
    unknown: UnknownModFiles,
    uploads: ModUploads,
}

/// A file was added to the pack, whose manifest should be read again.
pub struct PackChanged;

pub struct UnknownModUploads {
    modpack: String,
    listing: Loadable<Listing>,
    /// By file name; a file with no entry is idle.
    states: HashMap<String, FileState>,
    /// "Upload all" as it runs: the file it is at, from one, and how many.
    batch: Option<(usize, usize)>,
    /// The newest listing; replacing it drops a stale answer.
    listing_task: Task<()>,
}

impl EventEmitter<PackChanged> for UnknownModUploads {}

impl UnknownModUploads {
    pub fn new(modpack: String, cx: &mut Context<Self>) -> Self {
        let mut panel = Self {
            modpack,
            listing: Loadable::Loading,
            states: HashMap::new(),
            batch: None,
            listing_task: Task::ready(()),
        };
        panel.refresh(cx);
        panel
    }

    /// Whether an upload is running, which the view waits for before it
    /// lets this go.
    pub fn busy(&self) -> bool {
        self.batch.is_some()
            || self
                .states
                .values()
                .any(|state| *state == FileState::Working)
    }

    /// Lists the pack again as the panel opens again, forgetting how the
    /// last uploads went, unless one still runs.
    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        self.states.clear();
        self.refresh(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        let modpack = self.modpack.clone();
        let task = Backend::global(cx).run(cx, move |host| async move {
            let (unknown, uploads) =
                futures::try_join!(host.list_unknown_mods(modpack), host.get_mod_uploads())?;
            Ok(Listing { unknown, uploads })
        });
        self.listing_task = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match (result, &this.listing) {
                    (Err(error), Loadable::Ready(_)) => {
                        log::warn!("Couldn't list the pack's unknown mods again: {error:#}");
                    }
                    (result, _) => this.listing = Loadable::from_result(result),
                }
                if let Loadable::Ready(listing) = &this.listing {
                    let listed: Vec<&str> = listing
                        .unknown
                        .files
                        .iter()
                        .map(|file| file.file_name.as_str())
                        .collect();
                    this.states.retain(|name, state| {
                        listed.contains(&name.as_str()) && *state != FileState::Done
                    });
                }
                cx.notify();
            });
        });
    }

    fn state(&self, file_name: &str) -> FileState {
        self.states.get(file_name).cloned().unwrap_or_default()
    }

    /// Runs `action` on one file, unless something already runs on it.
    fn run(
        &mut self,
        file_name: String,
        action: FileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.batch.is_some() || self.state(&file_name) == FileState::Working {
            return;
        }
        self.states.insert(file_name.clone(), FileState::Working);
        let modpack = self.modpack.clone();
        let task = Backend::global(cx).run(cx, {
            let file_name = file_name.clone();
            move |host| action.perform(host, modpack, file_name)
        });
        cx.spawn_in(window, async move |this, cx| {
            let state = task
                .await
                .unwrap_or_else(|error| FileState::Failed(describe(error)));
            let _ = this.update_in(cx, |this, window, cx| {
                match &state {
                    FileState::Done => {
                        snackbar::show(
                            cx,
                            SnackbarKind::Success,
                            t_with("uploadAdded", &[("name", &file_name)]),
                        );
                        cx.emit(PackChanged);
                        this.refresh(cx);
                    }
                    FileState::Offer(reason) => {
                        this.offer_existing(file_name.clone(), *reason, window, cx);
                    }
                    _ => {}
                }
                this.states.insert(file_name, state);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// What "Upload all" sends: the plain uploads no single press is
    /// already sending.
    fn batch_queue(&self, listing: &Listing) -> Vec<String> {
        plain_uploads(&listing.unknown.files, &listing.uploads.limits)
            .into_iter()
            .filter(|file_name| self.state(file_name) != FileState::Working)
            .collect()
    }

    /// Uploads every file with nothing to ask about, one after another.
    fn upload_all(&mut self, cx: &mut Context<Self>) {
        let Loadable::Ready(listing) = &self.listing else {
            return;
        };
        if self.batch.is_some() {
            return;
        }
        let queue = self.batch_queue(listing);
        if queue.is_empty() {
            return;
        }
        self.batch = Some((1, queue.len()));
        cx.spawn(async move |this, cx| {
            let mut added = 0;
            for (index, file_name) in queue.iter().enumerate() {
                let task = this.update(cx, |this, cx| {
                    this.batch = Some((index + 1, queue.len()));
                    this.states.insert(file_name.clone(), FileState::Working);
                    cx.notify();
                    let modpack = this.modpack.clone();
                    let file_name = file_name.clone();
                    Backend::global(cx).run(cx, move |host| {
                        FileAction::Upload {
                            reference_existing: false,
                        }
                        .perform(host, modpack, file_name)
                    })
                });
                let Ok(task) = task else { return };
                let state = task
                    .await
                    .unwrap_or_else(|error| FileState::Failed(describe(error)));
                added += usize::from(state == FileState::Done);
                let _ = this.update(cx, |this, cx| {
                    this.states.insert(file_name.clone(), state);
                    cx.notify();
                });
            }
            let _ = this.update(cx, |this, cx| {
                this.batch = None;
                if added > 0 {
                    snackbar::show(
                        cx,
                        SnackbarKind::Success,
                        t_with("uploadAllDone", &[("amount", &added.to_string())]),
                    );
                    cx.emit(PackChanged);
                }
                this.refresh(cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn offer_existing(
        &mut self,
        file_name: String,
        reason: LimitReason,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.entity();
        let title = t_with("uploadUseExistingTitle", &[("name", &file_name)]);
        let message = t_with("uploadUseExistingText", &[("reason", &limit_text(reason))]);
        confirm(
            title,
            message,
            t("uploadUseExistingConfirm"),
            move |window, cx| {
                panel.update(cx, |panel, cx| {
                    let action = FileAction::Upload {
                        reference_existing: true,
                    };
                    panel.run(file_name.clone(), action, window, cx);
                });
            },
            window,
            cx,
        );
    }

    fn confirm_upload_published(
        &mut self,
        file: &UnknownModFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panel = cx.entity();
        let file_name = file.file_name.clone();
        let providers = provider_names(&file.matches);
        confirm(
            t_with("uploadAnywayTitle", &[("name", &file_name)]),
            t_with("uploadAnywayText", &[("providers", &providers)]),
            t("uploadAnyway"),
            move |window, cx| {
                panel.update(cx, |panel, cx| {
                    let action = FileAction::Upload {
                        reference_existing: false,
                    };
                    panel.run(file_name.clone(), action, window, cx);
                });
            },
            window,
            cx,
        );
    }

    fn render_file(
        &self,
        index: usize,
        file: &UnknownModFile,
        limits: &UploadLimits,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::palette();
        let state = self.state(&file.file_name);
        let working = self.batch.is_some() || state == FileState::Working;
        let action = row_action(file, limits);
        let button = |id: &'static str, tone: Tone, label: SharedString, icon, cx: &App| {
            theme::small_pill_button((id, index), tone, label, icon, cx)
                .h_9()
                .disabled(working)
        };
        let mut buttons: Vec<AnyElement> = Vec::new();
        match (&action, &state) {
            (RowAction::Blocked(_), _) | (_, FileState::Done) => {}
            (_, FileState::Offer(reason)) => {
                let (file_name, reason) = (file.file_name.clone(), *reason);
                buttons.push(
                    button(
                        "use-existing",
                        Tone::Control,
                        t("uploadUseExisting"),
                        None,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.offer_existing(file_name.clone(), reason, window, cx)
                    }))
                    .into_any_element(),
                );
            }
            (RowAction::Published(matches), _) => {
                for (which, found) in matches.iter().enumerate() {
                    let (file_name, found) = (file.file_name.clone(), found.clone());
                    buttons.push(
                        theme::small_pill_button(
                            ("add-from", index * 8 + which),
                            Tone::Primary,
                            t_with(
                                "uploadAddFrom",
                                &[("provider", provider_name(&found.source))],
                            ),
                            None,
                            cx,
                        )
                        .h_9()
                        .disabled(working)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.run(
                                file_name.clone(),
                                FileAction::AddFrom(Box::new(found.clone())),
                                window,
                                cx,
                            )
                        }))
                        .into_any_element(),
                    );
                }
                let file = file.clone();
                buttons.push(
                    button("upload-anyway", Tone::Control, t("uploadAnyway"), None, cx)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.confirm_upload_published(&file, window, cx)
                        }))
                        .into_any_element(),
                );
            }
            (RowAction::UseExisting, _) => {
                let file_name = file.file_name.clone();
                buttons.push(
                    button(
                        "use-existing",
                        Tone::Control,
                        t("uploadUseExisting"),
                        None,
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let action = FileAction::Upload {
                            reference_existing: false,
                        };
                        this.run(file_name.clone(), action, window, cx)
                    }))
                    .into_any_element(),
                );
            }
            (RowAction::Upload, _) => {
                let file_name = file.file_name.clone();
                buttons.push(
                    button(
                        "upload",
                        Tone::Primary,
                        t("uploadFile"),
                        Some(MdIcon::CloudUpload),
                        cx,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let action = FileAction::Upload {
                            reference_existing: false,
                        };
                        this.run(file_name.clone(), action, window, cx)
                    }))
                    .into_any_element(),
                );
            }
        }
        let note = |text: SharedString| div().text_sm().text_color(p.text_muted).child(text);
        let warning = |text: SharedString| {
            h_flex()
                .gap_2()
                .items_center()
                .text_sm()
                .text_color(p.warning_text)
                .child(Icon::new(MdIcon::Warning).size_5().flex_shrink_0())
                .child(text)
        };
        v_flex()
            .gap_2()
            .p_3()
            .rounded(rems(1.5))
            .bg(p.page)
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .font_weight(FontWeight::BOLD)
                                    .child(file.file_name.clone()),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(p.text_muted)
                                    .child(format_size(file.size)),
                            ),
                    )
                    .when(state == FileState::Working, |this| {
                        this.child(theme::spinner(("upload-working", index)))
                    })
                    .when(state == FileState::Done, |this| {
                        this.child(Icon::new(MdIcon::Check).size_6().text_color(p.spinner_arc))
                    })
                    .children(buttons),
            )
            .map(|this| match (&action, &state) {
                (_, FileState::Done) => this,
                (RowAction::Blocked(blocker), _) => this.child(note(describe_blocker(blocker))),
                (_, FileState::Offer(reason)) => this.child(note(limit_text(*reason))),
                (RowAction::Published(matches), _) => this.child(warning(t_with(
                    "uploadPublishedOn",
                    &[("providers", &provider_names(matches))],
                ))),
                (RowAction::UseExisting, _) => this.child(note(t("uploadOverLimitTooLarge"))),
                (RowAction::Upload, _) => this,
            })
            .when_some(
                match &state {
                    FileState::Failed(message) => Some(message.clone()),
                    _ => None,
                },
                |this, message| {
                    this.child(div().text_sm().text_color(p.text_danger).child(message))
                },
            )
            .into_any_element()
    }
}

impl Render for UnknownModUploads {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let listing = match &self.listing {
            Loadable::Ready(listing) => listing,
            Loadable::Failed(error) => {
                return v_flex()
                    .my_2()
                    .p_4()
                    .rounded(theme::radius_card())
                    .bg(p.surface)
                    .child(error.clone())
                    .into_any_element();
            }
            Loadable::Idle | Loadable::Loading => {
                return h_flex()
                    .w_full()
                    .p_4()
                    .justify_center()
                    .rounded(theme::radius_card())
                    .bg(p.surface)
                    .child(theme::circular_progress("uploads-progress"))
                    .into_any_element();
            }
        };
        let limits = &listing.uploads.limits;
        let plain = self.batch_queue(listing).len();
        let upload_all_label = match self.batch {
            Some((current, total)) => t_with(
                "uploadAllProgress",
                &[
                    ("current", &current.to_string()),
                    ("total", &total.to_string()),
                ],
            ),
            None => t_with("uploadAll", &[("amount", &plain.to_string())]),
        };
        let mut files = Vec::with_capacity(listing.unknown.files.len());
        for (index, file) in listing.unknown.files.iter().enumerate() {
            files.push(self.render_file(index, file, limits, cx));
        }
        v_flex()
            .my_2()
            .p_4()
            .gap_3()
            .rounded(theme::radius_card())
            .bg(p.surface)
            .child(
                h_flex()
                    .items_start()
                    .gap_2()
                    .p_3()
                    .rounded(rems(1.5))
                    .bg(p.control)
                    .text_sm()
                    .child(Icon::new(MdIcon::InfoOutline).size_5().flex_shrink_0())
                    .child(t("uploadPublicNotice")),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(
                        div()
                            .text_sm()
                            .text_color(p.text_muted)
                            .child(usage_line(&listing.uploads)),
                    )
                    .child(
                        theme::small_pill_button(
                            "upload-all",
                            Tone::Positive,
                            upload_all_label,
                            Some(MdIcon::CloudUpload),
                            cx,
                        )
                        .h_9()
                        .disabled(self.batch.is_some() || plain == 0)
                        .on_click(cx.listener(|this, _, _, cx| this.upload_all(cx))),
                    ),
            )
            .when(listing.unknown.provider_check_failed, |this| {
                this.child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .text_sm()
                        .text_color(p.warning_text)
                        .child(Icon::new(MdIcon::Warning).size_5().flex_shrink_0())
                        .child(t("uploadProviderCheckFailed")),
                )
            })
            .when(listing.unknown.files.is_empty(), |this| {
                this.child(div().text_center().child(t("uploadNoUnknownMods")))
            })
            .child(v_flex().gap_2().children(files))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(
        name: &str,
        size: u64,
        blocker: Option<UploadBlocker>,
        matches: Vec<InstalledMod>,
    ) -> UnknownModFile {
        UnknownModFile {
            file_name: name.into(),
            size,
            sha512: format!("{name}-hash"),
            blocker,
            matches,
        }
    }

    fn limits() -> UploadLimits {
        UploadLimits {
            max_file_size: 100,
            max_file_count: 10,
            max_total_size: 1000,
        }
    }

    fn found(source: ModSource) -> InstalledMod {
        InstalledMod::minimal("p".into(), source, "https://cdn.modrinth.com/p.jar".into())
    }

    #[test]
    fn a_row_offers_what_its_file_allows() {
        let blocked = file(
            "a.txt",
            10,
            Some(UploadBlocker::BadName),
            vec![found(ModSource::Modrinth)],
        );
        let published = file("b.jar", 500, None, vec![found(ModSource::Modrinth)]);
        let large = file("c.jar", 500, None, Vec::new());
        let plain = file("d.jar", 100, None, Vec::new());

        assert!(matches!(
            row_action(&blocked, &limits()),
            RowAction::Blocked(UploadBlocker::BadName)
        ));
        assert!(matches!(
            row_action(&published, &limits()),
            RowAction::Published(found) if found.len() == 1
        ));
        assert!(matches!(
            row_action(&large, &limits()),
            RowAction::UseExisting
        ));
        assert!(matches!(row_action(&plain, &limits()), RowAction::Upload));
        assert_eq!(
            plain_uploads(&[blocked, published, large, plain], &limits()),
            ["d.jar"]
        );
    }

    #[test]
    fn an_outcome_leaves_the_file_done_offered_or_failed() {
        let upload = quadrant_core::account::mod_uploads::ModUpload {
            id: "1".into(),
            sha512: "h".into(),
            size: 1,
            file_name: "a.jar".into(),
            created_at: "2026-12-01T10:00:00Z".into(),
            download_url: "https://api.usequadrant.dev/a.jar".into(),
        };
        assert_eq!(
            FileState::after(&UploadOutcome::Uploaded {
                upload: upload.clone()
            }),
            FileState::Done
        );
        assert_eq!(
            FileState::after(&UploadOutcome::AlreadyOwned { upload }),
            FileState::Done
        );
        assert_eq!(
            FileState::after(&UploadOutcome::ReferencedExisting {
                download_url: "https://api.usequadrant.dev/a.jar".into()
            }),
            FileState::Done
        );
        assert_eq!(
            FileState::after(&UploadOutcome::ExistingCopyAvailable {
                reason: LimitReason::Storage
            }),
            FileState::Offer(LimitReason::Storage)
        );
        crate::i18n::tests::in_locale(crate::i18n::Locale::English, || {
            assert_eq!(
                FileState::after(&UploadOutcome::Refused {
                    reason: LimitReason::FileCount
                }),
                FileState::Failed(
                    "You've reached your file limit. Nobody else has uploaded this file.".into()
                )
            );
        });
    }

    #[test]
    fn each_provider_is_named_once() {
        let matches = [
            found(ModSource::Modrinth),
            found(ModSource::CurseForge),
            found(ModSource::Modrinth),
        ];
        assert_eq!(provider_names(&matches), "Modrinth, CurseForge");
    }
}
