//! What the page's buttons do to the modpacks folder, Quadrant Sync and
//! Quadrant Share.

use std::{mem::discriminant, sync::Arc};

use gpui::{App, ClipboardItem, SharedString, Window};
#[cfg(feature = "launcher")]
use quadrant_core::models::PackServer;
use quadrant_core::{
    content::MINECRAFT_LOCATION_ID,
    error::is_cloud_sync_conflict,
    links::share_link,
    models::{CloudLink, InstalledModpack, LocalModpack},
    modpacks::{FREE_MODPACK, export::Extras},
    recently_deleted::DeletedItem,
};
use quadrant_host::{PackCopy, QuadrantHost};

use super::form::NewModpack;
use crate::{
    dialog::{self, Ask},
    i18n::{t, t_with},
    installs::is_added_to,
    local_packs::LocalPacks,
    ops::{self, InFlight},
    pages::{content_words, mod_uploads::FileOp, pack_history, recently_deleted},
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
    /// Stops applying a modpack and puts the mods folder back, for "Stop using".
    Clear,
    /// Renames a modpack or changes its version or loader.
    Update {
        from: String,
        to: NewModpack,
    },
    /// Makes another modpack with the same mods.
    Duplicate {
        of: String,
        copy: PackCopy,
    },
    /// Shares an installed modpack on Quadrant Share, with the address of its
    /// server or without.
    Share {
        name: String,
        with_server: bool,
    },
    /// Says which server a modpack is for, or that it is for none.
    #[cfg(feature = "launcher")]
    SetServer {
        modpack: String,
        server: Option<PackServer>,
    },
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
    /// What can be put back.
    Deleted(DeletedItem),
    /// The cloud has a newer copy of the modpack, which only an `overwrite`
    /// replaces.
    OlderThanCloud,
}

/// Whether its mods are changed after a crash.
#[cfg(feature = "launcher")]
fn is_repaired(modpack: &str, cx: &App) -> bool {
    crate::game_crash::is_repairing(modpack, cx)
}

#[cfg(not(feature = "launcher"))]
fn is_repaired(_: &str, _: &App) -> bool {
    false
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
        is_added_to(name, cx)
            || InFlight::<FileOp>::is_any(cx, |op| op.modpack == *name)
            || is_repaired(name, cx)
            || pack_history::is_going_back(name, cx)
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
            Op::Delete(name) => {
                return Ok(Outcome::Deleted(host.move_modpack_to_deleted(&name)?));
            }
            Op::Create(new) => {
                host.create_modpack(new.name, new.version, new.loader)
                    .await?
            }
            Op::Clear => host.clear_applied_modpack().await?,
            Op::Update { from, to } => {
                host.update_modpack(from, Some(to.name), Some(to.version), Some(to.loader))
                    .await?
            }
            Op::Duplicate { of, copy } => host.duplicate_modpack(&of, copy).await?,
            Op::Share { name, with_server } => {
                let extras = Extras {
                    off: false,
                    server: with_server,
                };
                let shared = host.share_modpack_with(&name, extras).await?;
                return Ok(Outcome::Copy(share_link(shared.code)));
            }
            Op::ShareRaw(modpack) => {
                let shared = host.share_modpack_raw(*modpack).await?;
                return Ok(Outcome::Copy(share_link(shared.code)));
            }
            #[cfg(feature = "launcher")]
            Op::SetServer { modpack, server } => {
                host.set_modpack_server(&modpack, server).await?;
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
        if let Op::Install { .. } = self {
            taskbar::clear(cx, Job::ModpackDownload);
        }
        if let (Op::Apply(name), Ok(_)) = (self, result) {
            content_words::tell_absent(name, MINECRAFT_LOCATION_ID.into(), cx);
        }
        match (self, result) {
            // The Apply page asks what to do.
            (_, Ok(Outcome::OlderThanCloud)) => {}
            (_, Ok(Outcome::Deleted(item))) => {
                let text = t_with("deletedNamed", &[("name", &item.name)]);
                recently_deleted::offer_undo(text, vec![item.clone()], cx);
            }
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
        // The new name can have been seen before the instances followed it, and
        // then the modpacks tell of nothing new.
        #[cfg(feature = "launcher")]
        if matches!(
            self,
            Op::Update { .. } | Op::Duplicate { .. } | Op::Delete(_)
        ) {
            crate::instances::Instances::changed(cx);
        }
    }
}

/// Whether the modpack `name` is becoming another one, by a download or by
/// going back, which replaces what is put into it meanwhile.
pub fn is_installing(name: &str, cx: &App) -> bool {
    is_downloading(name, cx) || pack_history::is_going_back(name, cx)
}

/// Whether the modpack `name` is about to be gone or to have another name, or
/// its mods are changed after a crash.
pub fn is_moving(name: &str, cx: &App) -> bool {
    InFlight::is_any(
        cx,
        |op| matches!(op, Op::Delete(from) | Op::Update { from, .. } if from == name),
    ) || is_repaired(name, cx)
}

pub(super) fn is_downloading(name: &str, cx: &App) -> bool {
    InFlight::is_any(
        cx,
        |op| matches!(op, Op::Install { modpack, .. } if modpack.name == name),
    )
}

impl Op {
    /// Asks before the op, which can't be undone.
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

    /// What the snackbar says once it worked, if anything. `events.rs`
    /// announces a share, from the host's events, a deletion has a way back, and
    /// clearing says nothing.
    fn done_text(&self) -> Option<(SnackbarKind, SharedString)> {
        let success = |text| Some((SnackbarKind::Success, text));
        match self {
            Op::Apply(_) => success(t("setModpackSuccess")),
            Op::Duplicate { copy, .. } => {
                let text = t_with("instanceCreated", &[("name", &copy.name)]);
                Some((SnackbarKind::Saved, text))
            }
            Op::Create(new) | Op::Update { to: new, .. } => {
                Some((SnackbarKind::Saved, new.summary()))
            }
            #[cfg(feature = "launcher")]
            Op::SetServer { server, .. } => {
                let text = match server {
                    Some(server) => t_with("packServerSaved", &[("name", server.name())]),
                    None => t("packServerRemoved"),
                };
                Some((SnackbarKind::Saved, text))
            }
            Op::Sync { .. } => success(t("modpackUpdated")),
            Op::Install { .. } => success(t("downloadSuccess")),
            Op::Invite { .. } => success(t("invite")),
            Op::DeleteSynced(_) => success(t("delete")),
            Op::Clear
            | Op::Delete(_)
            | Op::Share { .. }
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
            Op::Delete(name) | Op::Share { name, .. } => vec![Lane::Modpack(name)],
            #[cfg(feature = "launcher")]
            Op::SetServer { modpack, .. } => vec![Lane::Modpack(modpack)],
            Op::Duplicate { of, copy } => vec![Lane::Modpack(of), Lane::Modpack(&copy.name)],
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
    use crate::installs::ModOp;
    use crate::ops::Op as _;
    use quadrant_core::models::{ModLoader, ModSource, ModType};
    use quadrant_host::QuadrantHostOptions;

    #[test]
    fn ops_wait_only_for_ops_on_the_same_thing() {
        let share = |name: &str| Op::Share {
            name: name.into(),
            with_server: false,
        };
        assert!(!share("Alpha").waits_for(&Op::Delete("Beta".into())));
        assert!(share("Alpha").waits_for(&Op::Delete("Alpha".into())));
        // Applying swaps the mods folder, whichever pack it applies.
        assert!(Op::Apply("Alpha".into()).waits_for(&Op::Apply("Beta".into())));
        assert!(Op::Clear.waits_for(&Op::Apply("Beta".into())));
        assert!(!Op::Apply("Alpha".into()).waits_for(&share("Beta")));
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
        assert_eq!(Op::Clear.done_text(), None);
    }

    #[gpui::test]
    fn a_modpack_stays_while_a_mod_goes_into_it(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = crate::test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        cx.update(|_, cx| {
            let running = register("Alpha");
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
            assert!(!InFlight::start(register("Alpha"), cx));
            assert_eq!(snackbar::text(cx), Some(t("errorBusy")));
            assert!(!register("Beta").blocked(cx));
        });
    }

    /// A change to a mod of `modpack`.
    fn register(modpack: &str) -> ModOp {
        ModOp::Register {
            modpack: modpack.into(),
            id: "sodium".into(),
            source: ModSource::Online,
            mod_type: ModType::Mod,
            download_url: String::new(),
        }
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
                server: None,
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
        assert_eq!(names(), ["Alpha"]);
        assert!(!mc.join("mods").is_symlink());

        run(Op::Update {
            from: "Alpha".into(),
            to: NewModpack {
                name: "Beta".into(),
                version: "1.20.1".into(),
                loader: ModLoader::Forge,
            },
        })
        .unwrap();
        assert_eq!(names(), ["Beta"]);
        let manifest = std::fs::read_to_string(mc.join("modpacks/Beta/modConfigV2.json")).unwrap();
        assert!(manifest.contains("\"modLoader\": \"Forge\""), "{manifest}");

        run(Op::Duplicate {
            of: "Beta".into(),
            copy: PackCopy {
                name: "Gamma".into(),
                #[cfg(feature = "launcher")]
                plays: None,
                #[cfg(feature = "launcher")]
                with_worlds: false,
            },
        })
        .unwrap();
        assert_eq!(names(), ["Beta", "Gamma"]);

        let deleted = run(Op::Delete("Beta".into())).unwrap();
        assert!(matches!(deleted, Outcome::Deleted(item) if item.name == "Beta"));
        assert_eq!(names(), ["Gamma"]);
        assert!(!mc.join("modpacks/Beta").exists());
    }

    /// The folders can be read between the rename of a modpack and that of what
    /// belongs to it, and then its end is all there is to hear of.
    #[cfg(feature = "launcher")]
    #[gpui::test]
    fn an_instance_is_in_the_entry_of_its_modpack_after_every_change(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            backend::Backend,
            instances::{Instances, entries::Entry},
            test_app,
        };

        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open_showing(&["launcher"], dir.path(), cx, |_, _| gpui::Empty);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let new = |name: &str| NewModpack {
            name: name.into(),
            version: "1.21.1".into(),
            loader: ModLoader::Fabric,
        };
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let created = Op::Create(new("Alpha")).perform(host.clone());
        runtime.block_on(created).unwrap();
        host.launcher().new_for_modpack("Alpha").unwrap();
        host.launcher()
            .bind_modpack("Alpha", Some("Alpha"))
            .unwrap();
        cx.update(|_, cx| LocalPacks::changed(cx));

        let wait = |cx: &mut gpui::VisualTestContext, pack: Option<&str>, plays: Option<&str>| {
            test_app::wait_for(cx, "the entries", |cx| {
                cx.update(|_, cx| {
                    let instances = Instances::global(cx);
                    match instances.read(cx).entries() {
                        [Entry::Pack(entry)] => {
                            Some(entry.pack.as_str()) == pack && entry.plays.as_deref() == plays
                        }
                        [Entry::Own(id)] => pack.is_none() && Some(id.as_str()) == plays,
                        _ => false,
                    }
                })
            });
        };
        wait(&mut cx, Some("Alpha"), Some("Alpha"));
        let rename = |from: &str, to: &str| Op::Update {
            from: from.into(),
            to: new(to),
        };
        cx.update(|_, cx| InFlight::start(rename("Alpha", "Beta"), cx));
        wait(&mut cx, Some("Beta"), Some("Alpha"));

        let packs = dir.path().join("mc/modpacks");
        std::fs::rename(packs.join("Beta"), packs.join("Gamma")).unwrap();
        cx.update(|_, cx| LocalPacks::changed(cx));
        test_app::wait_for(&mut cx, "the new name", |cx| {
            cx.update(|_, cx| {
                let instances = Instances::global(cx).read(cx);
                instances.is_known() && instances.entries().len() == 2
            })
        });
        host.launcher()
            .bind_modpack("Gamma", Some("Alpha"))
            .unwrap();
        cx.update(|_, cx| rename("Beta", "Gamma").ended(&Ok(Outcome::Done), cx));
        wait(&mut cx, Some("Gamma"), Some("Alpha"));

        cx.update(|_, cx| InFlight::start(Op::Delete("Gamma".into()), cx));
        wait(&mut cx, None, Some("Alpha"));
    }
}
