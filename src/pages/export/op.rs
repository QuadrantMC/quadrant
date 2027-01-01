//! Writing a modpack's export.

use std::{path::PathBuf, sync::Arc};

use gpui::{App, SharedString};
#[cfg(feature = "launcher")]
use quadrant_core::launcher::server_pack::{Destination, ServerOptions, ServerPlan};
use quadrant_core::{
    modpacks::export::Extras,
    pack_export::{ExportOptions, ExportPlan},
};
use quadrant_host::QuadrantHost;
#[cfg(feature = "launcher")]
use quadrant_host::launcher::GiveUp;
use tokio::sync::Notify;

#[cfg(feature = "launcher")]
use crate::snackbar::Action;
use crate::{
    i18n::t,
    ops::Op,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
};

#[derive(Clone)]
pub enum What {
    /// For Modrinth or CurseForge.
    Planned(Box<ExportPlan>, ExportOptions),
    /// Every file of the modpack.
    Whole { modpack: String, extras: Extras },
    /// A server with the modpack.
    #[cfg(feature = "launcher")]
    Server(Box<Server>),
}

#[cfg(feature = "launcher")]
#[derive(Clone)]
pub struct Server {
    pub plan: ServerPlan,
    pub options: ServerOptions,
    pub is_zip: bool,
}

/// Exports for Prism Launcher are the instances' own
/// [`Op`](crate::instances::Op).
#[derive(Clone)]
pub struct Export {
    pub what: What,
    pub to: PathBuf,
    stop: Arc<Notify>,
    /// Dropping the future leaves the host at a server.
    #[cfg(feature = "launcher")]
    give_up: GiveUp,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    Done,
    Cancelled,
}

impl Export {
    pub fn new(what: What, to: PathBuf) -> Self {
        Self {
            what,
            to,
            stop: Arc::default(),
            #[cfg(feature = "launcher")]
            give_up: GiveUp::default(),
        }
    }

    /// Leaves what was where it writes to.
    pub fn stop(&self) {
        #[cfg(feature = "launcher")]
        self.give_up.now();
        self.stop.notify_one();
    }
}

#[cfg(feature = "launcher")]
impl Server {
    pub fn destination(&self, to: PathBuf) -> Destination {
        match self.is_zip {
            true => Destination::Zip(to),
            false => Destination::Folder(to),
        }
    }
}

impl Op for Export {
    type Done = Outcome;

    /// There is one snackbar and one taskbar entry for how far it is.
    fn waits_for(&self, _: &Self) -> bool {
        true
    }

    #[cfg(feature = "launcher")]
    fn blocked(&self, cx: &App) -> bool {
        super::prism::running(cx).is_some()
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        let stop = self.stop.clone();
        let export = async {
            match self.what {
                What::Planned(plan, options) => host.write_export(*plan, options, self.to).await,
                What::Whole { modpack, extras } => {
                    host.export_modpack_with(modpack, self.to, extras).await
                }
                #[cfg(feature = "launcher")]
                What::Server(server) => {
                    let to = server.destination(self.to);
                    let (plan, options) = (&server.plan, &server.options);
                    let launcher = host.launcher();
                    launcher
                        .write_server_pack(plan, options, &to, self.give_up)
                        .await
                }
            }
        };
        tokio::select! {
            biased;
            () = stop.notified() => Ok(Outcome::Cancelled),
            result = export => result.map(|()| Outcome::Done),
        }
    }

    fn ended(&self, result: &Result<Outcome, SharedString>, cx: &mut App) {
        taskbar::clear(cx, Job::Export);
        match result {
            #[cfg(feature = "launcher")]
            Ok(Outcome::Done) if matches!(self.what, What::Server(_)) => {
                let to = self.to.clone();
                let show = Action::new("showInFolder", move |_, cx| cx.reveal_path(&to));
                let text = t("serverPackMade");
                snackbar::offer(cx, SnackbarKind::Success, text, vec![show]);
            }
            // How far it is says so itself.
            Ok(Outcome::Done) => {}
            Ok(Outcome::Cancelled) => {
                snackbar::show(cx, SnackbarKind::Neutral, t("exportCancelled"));
            }
            Err(error) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
        }
    }
}
