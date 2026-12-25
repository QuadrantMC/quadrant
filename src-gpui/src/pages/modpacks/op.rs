//! What the page's buttons do to the modpacks folder, Quadrant Sync and
//! Quadrant Share.

use std::{mem::discriminant, path::PathBuf, sync::Arc};

use gpui::{App, ClipboardItem, SharedString, Window};
use quadrant_core::{
    error::is_cloud_sync_conflict,
    links::share_link,
    models::{CloudLink, InstalledModpack, LocalModpack},
    modpacks::FREE_MODPACK,
};
use quadrant_host::QuadrantHost;

use super::form::NewModpack;
use crate::{
    dialog::{self, Ask},
    i18n::t,
    installs::ModOp,
    local_packs::LocalPacks,
    ops::{self, InFlight},
    pages::mod_uploads::FileOp,
    snackbar::{self, SnackbarKind},
    taskbar::{self, Job},
};

/// A change to the modpacks folder or to Quadrant Sync. Changes run side by
/// side unless they share a [`Lane`].
#[derive(Clone, Debug)]
pub enum Op {
    Apply(String),
    Delete(String),
    Create(NewModpack),
    /// Replaces the applied modpack with an empty one, like the desktop app's
    /// "Clear" button.
    Clear,
    /// Renames a modpack or changes its version or loader.
    Update {
        from: String,
        to: NewModpack,
    },
    Export {
        name: String,
        to: PathBuf,
    },
    /// Shares an installed modpack on Quadrant Share.
    Share(String),
    /// Shares a Quadrant Sync pack that isn't installed.
    ShareRaw(Box<InstalledModpack>),
    /// Pushes a modpack to Quadrant Sync; `overwrite` replaces a newer cloud copy.
    Sync {
        modpack: Arc<LocalModpack>,
        overwrite: bool,
    },
    /// Downloads a pack from Quadrant Sync or Quadrant Share.
    Install {
        modpack: Box<InstalledModpack>,
        link: Option<CloudLink>,
    },
    Kick {
        modpack_id: String,
        username: String,
    },
    Invite {
        modpack_id: String,
        username: String,
        admin: bool,
    },
    DeleteSynced(String),
    /// Looks a Quadrant Share code up.
    ResolveShare(String),
}

/// What a finished op hands back to the page.
#[derive(Debug)]
pub enum Outcome {
    Done,
    /// A Quadrant Share link for the clipboard.
    Copy(String),
    /// The modpack a share code stands for.
    Shared {
        modpack: Box<InstalledModpack>,
        code: String,
    },
    /// The cloud has a newer copy of the modpack, which only an `overwrite`
    /// replaces.
    OlderThanCloud,
}

impl ops::Op for Op {
    type Done = Outcome;

    fn waits_for(&self, running: &Self) -> bool {
        let lanes = running.lanes();
        self.lanes().iter().any(|lane| lanes.contains(lane))
    }

    /// A mod can't be put into a modpack that is gone or has another name by
    /// the time it is downloaded, and one put into a modpack that is replaced
    /// goes with it.
    fn blocked(&self, cx: &App) -> bool {
        let name = match self {
            Op::Delete(name) => name,
            Op::Update { from, to } if *from != to.name => from,
            Op::Install { modpack, .. } => &modpack.name,
            _ => return false,
        };
        InFlight::<ModOp>::is_any(cx, |op| op.modpack() == Some(name))
            || InFlight::<FileOp>::is_any(cx, |op| op.modpack == *name)
    }

    fn same(&self, running: &Self) -> bool {
        match (self, running) {
            (
                Op::Kick { username, .. },
                Op::Kick {
                    username: other, ..
                },
            ) if username != other => false,
            _ => {
                discriminant(self) == discriminant(running)
                    && self.lanes().first() == running.lanes().first()
            }
        }
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        match self {
            Op::Apply(name) => host.frontend_apply_modpack(name)?,
            Op::Delete(name) => host.delete_modpack(name).await?,
            Op::Create(new) => {
                host.create_modpack(new.name, new.version, new.loader)
                    .await?
            }
            Op::Clear => host.clear_applied_modpack().await?,
            Op::Update { from, to } => {
                host.update_modpack(from, Some(to.name), Some(to.version), Some(to.loader))
                    .await?
            }
            Op::Export { name, to } => host.export_modpack_to(name, to).await?,
            Op::Share(name) => {
                let shared = host.share_modpack(name).await?;
                return Ok(Outcome::Copy(share_link(shared.code)));
            }
            Op::ShareRaw(modpack) => {
                let shared = host.share_modpack_raw(*modpack).await?;
                return Ok(Outcome::Copy(share_link(shared.code)));
            }
            Op::Sync { modpack, overwrite } => {
                match host.sync_modpack((*modpack).clone(), overwrite).await {
                    Err(error) if !overwrite && is_cloud_sync_conflict(&error) => {
                        return Ok(Outcome::OlderThanCloud);
                    }
                    synced => synced?,
                }
            }
            Op::Install { modpack, link } => match link {
                Some(link) => host.install_synced_modpack(*modpack, &link).await?,
                None => host.install_modpack(*modpack).await?,
            },
            Op::Kick {
                modpack_id,
                username,
            } => host.account().kick_member(&modpack_id, &username).await?,
            Op::Invite {
                modpack_id,
                username,
                admin,
            } => {
                host.account()
                    .invite_member(&modpack_id, &username, admin)
                    .await?
            }
            Op::DeleteSynced(modpack_id) => host.delete_synced_modpack(modpack_id).await?,
            Op::ResolveShare(code) => {
                let modpack = host.account().get_quadrant_share_modpack(&code).await?;
                return Ok(Outcome::Shared {
                    modpack: Box::new(modpack),
                    code,
                });
            }
        }
        Ok(Outcome::Done)
    }

    fn ended(&self, result: &Result<Outcome, SharedString>, cx: &mut App) {
        match self {
            Op::Install { .. } => taskbar::clear(cx, Job::ModpackDownload),
            Op::Export { .. } => taskbar::clear(cx, Job::Export),
            _ => {}
        }
        match (self, result) {
            // The Apply page asks what to do.
            (_, Ok(Outcome::OlderThanCloud)) => {}
            (_, Ok(outcome)) => {
                if let Outcome::Copy(link) = outcome {
                    cx.write_to_clipboard(ClipboardItem::new_string(link.clone()));
                }
                if let Some((kind, text)) = self.done_text() {
                    snackbar::show(cx, kind, text);
                }
            }
            (Op::ResolveShare(_), Err(error)) => {
                log::warn!("Quadrant Share lookup failed: {error}");
                snackbar::show(cx, SnackbarKind::Error, t("unsupportedDownload"));
            }
            (_, Err(error)) => snackbar::show(cx, SnackbarKind::Error, error.clone()),
        }
        LocalPacks::changed(cx);
    }
}

/// Whether a modpack is being downloaded as `name`, which replaces the one
/// there and what is put into it meanwhile.
pub fn is_installing(name: &str, cx: &App) -> bool {
    InFlight::is_any(
        cx,
        |op| matches!(op, Op::Install { modpack, .. } if modpack.name == name),
    )
}

impl Op {
    /// Asks before the op, which can't be undone, as the desktop app does.
    pub fn confirm(
        self,
        title: SharedString,
        message: SharedString,
        confirm_label: SharedString,
        window: &mut Window,
        cx: &mut App,
    ) {
        if InFlight::global(cx).read(cx).waits(&self) {
            return;
        }
        Ask::destructive(title, confirm_label).open(
            dialog::text(message),
            move |_, cx| {
                InFlight::start(self, cx);
            },
            window,
            cx,
        );
    }

    /// What the snackbar says once it worked, if anything, as the desktop
    /// app says it. `events.rs` announces a share and an export, from the
    /// host's events; clearing says nothing.
    fn done_text(&self) -> Option<(SnackbarKind, SharedString)> {
        let success = |text| Some((SnackbarKind::Success, text));
        match self {
            Op::Apply(_) => success(t("setModpackSuccess")),
            Op::Delete(_) => Some((SnackbarKind::Deleted, SharedString::default())),
            Op::Create(new) | Op::Update { to: new, .. } => {
                Some((SnackbarKind::Saved, new.summary()))
            }
            Op::Sync { .. } => success(t("modpackUpdated")),
            Op::Install { .. } => success(t("downloadSuccess")),
            Op::Invite { .. } => success(t("invite")),
            Op::DeleteSynced(_) => success(t("delete")),
            Op::Clear
            | Op::Export { .. }
            | Op::Share(_)
            | Op::ShareRaw(_)
            | Op::Kick { .. }
            | Op::ResolveShare(_) => None,
        }
    }

    /// What this op works on, its own target first. Of two ops that share a
    /// lane, the second waits for the first.
    fn lanes(&self) -> Vec<Lane<'_>> {
        match self {
            Op::Apply(name) => vec![Lane::Modpack(name), Lane::Applied],
            Op::Clear => vec![Lane::Modpack(FREE_MODPACK), Lane::Applied],
            Op::Delete(name) | Op::Export { name, .. } | Op::Share(name) => {
                vec![Lane::Modpack(name)]
            }
            Op::Create(new) => vec![Lane::Modpack(&new.name)],
            Op::Update { from, to } => vec![Lane::Modpack(from), Lane::Modpack(&to.name)],
            Op::Sync { modpack, .. } => vec![Lane::Modpack(&modpack.name)],
            Op::ShareRaw(modpack) => vec![Lane::Modpack(&modpack.name)],
            // One download at a time: the page and the taskbar show one's progress.
            Op::Install { modpack, .. } => vec![Lane::Modpack(&modpack.name), Lane::Download],
            Op::Kick { modpack_id, .. }
            | Op::Invite { modpack_id, .. }
            | Op::DeleteSynced(modpack_id) => vec![Lane::Cloud(modpack_id)],
            Op::ResolveShare(_) => vec![Lane::ShareCode],
        }
    }

    /// Whether the create or the edit dialog waits for it.
    pub fn saves(&self) -> bool {
        matches!(self, Op::Create(_) | Op::Update { .. })
    }
}

/// What an [`Op`] works on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lane<'a> {
    /// A local modpack, by name.
    Modpack(&'a str),
    /// Which modpack is applied.
    Applied,
    /// A Quadrant Sync pack, by id.
    Cloud(&'a str),
    Download,
    ShareCode,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::Op as _;
    use quadrant_core::models::ModLoader;
    use quadrant_host::QuadrantHostOptions;

    #[test]
    fn ops_wait_only_for_ops_on_the_same_thing() {
        let export = |name: &str| Op::Export {
            name: name.into(),
            to: PathBuf::new(),
        };
        assert!(!export("Alpha").waits_for(&Op::Delete("Beta".into())));
        assert!(export("Alpha").waits_for(&Op::Delete("Alpha".into())));
        // Applying swaps the mods folder, whichever pack it applies.
        assert!(Op::Apply("Alpha".into()).waits_for(&Op::Apply("Beta".into())));
        assert!(Op::Clear.waits_for(&Op::Apply("Beta".into())));
        assert!(!Op::Apply("Alpha".into()).waits_for(&export("Beta")));
    }

    #[test]
    fn a_button_shows_only_the_op_it_starts() {
        let kick = |username: &str| Op::Kick {
            modpack_id: "one".into(),
            username: username.into(),
        };
        let apply = |name: &str| Op::Apply(name.into());
        assert!(kick("sam").same(&kick("sam")));
        assert!(!kick("sam").same(&kick("bob")), "it waits, but isn't it");
        assert!(kick("sam").waits_for(&kick("bob")));
        assert!(apply("Alpha").same(&apply("Alpha")));
        assert!(!apply("Alpha").same(&apply("Beta")));
        assert!(!Op::Delete("Alpha".into()).same(&apply("Alpha")));
    }

    #[test]
    fn snackbars_say_what_the_desktop_app_says() {
        let pack = NewModpack::parse("Pack", "1.21.1", Some(ModLoader::Fabric), true).unwrap();
        assert_eq!(
            Op::Create(pack.clone()).done_text(),
            Some((SnackbarKind::Saved, "Pack | 1.21.1 | Fabric".into()))
        );
        assert_eq!(
            Op::Delete("Pack".into()).done_text(),
            Some((SnackbarKind::Deleted, SharedString::default()))
        );
        assert_eq!(Op::Clear.done_text(), None);
    }

    #[gpui::test]
    fn a_modpack_stays_while_a_mod_goes_into_it(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        cx.update(|_, cx| {
            let running = ModOp::Delete {
                modpack: "Alpha".into(),
                id: "sodium".into(),
            };
            InFlight::global(cx).update(cx, |ops, cx| ops.preview([running], cx));
            let update = |name: &str| Op::Update {
                from: "Alpha".into(),
                to: NewModpack::parse(name, "1.21.1", Some(ModLoader::Fabric), false).unwrap(),
            };
            for op in [
                Op::Delete("Alpha".into()),
                update("Renamed"),
                install("Alpha"),
            ] {
                assert!(!InFlight::start(op, cx));
                assert_eq!(snackbar::text(cx), Some(t("errorBusy")));
            }
            assert!(!Op::Delete("Beta".into()).blocked(cx));
            assert!(!update("Alpha").blocked(cx));
        });
    }

    #[gpui::test]
    fn nothing_goes_into_a_modpack_being_replaced(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        cx.update(|_, cx| {
            InFlight::global(cx).update(cx, |ops, cx| ops.preview([install("Alpha")], cx));
            let delete = |modpack: &str| ModOp::Delete {
                modpack: modpack.into(),
                id: "sodium".into(),
            };
            assert!(!InFlight::start(delete("Alpha"), cx));
            assert_eq!(snackbar::text(cx), Some(t("errorBusy")));
            assert!(!delete("Beta").blocked(cx));
        });
    }

    fn install(name: &str) -> Op {
        Op::Install {
            modpack: Box::new(InstalledModpack {
                mod_config_version: "2".into(),
                quadrant_version: String::new(),
                name: name.into(),
                version: "1.21.1".into(),
                mod_loader: ModLoader::Fabric,
                mods: Vec::new(),
            }),
            link: None,
        }
    }

    /// Runs each op against a throwaway Minecraft folder through the same host
    /// calls the page makes, and checks the folder afterwards. Set
    /// `QUADRANT_GPUI_KEEP_OPS_DIR` to an empty folder to keep the result for
    /// inspection.
    #[test]
    fn ops_change_the_modpacks_folder() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::env::var_os("QUADRANT_GPUI_KEEP_OPS_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| temp.path().to_path_buf());
        let mc = root.join("mc");
        let mut options = QuadrantHostOptions::new(root.join("data"), "", "", "");
        options.mc_folder = Some(mc.clone());
        let host = QuadrantHost::new(options).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let run = |op: Op| runtime.block_on(op.perform(host.clone()));
        let names = || -> Vec<String> {
            let mut names: Vec<_> = runtime
                .block_on(host.get_modpacks(false))
                .unwrap()
                .into_iter()
                .map(|modpack| {
                    format!(
                        "{}{}",
                        modpack.name,
                        if modpack.is_applied { "*" } else { "" }
                    )
                })
                .collect();
            names.sort();
            names
        };

        run(Op::Create(NewModpack {
            name: "Alpha".into(),
            version: "1.21.1".into(),
            loader: ModLoader::Fabric,
        }))
        .unwrap();
        let manifest = std::fs::read_to_string(mc.join("modpacks/Alpha/modConfigV2.json")).unwrap();
        assert!(manifest.contains("\"modLoader\": \"Fabric\""), "{manifest}");
        assert!(
            run(Op::Create(NewModpack {
                name: "Alpha".into(),
                version: "1.20.1".into(),
                loader: ModLoader::Forge,
            }))
            .is_err()
        );

        run(Op::Apply("Alpha".into())).unwrap();
        assert_eq!(names(), ["Alpha*"]);
        assert_eq!(
            std::fs::read_link(mc.join("mods")).unwrap(),
            mc.join("modpacks").join("Alpha")
        );

        run(Op::Clear).unwrap();
        assert_eq!(names(), ["Alpha", "free*"]);

        run(Op::Update {
            from: "Alpha".into(),
            to: NewModpack {
                name: "Beta".into(),
                version: "1.20.1".into(),
                loader: ModLoader::Forge,
            },
        })
        .unwrap();
        assert_eq!(names(), ["Beta", "free*"]);
        let manifest = std::fs::read_to_string(mc.join("modpacks/Beta/modConfigV2.json")).unwrap();
        assert!(manifest.contains("\"modLoader\": \"Forge\""), "{manifest}");

        let archive = root.join("Beta.quadrantExport.zip");
        run(Op::Export {
            name: "Beta".into(),
            to: archive.clone(),
        })
        .unwrap();
        assert!(std::fs::metadata(&archive).unwrap().len() > 0);

        run(Op::Delete("Beta".into())).unwrap();
        assert_eq!(names(), ["free*"]);
        assert!(!mc.join("modpacks/Beta").exists());
    }
}
