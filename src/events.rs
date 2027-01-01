//! Hands what the host reports to the views, and shows the user what they
//! should hear of wherever they are.

use std::time::Duration;

use gpui::{App, AppContext as _, Context, Entity, EventEmitter, Global, Task};
use quadrant_core::events::{HostEvent, ModpackSyncWarning, Progress};
use tokio::sync::{broadcast::error::RecvError, mpsc, oneshot};

use crate::{
    backend::Backend,
    favorites::FavoriteStore,
    i18n::t_with,
    launcher,
    local_packs::LocalPacks,
    snackbar::{self, Message, Snack, SnackbarKind},
    social,
    taskbar::{self, Job},
};
#[cfg(feature = "launcher")]
use crate::{instances::Instances, play_together, while_playing};

/// Emits every event of the host, and [`SettingsChanged`]. Views subscribe to
/// it, so that nothing else receives from the host.
pub struct HostEvents {
    settling: Task<()>,
    /// Those who want to know when nothing is left to receive.
    waiting: mpsc::UnboundedSender<oneshot::Sender<()>>,
}

/// Settings sync stored other settings, and is done with it: a pull reports
/// each setting on its own, but the config only has to be read once.
pub struct SettingsChanged;

/// How long no other setting has to change before [`SettingsChanged`].
const SETTLE: Duration = Duration::from_millis(50);

/// How long the snackbar of a change stays up before the one about its push
/// takes its place. The push fails just before the change reports its success.
const AFTER_THE_CHANGE: Duration = Duration::from_secs(2);

impl EventEmitter<HostEvent> for HostEvents {}
impl EventEmitter<SettingsChanged> for HostEvents {}

struct GlobalHostEvents(Entity<HostEvents>);

impl Global for GlobalHostEvents {}

/// Starts receiving. Views may follow the events from here on.
pub fn install(cx: &mut App) {
    let mut received = Backend::global(cx).subscribe_events();
    let (waiting, mut waits) = mpsc::unbounded_channel::<oneshot::Sender<()>>();
    let events = cx.new(|_| HostEvents {
        settling: Task::ready(()),
        waiting,
    });
    cx.set_global(GlobalHostEvents(events.clone()));
    follow_host(cx);
    cx.spawn(async move |cx| {
        loop {
            let event = tokio::select! {
                biased;
                event = received.recv() => event,
                Some(waiting) = waits.recv() => {
                    let _ = waiting.send(());
                    continue;
                }
            };
            match event {
                Ok(event) => events.update(cx, |events, cx| events.receive(event, cx)),
                Err(RecvError::Lagged(missed)) => {
                    log::warn!("Missed {missed} host events");
                    cx.update(follow_host);
                }
                Err(RecvError::Closed) => break,
            }
        }
    })
    .detach();
}

/// Takes over what the host says now, whatever it reported.
fn follow_host(cx: &mut App) {
    launcher::follow_host(cx);
    social::follow_host(cx);
    #[cfg(feature = "launcher")]
    play_together::follow_host(cx);
}

impl HostEvents {
    pub fn global(cx: &App) -> Entity<Self> {
        cx.global::<GlobalHostEvents>().0.clone()
    }

    /// Ends once the views have everything that was reported before this. What a
    /// change reported on its way would otherwise undo what they show at its end.
    pub fn received(cx: &App) -> impl Future<Output = ()> + use<> {
        let (done, received) = oneshot::channel();
        if let Some(events) = cx.try_global::<GlobalHostEvents>() {
            let _ = events.0.read(cx).waiting.send(done);
        }
        async {
            let _ = received.await;
        }
    }

    fn receive(&mut self, event: HostEvent, cx: &mut Context<Self>) {
        show(&event, cx);
        if matches!(event, HostEvent::SettingChanged(_)) {
            self.settling = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SETTLE).await;
                let _ = this.update(cx, |_, cx| cx.emit(SettingsChanged));
            });
        }
        cx.emit(event);
    }
}

/// What the user is shown of `event` whatever page is open.
fn show(event: &HostEvent, cx: &mut App) {
    match event {
        HostEvent::ExportProgress(progress) => {
            taskbar::progress(cx, Job::Export, *progress);
            snackbar::present(cx, export_snack(*progress));
        }
        HostEvent::ModpackDownloadProgress { progress, .. } => {
            taskbar::progress(cx, Job::ModpackDownload, *progress)
        }
        HostEvent::ModpackDownloadFailed { .. } => taskbar::clear(cx, Job::ModpackDownload),
        HostEvent::ModpackSyncWarning(warning) => {
            snackbar::present(cx, sync_warning_snack(warning))
        }
        HostEvent::ModpackPushFailed { modpack } => {
            let text = t_with("modpackPushFailed", &[("name", modpack)]);
            cx.spawn(async move |cx| {
                cx.background_executor().timer(AFTER_THE_CHANGE).await;
                cx.update(|cx| snackbar::present(cx, snackbar::warning(text)));
            })
            .detach();
        }
        HostEvent::ModpackShared(shared) => {
            let uses_left = shared.uses_left.to_string();
            let text = t_with("copiedToClipboard", &[("amount", &uses_left)]);
            snackbar::show(cx, SnackbarKind::Neutral, text);
        }
        HostEvent::LibraryChanged => {
            LocalPacks::changed(cx);
            FavoriteStore::refresh(cx);
        }
        // The views that follow these show them.
        HostEvent::ModProgress(_)
        | HostEvent::SettingChanged(_)
        | HostEvent::NotificationsChanged(_)
        | HostEvent::AccountChanged
        | HostEvent::SyncedModpacksChanged { .. }
        | HostEvent::FriendsChanged => {}
        HostEvent::SocialShown(_) => social::follow_host(cx),
        #[cfg(feature = "launcher")]
        HostEvent::PlayTogetherShown(_) => social::follow_host(cx),
        #[cfg(feature = "launcher")]
        HostEvent::PlayTogether(change) => play_together::heard(change, cx),
        #[cfg(feature = "launcher")]
        HostEvent::Instance(event) => {
            Instances::heard(event, cx);
            while_playing::heard(event, cx);
        }
        // The Settings page shows whose turn it is.
        #[cfg(feature = "launcher")]
        HostEvent::GameImport(event) => taskbar::progress(cx, Job::Import, event.progress()),
        #[cfg(feature = "launcher")]
        HostEvent::LauncherShown(_) | HostEvent::LauncherOnly(_) => launcher::follow_host(cx),
    }
}

/// The export's snackbar, put up at each step of its progress: a slate one that
/// stays while the export runs and isn't kept in the history, then an emerald
/// one at 100%.
pub fn export_snack(progress: Progress) -> Snack {
    let finished = progress.is_done();
    Snack {
        kind: if finished {
            SnackbarKind::Success
        } else {
            SnackbarKind::Neutral
        },
        message: Message::Export {
            percent: progress.percent(),
        },
        timeout: Duration::from_millis(if finished { 15_000 } else { 500_000 }),
        remember: finished,
    }
}

/// The amber snackbar for a [`ModpackSyncWarning`]: an automatic sync update
/// held back for the user to apply (`applied` false, as it adds or changes
/// Online mods or the pack has changes that weren't synced), or one applied
/// with files Quadrant couldn't verify.
fn sync_warning_snack(warning: &ModpackSyncWarning) -> Snack {
    let name = ("name", warning.name.as_str());
    let text = if warning.applied {
        let unverified = warning.unverified_mods.len().to_string();
        t_with("modpackSyncUnverified", &[name, ("amount", &unverified)])
    } else {
        t_with("modpackSyncNeedsReview", &[name])
    };
    snackbar::warning(text)
}

/// Acts as if the host had sent `event`.
#[cfg(test)]
pub fn report(event: HostEvent, cx: &mut gpui::VisualTestContext) {
    let events = cx.update(|_, cx| HostEvents::global(cx));
    events.update(cx, |events, cx| events.receive(event, cx));
    cx.run_until_parked();
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use quadrant_core::{
        events::{ModProgress, ModStage},
        models::QuadrantShareSubmissionResponse,
    };

    use super::*;
    use crate::test_app;

    #[gpui::test]
    fn views_receive_what_the_host_publishes(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        std::fs::create_dir(dir.path().join("mc/modpacks/Alpha")).unwrap();
        let archive = dir.path().join("Alpha.zip");
        let exported = Rc::new(Cell::new(false));
        let done = exported.clone();
        let _following = cx.update(|_, cx| {
            Backend::global(cx).run_logged(cx, "export", move |host| async move {
                host.export_modpack_to("Alpha".to_string(), archive).await
            });
            cx.subscribe(&HostEvents::global(cx), move |_, event: &HostEvent, _| {
                if *event == HostEvent::ExportProgress(Progress::DONE) {
                    done.set(true);
                }
            })
        });
        test_app::wait_for(&mut cx, "the export to be reported", |_| exported.get());
    }

    #[gpui::test]
    fn settings_that_change_together_are_announced_once(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        let announced = Rc::new(Cell::new(0));
        let count = announced.clone();
        let _following = cx.update(|_, cx| {
            cx.subscribe(&HostEvents::global(cx), move |_, _: &SettingsChanged, _| {
                count.set(count.get() + 1)
            })
        });
        let setting = |key: &str| HostEvent::SettingChanged(key.to_string());

        report(setting("uiScale"), &mut cx);
        cx.executor().advance_clock(SETTLE / 2);
        report(setting("clipIcons"), &mut cx);
        // Only a setting makes the wait start over.
        report(HostEvent::AccountChanged, &mut cx);
        cx.executor().advance_clock(SETTLE / 2);
        cx.run_until_parked();
        assert_eq!(announced.get(), 0);
        cx.executor().advance_clock(SETTLE / 2);
        cx.run_until_parked();
        assert_eq!(announced.get(), 1);

        report(setting("uiScale"), &mut cx);
        cx.executor().advance_clock(SETTLE);
        cx.run_until_parked();
        assert_eq!(announced.get(), 2);
    }

    #[gpui::test]
    fn what_the_views_follow_shows_no_snackbar(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        for event in [
            HostEvent::ModProgress(ModProgress {
                mod_id: "sodium".into(),
                modpack: Some("Alpha".into()),
                stage: ModStage::Download,
                progress: Progress::DONE,
            }),
            HostEvent::SettingChanged("uiScale".into()),
            HostEvent::NotificationsChanged(Vec::new()),
            HostEvent::SyncedModpacksChanged { modpack_id: None },
        ] {
            report(event, &mut cx);
        }
        assert_eq!(cx.update(|_, cx| snackbar::text(cx)), None);
    }

    #[gpui::test]
    fn a_share_says_how_many_uses_are_left(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        let shared = QuadrantShareSubmissionResponse {
            code: 1234567,
            uses_left: 9,
        };
        report(HostEvent::ModpackShared(shared), &mut cx);
        assert_eq!(
            cx.update(|_, cx| snackbar::text(cx)).as_deref(),
            Some("Copied to clipboard, 9 uses left")
        );
    }

    #[gpui::test]
    fn a_failed_push_is_shown_after_the_change_it_carried(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        let modpack = "Alpha".to_string();
        report(HostEvent::ModpackPushFailed { modpack }, &mut cx);
        cx.update(|_, cx| snackbar::show(cx, SnackbarKind::Success, "Installed"));
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| snackbar::text(cx)).as_deref(),
            Some("Installed")
        );

        cx.executor().advance_clock(AFTER_THE_CHANGE);
        cx.run_until_parked();
        assert_eq!(
            cx.update(|_, cx| snackbar::text(cx)).as_deref(),
            Some(
                "Quadrant couldn't sync the changes to Alpha. They will be sent with its next change."
            )
        );
    }

    #[test]
    fn an_export_counts_up_then_settles_in_emerald() {
        let running = export_snack(Progress::new(0.426));
        assert_eq!(running.message, Message::Export { percent: 43 });
        assert_eq!(running.kind, SnackbarKind::Neutral);
        assert!(!running.remember);
        assert_eq!(running.timeout, Duration::from_millis(500_000));
        let done = export_snack(Progress::DONE);
        assert_eq!(done.message, Message::Export { percent: 100 });
        assert_eq!(done.kind, SnackbarKind::Success);
        assert!(done.remember);
        assert_eq!(done.timeout, Duration::from_millis(15_000));
        assert_eq!(
            export_snack(Progress::new(0.999)).kind,
            SnackbarKind::Neutral
        );
    }

    #[test]
    fn a_sync_warning_names_the_pack_and_what_happened() {
        let mut warning = ModpackSyncWarning {
            modpack_id: "id".into(),
            name: "Alpha".into(),
            applied: false,
            online_mods: vec!["Linked".into()],
            unverified_mods: vec!["One".into(), "Two".into()],
            uploaded_mods: Vec::new(),
        };
        let held = sync_warning_snack(&warning);
        assert_eq!(held.kind, SnackbarKind::Warning);
        assert_eq!(
            held.message,
            Message::from("An update to Alpha needs your review")
        );
        warning.applied = true;
        assert_eq!(
            sync_warning_snack(&warning).message,
            Message::from("Alpha was updated, but Quadrant couldn't verify 2 of its files.")
        );
    }
}
