//! What is done to a log or a recording.

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{App, ClipboardItem, SharedString};
use quadrant_core::launcher::share::Preview;
use quadrant_host::{QuadrantHost, launcher::SharedLog};

use crate::{
    i18n::{t, t_with},
    ops::{self, InFlight},
    snackbar::{self, Message, Offer, Snack, SnackbarKind},
    web,
};

/// How long the link stays up to be opened or taken back.
const LINK_STAYS: Duration = Duration::from_secs(20);

#[derive(Clone, Debug)]
pub enum Op {
    /// Puts what the user saw of the instance's `run` on the site.
    Share {
        id: String,
        run: String,
        preview: Arc<Preview>,
    },
    /// Deletes the log with this id from the site.
    Unshare(String),
    DeleteRecording {
        id: String,
        recording: PathBuf,
    },
}

impl ops::Op for Op {
    /// What was shared.
    type Done = Option<SharedLog>;

    fn waits_for(&self, running: &Self) -> bool {
        match (self, running) {
            (Self::Share { .. }, Self::Share { .. }) => true,
            (Self::Unshare(log), Self::Unshare(other)) => log == other,
            (
                Self::DeleteRecording { recording, .. },
                Self::DeleteRecording {
                    recording: other, ..
                },
            ) => recording == other,
            _ => false,
        }
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Option<SharedLog>> {
        let launcher = host.launcher();
        match self {
            Self::Share { id, run, preview } => launcher.share(&id, &run, &preview).await.map(Some),
            Self::Unshare(log) => launcher.unshare(&log).await.map(|()| None),
            Self::DeleteRecording { id, recording } => {
                launcher.delete_recording(&id, &recording).map(|()| None)
            }
        }
    }

    fn ended(&self, result: &Result<Option<SharedLog>, SharedString>, cx: &mut App) {
        match (self, result) {
            (_, Err(error)) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
            (Self::Share { .. }, Ok(Some(log))) => hand_over(&log.url, &log.id, cx),
            (Self::Unshare(_), Ok(_)) => {
                snackbar::show(cx, SnackbarKind::Success, t("sharedLogDeleted"))
            }
            (Self::DeleteRecording { .. }, Ok(_)) => snackbar::show(cx, SnackbarKind::Deleted, ""),
            (Self::Share { .. }, Ok(None)) => {}
        }
    }
}

/// Copies the link of a log that was shared just now and says so.
pub(super) fn hand_over(url: &str, id: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(url.to_string()));
    let snack = Snack {
        kind: SnackbarKind::Success,
        message: Message::Text(t_with("logLinkCopied", &[("link", &short(url))])),
        timeout: LINK_STAYS,
        remember: true,
    };
    let (url, id) = (url.to_string(), id.to_string());
    let offers = vec![
        Offer::new(t("openLink"), move |_, cx| web::open_external(&url, cx)),
        Offer::new(t("deleteFromSite"), move |_, cx| {
            InFlight::start(Op::Unshare(id.clone()), cx);
        }),
    ];
    snackbar::offer(cx, snack, offers);
}

/// "mclo.gs/AbC123"
pub fn short(url: &str) -> String {
    url.trim_start_matches("https://").to_string()
}
