//! Making a modpack of one from CurseForge or Modrinth.

use std::sync::Arc;

use gpui::{AnyWindowHandle, App, SharedString, Window};
use quadrant_core::{
    install::{ProjectRef, modpack::PackImport},
    pack_file::PackFile,
};
use quadrant_host::{MadePack, QuadrantHost};
use tokio::sync::Notify;

use super::missing;
use crate::{
    dialog::{self, Ask},
    i18n::{t, t_count, t_with},
    local_packs::LocalPacks,
    ops::{InFlight, Op},
    pages::is_installing,
    snackbar::{self, SnackbarKind},
};

#[derive(Clone)]
pub struct PackOp {
    pub project: ProjectRef,
    /// The version of the modpack, by the provider's id for it.
    pub file_id: String,
    /// What the new modpack is called.
    pub name: String,
    /// The address of its picture on the website.
    pub icon: String,
    /// In MB. `None` for what the modpack asks for.
    pub memory: Option<u64>,
    /// The modpack's file, once the user agreed to where else it downloads
    /// from and what it brings of its own.
    agreed: Option<Box<PackFile>>,
    window: AnyWindowHandle,
    stop: Arc<Notify>,
}

pub enum Got {
    Made(MadePack),
    /// It also downloads from other websites or brings mods of its own, and
    /// nothing was made of it yet.
    Asks(Box<PackFile>),
    Stopped,
}

impl PackOp {
    pub fn new(
        project: ProjectRef,
        file_id: String,
        name: String,
        icon: String,
        memory: Option<u64>,
        window: &Window,
    ) -> Self {
        Self {
            project,
            file_id,
            name,
            icon,
            memory,
            agreed: None,
            window: window.window_handle(),
            stop: Arc::default(),
        }
    }

    /// Gives the install up. It leaves nothing behind.
    pub fn stop(&self) {
        self.stop.notify_one();
    }

    /// The install of `pack`, wherever it downloads from.
    pub(super) fn agreed_to(self, pack: PackFile) -> Self {
        Self {
            agreed: Some(Box::new(pack)),
            ..self
        }
    }

    async fn make(self, host: QuadrantHost) -> anyhow::Result<Got> {
        let pack = match self.agreed {
            Some(pack) => *pack,
            None => {
                let pack = host.fetch_pack(&self.project, &self.file_id).await?;
                if !pack.other_sites().is_empty() || pack.unlisted > 0 {
                    return Ok(Got::Asks(Box::new(pack)));
                }
                pack
            }
        };
        let memory = self.memory.or(pack.memory);
        let import = PackImport {
            pack,
            name: self.name,
            turn_on_optional: false,
            icon: Some(self.icon),
        };
        Ok(Got::Made(host.import_modpack(import, memory).await?))
    }

    /// Names what Quadrant can't vouch for and installs the modpack if that is fine.
    fn ask(&self, pack: PackFile, window: &mut Window, cx: &mut App) {
        let sites = pack.other_sites().join(", ");
        let sites = (!sites.is_empty()).then(|| t_with("packOtherSites", &[("sites", &sites)]));
        let unlisted = pack.unlisted;
        let unlisted = (unlisted > 0).then(|| t_count("importFileUnlisted", unlisted, &[]));
        let texts: Vec<_> = sites.into_iter().chain(unlisted).collect();
        let agreed = self.clone().agreed_to(pack);
        Ask::new(
            t_with("reviewInstallTitle", &[("name", &self.name)]),
            t("reviewInstallAnyway"),
        )
        .open(
            dialog::text(texts.join("\n\n")),
            move |_, cx| {
                InFlight::start(agreed, cx);
            },
            window,
            cx,
        );
    }
}

impl Op for PackOp {
    type Done = Got;

    fn waits_for(&self, running: &Self) -> bool {
        self.project == running.project || self.name.to_lowercase() == running.name.to_lowercase()
    }

    fn blocked(&self, cx: &App) -> bool {
        is_installing(&self.name, cx)
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Got> {
        let stop = self.stop.clone();
        tokio::select! {
            biased;
            () = stop.notified() => Ok(Got::Stopped),
            got = self.make(host) => got,
        }
    }

    fn ended(&self, result: &Result<Got, SharedString>, cx: &mut App) {
        LocalPacks::changed(cx);
        let made = match result {
            Ok(Got::Made(made)) => &made.pack,
            Ok(Got::Asks(pack)) => {
                let pack = PackFile::clone(pack);
                let asked = self
                    .window
                    .update(cx, |_, window, cx| self.ask(pack, window, cx));
                if let Err(error) = asked {
                    log::warn!("Nobody is there to agree to {}: {error:#}", self.name);
                }
                return;
            }
            Ok(Got::Stopped) => return,
            Err(error) => return snackbar::show(cx, SnackbarKind::Error, error.clone()),
        };
        let mut text = t_with("packInstalled", &[("name", &made.name)]).to_string();
        if !made.turned_off.is_empty() {
            text.push(' ');
            text.push_str(&t_count("packOptionalOff", made.turned_off.len(), &[]));
        }
        if made.left_out > 0 {
            let left_out = t_count("filesLeftOut", made.left_out, &[]);
            text.push_str(&format!(" {left_out}."));
        }
        snackbar::show(cx, SnackbarKind::Success, text);
        if !made.missing.is_empty() {
            let (name, files) = (made.name.clone(), made.missing.clone());
            let opened = self
                .window
                .update(cx, |_, window, cx| missing::open(name, files, window, cx));
            if let Err(error) = opened {
                log::warn!("Can't show what {} misses: {error:#}", self.name);
            }
        }
    }
}
