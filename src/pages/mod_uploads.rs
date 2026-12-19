//! Uploading a pack's unknown jars to Quadrant, after the desktop app's
//! `UnknownModUploads`, so sharing or syncing the pack carries them. Only
//! accounts that may upload see it. The host decides what an upload does
//! (`upload_unknown_mod`'s outcome); this module shows it.

use std::{collections::HashMap, rc::Rc};

use gpui::{
    AnyElement, App, Context, EventEmitter, FontWeight, InteractiveElement as _, IntoElement,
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
    /// uploading it anyway once the user confirms. There is nothing to add
    /// from a provider whose author bars other apps from downloading it.
    Published(&'a [InstalledMod]),
    /// Larger than the account may upload, so only a copy someone else
    /// keeps can be used.
    UseExisting,
    Upload,
}

pub fn row_action<'a>(file: &'a UnknownModFile, limits: &UploadLimits) -> RowAction<'a> {
    if let Some(blocker) = &file.blocker {
        RowAction::Blocked(blocker)
    } else if !file.matches.is_empty() || !file.barred_on.is_empty() {
        RowAction::Published(&file.matches)
    } else if file.size > limits.max_file_size {
        RowAction::UseExisting
    } else {
        RowAction::Upload
    }
}

/// Why a file the user acted on did not end up in the pack.
#[derive(Clone, Debug, PartialEq)]
pub enum NotAdded {
    Refused(LimitReason),
    DeclinedExisting,
    AlreadyInPack { name: String },
}

/// Where one jar is in this opening of the panel.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum FileState {
    #[default]
    Idle,
    Working,
    /// In the pack now, from Quadrant or from the provider it was added from.
    Added(ModSource),
    /// Over a limit, and someone else keeps a copy the pack could use once
    /// the user agrees.
    NeedsAgreement(LimitReason),
    Blocked(NotAdded),
    Failed(SharedString),
}

impl FileState {
    /// What an upload's outcome leaves the file at.
    pub fn after(outcome: UploadOutcome) -> Self {
        match outcome {
            UploadOutcome::Uploaded { .. }
            | UploadOutcome::AlreadyOwned { .. }
            | UploadOutcome::ReferencedExisting { .. } => Self::Added(ModSource::Quadrant),
            UploadOutcome::ExistingCopyAvailable { reason } => Self::NeedsAgreement(reason),
            UploadOutcome::Refused { reason } => Self::Blocked(NotAdded::Refused(reason)),
            UploadOutcome::AlreadyInPack { name } => {
                Self::Blocked(NotAdded::AlreadyInPack { name })
            }
        }
    }
}

/// Each listed jar's state, by file name; a file with no entry is idle.
#[derive(Debug, Default)]
pub struct FileStates(HashMap<String, FileState>);

impl FileStates {
    pub fn get(&self, file_name: &str) -> &FileState {
        const IDLE: &FileState = &FileState::Idle;
        self.0.get(file_name).unwrap_or(IDLE)
    }

    pub fn set(&mut self, file_name: &str, state: FileState) {
        self.0.insert(file_name.to_string(), state);
    }

    /// Whether "Upload all" may send the file, which it hasn't tried yet or
    /// which failed.
    fn untried(&self, file: &UnknownModFile) -> bool {
        file.blocker.is_none()
            && matches!(
                self.get(&file.file_name),
                FileState::Idle | FileState::Failed(_)
            )
    }

    /// Whether the row offers its buttons. A file the user declined or a
    /// limit refused can still be tried again by hand.
    pub fn offers_actions(&self, file: &UnknownModFile) -> bool {
        self.untried(file)
            || (file.blocker.is_none()
                && matches!(
                    self.get(&file.file_name),
                    FileState::Blocked(NotAdded::Refused(_) | NotAdded::DeclinedExisting)
                ))
    }

    /// The untried files with nothing to ask about, which "Upload all" sends.
    pub fn plain_uploads(&self, files: &[UnknownModFile], limits: &UploadLimits) -> Vec<String> {
        files
            .iter()
            .filter(|file| {
                self.untried(file) && matches!(row_action(file, limits), RowAction::Upload)
            })
            .map(|file| file.file_name.clone())
            .collect()
    }

    /// The file to ask about using someone else's copy, one at a time and
    /// only once nothing runs, so no question is lost to a running batch.
    pub fn next_question<'a>(
        &self,
        files: &'a [UnknownModFile],
        busy: bool,
    ) -> Option<(&'a UnknownModFile, LimitReason)> {
        if busy {
            return None;
        }
        files
            .iter()
            .find_map(|file| match self.get(&file.file_name) {
                FileState::NeedsAgreement(reason) => Some((file, *reason)),
                _ => None,
            })
    }

    /// The user said no to someone else's copy. Only a file still waiting
    /// for that answer changes, so a late cancel can't undo a confirm.
    pub fn decline(&mut self, file_name: &str) {
        if matches!(self.get(file_name), FileState::NeedsAgreement(_)) {
            self.set(file_name, FileState::Blocked(NotAdded::DeclinedExisting));
        }
    }

    /// Forgets files the pack no longer lists.
    fn keep_listed(&mut self, files: &[UnknownModFile]) {
        self.0
            .retain(|name, _| files.iter().any(|file| file.file_name == *name));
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

fn describe_not_added(why: &NotAdded) -> SharedString {
    match why {
        NotAdded::Refused(reason) => t_with("uploadRefused", &[("reason", &limit_text(*reason))]),
        NotAdded::DeclinedExisting => t("uploadDeclinedExisting"),
        NotAdded::AlreadyInPack { name } => t_with("uploadBlockedAlreadyInPack", &[("name", name)]),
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
pub fn provider_names<'a>(sources: impl IntoIterator<Item = &'a ModSource>) -> String {
    let mut names: Vec<&str> = Vec::new();
    for source in sources {
        let name = provider_name(source);
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.join(", ")
}

/// Why a published file shouldn't just be uploaded: the text of `addable_key`
/// when it can be added from its provider.
fn describe_published(file: &UnknownModFile, addable_key: &str) -> SharedString {
    let (key, providers) = if file.matches.is_empty() {
        ("uploadPublishedNotAddable", provider_names(&file.barred_on))
    } else {
        let sources = file.matches.iter().map(|found| &found.source);
        (addable_key, provider_names(sources))
    };
    t_with(key, &[("providers", &providers)])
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
/// can't be undone, its red confirm button beside Cancel. Enter confirms,
/// unless Cancel has the focus. `on_cancel` runs for Cancel, Escape and a
/// press outside the dialog.
pub fn confirm(
    title: SharedString,
    message: SharedString,
    confirm_label: SharedString,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    let confirm = Rc::new(move |window: &mut Window, cx: &mut App| {
        window.close_dialog(cx);
        on_confirm(window, cx);
    });
    let on_cancel = Rc::new(on_cancel);
    let cancel = {
        let on_cancel = on_cancel.clone();
        Rc::new(move |window: &mut Window, cx: &mut App| {
            window.close_dialog(cx);
            on_cancel(window, cx);
        })
    };
    let cancel_focus = cx.focus_handle();
    window.open_dialog(cx, move |dialog, _, cx| {
        let (confirm_entered, confirm_pressed) = (confirm.clone(), confirm.clone());
        let (cancel_entered, cancel_pressed) = (cancel.clone(), cancel.clone());
        let dismissed = on_cancel.clone();
        let focus = cancel_focus.clone();
        theme::dialog_surface(dialog)
            .w(px(560.))
            .title(theme::dialog_title(title.clone()))
            .child(message.clone())
            // Enter, whichever button has the focus. `true` would go on to
            // `on_close`, the cancel.
            .on_ok(move |_, window, cx| {
                if focus.is_focused(window) {
                    cancel_entered(window, cx);
                } else {
                    confirm_entered(window, cx);
                }
                false
            })
            .on_close(move |_, window, cx| dismissed(window, cx))
            .footer(
                DialogFooter::new()
                    .w_full()
                    .child(
                        theme::pill_button("confirm", Tone::Alert, confirm_label.clone(), None, cx)
                            .debug_selector(|| "confirm".into())
                            .flex_1()
                            .on_click(move |_, window, cx| confirm_pressed(window, cx)),
                    )
                    .child(
                        theme::cancel_button("cancel", t("cancel"), cx)
                            .track_focus(&cancel_focus)
                            .flex_1()
                            .on_click(move |_, window, cx| cancel_pressed(window, cx)),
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
                Ok(FileState::after(outcome))
            }
            FileAction::AddFrom(found) => {
                let source = found.source.clone();
                host.register_mod(*found, modpack).await?;
                Ok(FileState::Added(source))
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
    /// Why the last listing after the first one failed; the list it would
    /// have replaced stays.
    refresh_failed: Option<SharedString>,
    states: FileStates,
    /// "Upload all" as it runs: the file it is at, from one, and how many.
    batch: Option<(usize, usize)>,
    /// Whether the panel is shown.
    open: bool,
    /// Counts the panel's openings. A batch started in an earlier one stops
    /// after its file in flight.
    opening: u64,
    /// The file whose "use their copy?" question is open.
    asking: Option<String>,
    /// The file an action still runs on, one a closed opening started
    /// included.
    in_flight: Option<String>,
    /// The newest listing; replacing it drops a stale answer.
    listing_task: Task<()>,
}

impl EventEmitter<PackChanged> for UnknownModUploads {}

impl UnknownModUploads {
    pub fn new(modpack: String, cx: &mut Context<Self>) -> Self {
        let mut panel = Self {
            modpack,
            listing: Loadable::Loading,
            refresh_failed: None,
            states: FileStates::default(),
            batch: None,
            open: true,
            opening: 0,
            asking: None,
            in_flight: None,
            listing_task: Task::ready(()),
        };
        panel.refresh(cx);
        panel
    }

    /// Whether an action still runs, even one the closed panel started.
    /// The view waits for it before it lets this go, so the pack it changed
    /// is read again.
    pub fn working(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Whether an operation runs. The panel runs one at a time, so every
    /// action waits for it.
    fn busy(&self) -> bool {
        self.batch.is_some() || self.working()
    }

    /// Closing the panel drops what this opening knew, but for the file work
    /// still runs on.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        self.opening += 1;
        self.listing = Loadable::Loading;
        self.refresh_failed = None;
        self.states = FileStates::default();
        if let Some(file_name) = &self.in_flight {
            self.states.set(file_name, FileState::Working);
        }
        self.batch = None;
        self.asking = None;
        self.listing_task = Task::ready(());
        cx.notify();
    }

    /// Opening the panel again lists the pack afresh.
    pub fn reopen(&mut self, cx: &mut Context<Self>) {
        self.open = true;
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
                        this.refresh_failed = Some(t_with(
                            "uploadRefreshFailed",
                            &[("error", &describe(error))],
                        ));
                    }
                    (result, _) => {
                        this.listing = Loadable::from_result(result);
                        this.refresh_failed = None;
                    }
                }
                if let Loadable::Ready(listing) = &this.listing {
                    this.states.keep_listed(&listing.unknown.files);
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Starts `action` on one file and settles the state it leaves.
    fn start(
        &mut self,
        file_name: String,
        action: FileAction,
        cx: &mut Context<Self>,
    ) -> Task<anyhow::Result<FileState>> {
        self.states.set(&file_name, FileState::Working);
        self.in_flight = Some(file_name.clone());
        cx.notify();
        let modpack = self.modpack.clone();
        Backend::global(cx).run(cx, move |host| action.perform(host, modpack, file_name))
    }

    /// Ends an action `start` began. Answers whether the panel is open to
    /// show how it went, be it closed and opened again meanwhile.
    fn finish(&mut self, file_name: &str, state: &FileState, cx: &mut Context<Self>) -> bool {
        self.in_flight = None;
        if matches!(state, FileState::Added(_)) {
            cx.emit(PackChanged);
        }
        if !self.open {
            self.states = FileStates::default();
            return false;
        }
        self.states.set(file_name, state.clone());
        cx.notify();
        true
    }

    /// Runs `action` on one file, unless something already runs.
    fn run(
        &mut self,
        file_name: String,
        action: FileAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy() {
            return;
        }
        let task = self.start(file_name.clone(), action, cx);
        cx.spawn_in(window, async move |this, cx| {
            let state = task
                .await
                .unwrap_or_else(|error| FileState::Failed(describe(error)));
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.finish(&file_name, &state, cx) {
                    return;
                }
                if matches!(state, FileState::Added(_)) {
                    snackbar::show(
                        cx,
                        SnackbarKind::Success,
                        t_with("uploadAdded", &[("name", &file_name)]),
                    );
                    this.refresh(cx);
                }
                this.ask_next(window, cx);
            });
        })
        .detach();
    }

    /// Uploads every untried file with nothing to ask about, one after
    /// another, then asks about those only someone else's copy could add.
    fn upload_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(listing) = &self.listing else {
            return;
        };
        if self.busy() {
            return;
        }
        let queue = self
            .states
            .plain_uploads(&listing.unknown.files, &listing.uploads.limits);
        if queue.is_empty() {
            return;
        }
        let opening = self.opening;
        self.batch = Some((1, queue.len()));
        cx.spawn_in(window, async move |this, cx| {
            let mut added = 0;
            for (index, file_name) in queue.iter().enumerate() {
                let task = this.update(cx, |this, cx| {
                    (this.opening == opening).then(|| {
                        this.batch = Some((index + 1, queue.len()));
                        let action = FileAction::Upload {
                            reference_existing: false,
                        };
                        this.start(file_name.clone(), action, cx)
                    })
                });
                let Ok(Some(task)) = task else { break };
                let state = task
                    .await
                    .unwrap_or_else(|error| FileState::Failed(describe(error)));
                added += usize::from(matches!(state, FileState::Added(_)));
                let shown = this.update(cx, |this, cx| this.finish(file_name, &state, cx));
                if !matches!(shown, Ok(true)) {
                    break;
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.open {
                    return;
                }
                this.batch = None;
                if added > 0 {
                    snackbar::show(
                        cx,
                        SnackbarKind::Success,
                        t_with("uploadAllDone", &[("amount", &added.to_string())]),
                    );
                }
                this.refresh(cx);
                this.ask_next(window, cx);
            });
        })
        .detach();
        cx.notify();
    }

    /// Asks about the next file only someone else's copy could add, unless
    /// a question is open or something runs.
    fn ask_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Loadable::Ready(listing) = &self.listing else {
            return;
        };
        if self.asking.is_some() {
            return;
        }
        let Some((file, reason)) = self
            .states
            .next_question(&listing.unknown.files, self.busy())
        else {
            return;
        };
        let file_name = file.file_name.clone();
        self.asking = Some(file_name.clone());
        let panel = cx.entity();
        confirm(
            t_with("uploadUseExistingTitle", &[("name", &file_name)]),
            t_with("uploadUseExistingText", &[("reason", &limit_text(reason))]),
            t("uploadUseExistingConfirm"),
            {
                let (panel, file_name) = (panel.clone(), file_name.clone());
                move |window, cx| {
                    panel.update(cx, |panel, cx| {
                        if panel.asking.take_if(|asked| *asked == file_name).is_some() {
                            let action = FileAction::Upload {
                                reference_existing: true,
                            };
                            panel.run(file_name.clone(), action, window, cx);
                        }
                    })
                }
            },
            move |window, cx| {
                panel.update(cx, |panel, cx| {
                    if panel.asking.take_if(|asked| *asked == file_name).is_some() {
                        panel.states.decline(&file_name);
                        cx.notify();
                        panel.ask_next(window, cx);
                    }
                })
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
        confirm(
            t_with("uploadAnywayTitle", &[("name", &file_name)]),
            describe_published(file, "uploadAnywayText"),
            t("uploadAnyway"),
            move |window, cx| {
                panel.update(cx, |panel, cx| {
                    let action = FileAction::Upload {
                        reference_existing: false,
                    };
                    panel.run(file_name.clone(), action, window, cx);
                });
            },
            |_, _| {},
            window,
            cx,
        );
    }

    fn render_buttons(
        &self,
        index: usize,
        file: &UnknownModFile,
        action: &RowAction,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !self.states.offers_actions(file) {
            return Vec::new();
        }
        let busy = self.busy();
        let button =
            |id: (&'static str, usize), tone: Tone, label: SharedString, icon, cx: &App| {
                theme::small_pill_button(id, tone, label, icon, cx)
                    .h_9()
                    .disabled(busy)
            };
        let upload = |id, tone, label, icon, cx: &mut Context<Self>| {
            let file_name = file.file_name.clone();
            button((id, index), tone, label, icon, cx)
                .on_click(cx.listener(move |this, _, window, cx| {
                    let action = FileAction::Upload {
                        reference_existing: false,
                    };
                    this.run(file_name.clone(), action, window, cx)
                }))
                .into_any_element()
        };
        match action {
            RowAction::Blocked(_) => Vec::new(),
            RowAction::Published(matches) => {
                let mut buttons: Vec<AnyElement> = matches
                    .iter()
                    .enumerate()
                    .map(|(which, found)| {
                        let (file_name, found) = (file.file_name.clone(), found.clone());
                        button(
                            ("add-from", index * 8 + which),
                            Tone::Primary,
                            t_with(
                                "uploadAddFrom",
                                &[("provider", provider_name(&found.source))],
                            ),
                            None,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let action = FileAction::AddFrom(Box::new(found.clone()));
                            this.run(file_name.clone(), action, window, cx)
                        }))
                        .into_any_element()
                    })
                    .collect();
                let file = file.clone();
                buttons.push(
                    button(
                        ("upload-anyway", index),
                        Tone::Control,
                        t("uploadAnyway"),
                        None,
                        cx,
                    )
                    .debug_selector(|| format!("upload-anyway-{index}"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_upload_published(&file, window, cx)
                    }))
                    .into_any_element(),
                );
                buttons
            }
            RowAction::UseExisting => vec![upload(
                "use-existing",
                Tone::Control,
                t("uploadUseExisting"),
                None,
                cx,
            )],
            RowAction::Upload => vec![upload(
                "upload",
                Tone::Primary,
                t("uploadFile"),
                Some(MdIcon::CloudUpload),
                cx,
            )],
        }
    }

    fn render_file(
        &self,
        index: usize,
        file: &UnknownModFile,
        limits: &UploadLimits,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::palette();
        let state = self.states.get(&file.file_name);
        let action = row_action(file, limits);
        let buttons = self.render_buttons(index, file, &action, cx);
        let text = |color, text: SharedString| div().text_sm().text_color(color).child(text);
        let warning = |text: SharedString| {
            h_flex()
                .gap_2()
                .items_center()
                .text_sm()
                .text_color(p.warning_text)
                .child(Icon::new(MdIcon::Warning).size_5().flex_shrink_0())
                .child(
                    div()
                        .debug_selector(|| format!("file-warning-{index}"))
                        .flex_1()
                        .min_w_0()
                        .child(text),
                )
        };
        v_flex()
            .debug_selector(|| format!("file-{index}"))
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
                        // Wide enough to read the name by; the buttons move
                        // below it when they don't fit beside it.
                        v_flex()
                            .debug_selector(|| format!("file-name-{index}"))
                            .flex_1()
                            .flex_basis(rems(15.))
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
                    .when(*state == FileState::Working, |this| {
                        this.child(theme::spinner(("upload-working", index)))
                    })
                    .children(buttons),
            )
            .map(|this| match (state, &action) {
                (FileState::Added(from), _) => this.child(text(
                    p.text_success,
                    if *from == ModSource::Quadrant {
                        t_with("uploadAdded", &[("name", &file.file_name)])
                    } else {
                        t_with("uploadAddedFrom", &[("provider", provider_name(from))])
                    },
                )),
                (_, RowAction::Blocked(blocker)) => {
                    this.child(text(p.text_muted, describe_blocker(blocker)))
                }
                (_, RowAction::Published(_)) => {
                    this.child(warning(describe_published(file, "uploadPublishedOn")))
                }
                (_, RowAction::UseExisting) => {
                    this.child(text(p.text_muted, t("uploadOverLimitTooLarge")))
                }
                (_, RowAction::Upload) => this,
            })
            .map(|this| match state {
                FileState::NeedsAgreement(_) => {
                    this.child(text(p.warning_text, t("uploadAwaitingAgreement")))
                }
                // A refreshed listing can name the same reason as the file's blocker, which the
                // row already shows.
                FileState::Blocked(why) if !matches!(action, RowAction::Blocked(_)) => {
                    this.child(text(p.text_danger, describe_not_added(why)))
                }
                FileState::Failed(message) => this.child(text(p.text_danger, message.clone())),
                FileState::Idle
                | FileState::Working
                | FileState::Added(_)
                | FileState::Blocked(_) => this,
            })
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
        let plain = self
            .states
            .plain_uploads(&listing.unknown.files, limits)
            .len();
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
                    .child(div().flex_1().min_w_0().child(format!(
                        "{} {}",
                        t("uploadPublicNotice"),
                        t("uploadAdultNotAllowed")
                    ))),
            )
            .when_some(self.refresh_failed.clone(), |this, message| {
                this.child(div().text_sm().text_color(p.text_danger).child(message))
            })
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
                        .disabled(self.busy() || plain == 0)
                        .on_click(cx.listener(|this, _, window, cx| this.upload_all(window, cx))),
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
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(t("uploadProviderCheckFailed")),
                        ),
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
            barred_on: Vec::new(),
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

    fn upload() -> quadrant_core::account::mod_uploads::ModUpload {
        quadrant_core::account::mod_uploads::ModUpload {
            id: "1".into(),
            sha512: "h".into(),
            size: 1,
            file_name: "a.jar".into(),
            created_at: "2026-12-01T10:00:00Z".into(),
            download_url: "https://api.usequadrant.dev/a.jar".into(),
        }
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
            FileStates::default().plain_uploads(&[blocked, published, large, plain], &limits()),
            ["d.jar"]
        );
    }

    #[test]
    fn an_outcome_leaves_the_file_added_waiting_or_blocked() {
        assert_eq!(
            FileState::after(UploadOutcome::Uploaded { upload: upload() }),
            FileState::Added(ModSource::Quadrant)
        );
        assert_eq!(
            FileState::after(UploadOutcome::AlreadyOwned { upload: upload() }),
            FileState::Added(ModSource::Quadrant)
        );
        assert_eq!(
            FileState::after(UploadOutcome::ReferencedExisting {
                download_url: "https://api.usequadrant.dev/a.jar".into()
            }),
            FileState::Added(ModSource::Quadrant)
        );
        assert_eq!(
            FileState::after(UploadOutcome::ExistingCopyAvailable {
                reason: LimitReason::Storage
            }),
            FileState::NeedsAgreement(LimitReason::Storage)
        );
        assert_eq!(
            FileState::after(UploadOutcome::Refused {
                reason: LimitReason::FileCount
            }),
            FileState::Blocked(NotAdded::Refused(LimitReason::FileCount))
        );
        assert_eq!(
            FileState::after(UploadOutcome::AlreadyInPack {
                name: "Sodium".into()
            }),
            FileState::Blocked(NotAdded::AlreadyInPack {
                name: "Sodium".into()
            })
        );
    }

    #[test]
    fn refused_and_already_in_pack_name_why() {
        crate::i18n::tests::in_locale(crate::i18n::Locale::English, || {
            assert_eq!(
                describe_not_added(&NotAdded::Refused(LimitReason::FileCount)),
                "You've reached your file limit. Nobody else has uploaded this file."
            );
            assert_eq!(
                describe_not_added(&NotAdded::AlreadyInPack {
                    name: "Sodium".into()
                }),
                describe_blocker(&UploadBlocker::AlreadyInPack {
                    name: "Sodium".into()
                })
            );
            assert!(
                describe_blocker(&UploadBlocker::AlreadyInPack {
                    name: "Sodium".into()
                })
                .contains("Sodium")
            );
        });
    }

    #[test]
    fn a_file_already_in_the_pack_cannot_be_uploaded() {
        let listed = file(
            "copy.jar",
            10,
            Some(UploadBlocker::AlreadyInPack {
                name: "Sodium".into(),
            }),
            Vec::new(),
        );
        let answered = file("again.jar", 10, None, Vec::new());
        let mut states = FileStates::default();
        states.set(
            "again.jar",
            FileState::Blocked(NotAdded::AlreadyInPack {
                name: "Sodium".into(),
            }),
        );

        assert!(!states.offers_actions(&listed));
        assert!(!states.offers_actions(&answered));
        assert!(
            states
                .plain_uploads(&[listed, answered], &limits())
                .is_empty()
        );
    }

    #[test]
    fn a_file_added_from_its_provider_offers_nothing_more() {
        let published = file("b.jar", 10, None, vec![found(ModSource::CurseForge)]);
        let plain = file("d.jar", 10, None, Vec::new());
        let mut states = FileStates::default();
        states.set("b.jar", FileState::Added(ModSource::CurseForge));
        states.set("d.jar", FileState::Added(ModSource::Quadrant));

        assert!(!states.offers_actions(&published));
        assert!(!states.offers_actions(&plain));
        assert!(
            states
                .plain_uploads(&[published, plain], &limits())
                .is_empty()
        );
    }

    #[test]
    fn a_declined_or_refused_file_keeps_its_button_outside_upload_all() {
        let declined = file("a.jar", 10, None, Vec::new());
        let refused = file("b.jar", 10, None, Vec::new());
        let failed = file("c.jar", 10, None, Vec::new());
        let mut states = FileStates::default();
        states.set("a.jar", FileState::NeedsAgreement(LimitReason::Storage));
        states.decline("a.jar");
        states.set(
            "b.jar",
            FileState::Blocked(NotAdded::Refused(LimitReason::FileCount)),
        );
        states.set("c.jar", FileState::Failed("offline".into()));

        assert_eq!(
            *states.get("a.jar"),
            FileState::Blocked(NotAdded::DeclinedExisting)
        );
        assert!(states.offers_actions(&declined));
        assert!(states.offers_actions(&refused));
        assert!(states.offers_actions(&failed));
        assert_eq!(
            states.plain_uploads(&[declined, refused, failed], &limits()),
            ["c.jar"]
        );
    }

    #[test]
    fn a_late_cancel_does_not_undo_an_answer() {
        let mut states = FileStates::default();
        states.set("a.jar", FileState::Working);
        states.decline("a.jar");
        states.decline("idle.jar");

        assert_eq!(*states.get("a.jar"), FileState::Working);
        assert_eq!(*states.get("idle.jar"), FileState::Idle);
    }

    #[test]
    fn questions_wait_for_nothing_to_run_and_come_one_at_a_time() {
        let files = [
            file("a.jar", 500, None, Vec::new()),
            file("b.jar", 500, None, Vec::new()),
            file("c.jar", 10, None, Vec::new()),
        ];
        let mut states = FileStates::default();
        states.set("b.jar", FileState::NeedsAgreement(LimitReason::TooLarge));
        states.set("a.jar", FileState::NeedsAgreement(LimitReason::Storage));
        states.set("c.jar", FileState::Working);

        assert!(states.next_question(&files, true).is_none());

        states.set("c.jar", FileState::Added(ModSource::Quadrant));
        let (asked, reason) = states.next_question(&files, false).unwrap();
        assert_eq!(
            (asked.file_name.as_str(), reason),
            ("a.jar", LimitReason::Storage)
        );

        states.decline("a.jar");
        let (asked, reason) = states.next_question(&files, false).unwrap();
        assert_eq!(
            (asked.file_name.as_str(), reason),
            ("b.jar", LimitReason::TooLarge)
        );
    }

    #[test]
    fn files_the_pack_no_longer_lists_are_forgotten() {
        let mut states = FileStates::default();
        states.set("gone.jar", FileState::Added(ModSource::Quadrant));
        states.set("kept.jar", FileState::Added(ModSource::Modrinth));
        states.keep_listed(&[file("kept.jar", 10, None, Vec::new())]);

        assert_eq!(*states.get("gone.jar"), FileState::Idle);
        assert_eq!(
            *states.get("kept.jar"),
            FileState::Added(ModSource::Modrinth)
        );
    }

    #[test]
    fn each_provider_is_named_once() {
        let matches = [
            found(ModSource::Modrinth),
            found(ModSource::CurseForge),
            found(ModSource::Modrinth),
        ];
        let sources = matches.iter().map(|found| &found.source);
        assert_eq!(provider_names(sources), "Modrinth, CurseForge");
    }

    #[test]
    fn a_file_its_author_bars_apps_from_is_only_uploaded_after_a_warning() {
        let barred = UnknownModFile {
            barred_on: vec![ModSource::CurseForge],
            ..file("barred.jar", 10, None, Vec::new())
        };
        assert!(matches!(
            row_action(&barred, &limits()),
            RowAction::Published([])
        ));
        assert!(
            FileStates::default()
                .plain_uploads(std::slice::from_ref(&barred), &limits())
                .is_empty()
        );
        let warning = describe_published(&barred, "uploadPublishedOn");
        let expected = t_with("uploadPublishedNotAddable", &[("providers", "CurseForge")]);
        assert_eq!(warning, expected);
    }

    /// Shows `files` in an open panel, as a listing would.
    fn list(panel: &mut UnknownModUploads, files: Vec<UnknownModFile>) {
        panel.listing_task = Task::ready(());
        panel.listing = Loadable::Ready(Listing {
            unknown: UnknownModFiles {
                files,
                provider_check_failed: false,
            },
            uploads: ModUploads {
                can_upload: true,
                limits: limits(),
                usage: quadrant_core::account::mod_uploads::UploadUsage {
                    file_count: 0,
                    total_size: 0,
                },
                files: Vec::new(),
            },
        });
    }

    /// A panel over a pack "Pack" that holds `unknown.jar`.
    fn open_panel(
        dir: &std::path::Path,
        cx: &mut gpui::TestAppContext,
    ) -> (gpui::Entity<UnknownModUploads>, gpui::VisualTestContext) {
        let pack = dir.join("mc/modpacks/Pack");
        std::fs::create_dir_all(&pack).unwrap();
        std::fs::write(pack.join("unknown.jar"), b"jar").unwrap();
        std::fs::write(
            pack.join("modConfigV2.json"),
            r#"{"modConfigVersion":"2","name":"Pack","version":"1.21.1","modLoader":"Fabric","mods":[]}"#,
        )
        .unwrap();
        crate::test_app::open(dir, cx, |_, cx| UnknownModUploads::new("Pack".into(), cx))
    }

    #[gpui::test]
    fn a_reopened_panel_waits_for_the_work_it_left(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = open_panel(dir.path(), cx);
        let jar = || file("unknown.jar", 3, None, Vec::new());
        let added = InstalledMod {
            // An unnamed mod is looked up at its provider.
            name: "Found".into(),
            ..found(ModSource::Modrinth)
        };
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                list(panel, vec![jar()]);
                let action = FileAction::AddFrom(Box::new(added));
                panel.run("unknown.jar".into(), action, window, cx);
                panel.close(cx);
                panel.reopen(cx);
                list(panel, vec![jar()]);
                assert!(
                    panel.busy(),
                    "the other buttons would start a second action"
                );
                assert_eq!(*panel.states.get("unknown.jar"), FileState::Working);
            })
        });
        crate::test_app::wait_for(&mut cx, "the action", |cx| {
            panel.read_with(cx, |panel, _| !panel.busy())
        });
        // Listed again, which fails with nobody signed in.
        crate::test_app::wait_for(&mut cx, "the new listing", |cx| {
            panel.read_with(cx, |panel, _| panel.refresh_failed.is_some())
        });
        assert_eq!(
            panel.read_with(&cx, |panel, _| panel.states.get("unknown.jar").clone()),
            FileState::Added(ModSource::Modrinth)
        );
    }

    #[gpui::test]
    fn a_closed_panel_forgets_how_its_work_went(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (panel, mut cx) = open_panel(dir.path(), cx);
        cx.update(|window, cx| {
            panel.update(cx, |panel, cx| {
                list(panel, vec![file("unknown.jar", 3, None, Vec::new())]);
                let action = FileAction::Upload {
                    reference_existing: false,
                };
                panel.run("unknown.jar".into(), action, window, cx);
                panel.close(cx);
                assert!(panel.working());
            })
        });
        crate::test_app::wait_for(&mut cx, "the upload", |cx| {
            panel.read_with(cx, |panel, _| !panel.working())
        });
        assert_eq!(
            panel.read_with(&cx, |panel, _| panel.states.get("unknown.jar").clone()),
            FileState::Idle
        );
    }

    struct Blank;

    impl Render for Blank {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    #[gpui::test]
    fn enter_confirms_unless_cancel_has_the_focus(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| Blank);
        for (keys, answer) in [
            ("enter", "confirmed"),
            ("tab enter", "confirmed"),
            ("tab tab enter", "cancelled"),
            ("escape", "cancelled"),
        ] {
            let answers = Rc::new(std::cell::RefCell::new(Vec::new()));
            cx.update(|window, cx| {
                window.activate_window();
                let (confirmed, cancelled) = (answers.clone(), answers.clone());
                confirm(
                    "Delete?".into(),
                    "For good.".into(),
                    "Delete".into(),
                    move |_, _| confirmed.borrow_mut().push("confirmed"),
                    move |_, _| cancelled.borrow_mut().push("cancelled"),
                    window,
                    cx,
                )
            });
            cx.run_until_parked();
            for key in keys.split(' ') {
                cx.simulate_keystrokes(key);
                cx.run_until_parked();
            }
            assert_eq!(*answers.borrow(), [answer], "{keys}");
            assert!(!cx.update(|window, cx| window.has_active_dialog(cx)));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_published_file_fits_the_panel() {
        crate::test_app::at_every_size(|locale, page| {
            let dir = tempfile::tempdir().unwrap();
            let mut cx = crate::test_app::with_real_text();
            let (panel, mut cx) = open_panel(dir.path(), &mut cx);
            // The panel's margins inside its page.
            cx.simulate_resize(gpui::size(page - px(56.), px(700.)));
            panel.update(&mut cx, |panel, cx| {
                let matches = vec![found(ModSource::Modrinth), found(ModSource::CurseForge)];
                let name = "sodium-fabric-0.6.13+mc1.21.1.jar";
                list(panel, vec![file(name, 10, None, matches)]);
                cx.notify();
            });
            cx.run_until_parked();
            let [row, name, warning, button] =
                ["file-0", "file-name-0", "file-warning-0", "upload-anyway-0"]
                    .map(|part| cx.debug_bounds(part).expect(part));
            assert!(name.size.width >= px(240.), "{locale:?} {page}: {name:?}");
            for part in [name, warning, button] {
                assert!(
                    row.left() <= part.left() && part.right() <= row.right(),
                    "{locale:?} {page}: {part:?} leaves {row:?}"
                );
            }
        });
    }
}
