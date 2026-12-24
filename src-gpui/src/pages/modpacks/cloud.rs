//! Quadrant Sync and Quadrant Share on the Apply page, after the desktop app's
//! `SyncedModpack`, `CloudMembersPanel` and the share code banner. All of it
//! needs a signed-in Quadrant ID.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div,
};
use gpui_component::{
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use quadrant_core::{
    account::{id::AccountInfo, quadrant_sync::SyncedModpack},
    events::HostEvent,
    models::{InstalledModpack, LocalModpack},
};

use super::{ModpacksPage, Op, View, install::Installer, pill, sync_date};
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask},
    events::HostEvents,
    i18n::{describe, t, t_with},
    loadable::{Loadable, Reload},
    ops::{Ended, InFlight, op_button, opener},
    session::Session,
    theme::{self, Tone},
    widgets,
};

/// One of the account's Quadrant Sync packs. Its manifest is read once per
/// listing: the cards draw from it every frame, and a pack's mods JSON is too
/// large to parse that often.
#[derive(Clone)]
pub struct CloudPack {
    pub record: Rc<SyncedModpack>,
    /// The manifest the record describes, under its cloud name, or why it
    /// can't be read.
    pub manifest: Result<Rc<InstalledModpack>, SharedString>,
}

impl From<SyncedModpack> for CloudPack {
    fn from(record: SyncedModpack) -> Self {
        let manifest = record.to_installed(&record.name);
        Self {
            record: Rc::new(record),
            manifest: manifest.map(Rc::new).map_err(describe),
        }
    }
}

impl std::borrow::Borrow<SyncedModpack> for CloudPack {
    fn borrow(&self) -> &SyncedModpack {
        &self.record
    }
}

/// The Quadrant Sync packs of the signed-in account. Without an account that
/// has Quadrant Sync there are none, and every Sync control is hidden rather
/// than disabled.
pub struct CloudList {
    session: Entity<Session>,
    synced: Option<Synced>,
}

/// What an account keeps in Quadrant Sync.
struct Synced {
    account: AccountInfo,
    packs: Vec<CloudPack>,
    /// Why the last listing failed. The packs an earlier one found stay.
    failed: Option<SharedString>,
    listing: Reload,
}

impl CloudList {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe(&session, |this, _, cx| this.load(cx)).detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            if matches!(event, HostEvent::SyncedModpacksChanged { .. }) {
                this.load(cx);
            }
        })
        .detach();
        let ops = InFlight::global(cx);
        cx.subscribe(&ops, |this, _, _: &Ended<Op>, cx| this.load(cx))
            .detach();
        let mut list = Self {
            session,
            synced: None,
        };
        list.load(cx);
        list
    }

    pub fn account(&self) -> Option<&AccountInfo> {
        self.synced.as_ref().map(|synced| &synced.account)
    }

    pub fn packs(&self) -> &[CloudPack] {
        self.synced.as_ref().map_or(&[], |synced| &synced.packs)
    }

    /// Why packs may be missing or out of date.
    pub fn failed(&self) -> Option<&SharedString> {
        self.synced.as_ref()?.failed.as_ref()
    }

    /// Reads the account's packs, or forgets them once it is signed out.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let account = match self.session.read(cx).account() {
            Loadable::Ready(account) => account
                .as_ref()
                .filter(|account| has_sync(account))
                .cloned(),
            // The answer to a check comes back here, and until then the
            // packs stay.
            Loadable::Idle | Loadable::Loading => return,
            // Offline, for example, which signs nobody out.
            Loadable::Failed(_) => self.account().cloned(),
        };
        cx.notify();
        let Some(account) = account else {
            self.synced = None;
            return;
        };
        let known = self.synced.take();
        let known = known.filter(|synced| synced.account.id == account.id);
        let synced = self.synced.insert(match known {
            Some(synced) => Synced { account, ..synced },
            None => Synced {
                account,
                packs: Vec::new(),
                failed: None,
                listing: Reload::default(),
            },
        });
        let task = Backend::global(cx).run(cx, |host| async move {
            host.account().get_synced_modpacks(true, None).await
        });
        synced.listing.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.show(result, cx);
                if let Some(synced) = &mut this.synced
                    && synced.listing.landed()
                {
                    this.load(cx);
                }
            });
        }));
    }

    /// Reads the packs again as the page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        if self
            .synced
            .as_mut()
            .is_none_or(|synced| synced.listing.ask())
        {
            self.load(cx);
        }
    }

    fn show(&mut self, found: anyhow::Result<Vec<SyncedModpack>>, cx: &mut Context<Self>) {
        let Some(synced) = &mut self.synced else {
            return;
        };
        synced.failed = None;
        match found {
            Ok(records) => synced.packs = records.into_iter().map(CloudPack::from).collect(),
            Err(error) => {
                let error = describe(error);
                synced.failed = Some(t_with("syncRefreshFailed", &[("error", &error)]));
            }
        }
        cx.notify();
    }

    /// Shows `records` as the account's packs. The answer to a request
    /// already made is dropped.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn preview(&mut self, records: Vec<SyncedModpack>, cx: &mut Context<Self>) {
        if let Some(synced) = &mut self.synced {
            synced.listing = Reload::default();
        }
        self.show(Ok(records), cx);
    }
}

/// Whether `account` may use Quadrant Sync.
fn has_sync(account: &AccountInfo) -> bool {
    account.quadrant_sync_limit != 0
}

/// Why a cloud pack can't be installed or shared, when its mod list can't be
/// read.
pub(super) fn unreadable_notice(pack: &CloudPack) -> Option<impl IntoElement + use<>> {
    let error = pack.manifest.as_ref().err()?.clone();
    Some(
        div()
            .my_2()
            .debug_selector(|| "cloud-unreadable".into())
            .child(widgets::warning_box(error)),
    )
}

/// Whether `account` may kick `username`: admins may kick anyone but
/// themselves.
pub fn can_kick(synced: &SyncedModpack, account: &AccountInfo, username: &str) -> bool {
    username != account.login
        && synced
            .owners
            .iter()
            .any(|owner| owner.username == account.login && owner.admin)
}

impl ModpacksPage {
    /// A Quadrant Sync pack that isn't installed here.
    pub(super) fn render_cloud_card(
        &self,
        index: usize,
        pack: &CloudPack,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let synced = &pack.record;
        let mut facts = vec![
            synced.minecraft_version.clone(),
            synced.mod_loader.to_string(),
        ];
        if let Ok(modpack) = &pack.manifest {
            let count = modpack.mods.len().to_string();
            facts.push(t_with("modCount", &[("amount", &count)]).to_string());
        }
        let date = sync_date(synced.synced_at());
        facts.push(t_with("cloudSyncDate", &[("date", &date)]).to_string());
        let actions = pack
            .manifest
            .as_ref()
            .ok()
            .map(|modpack| self.render_cloud_actions(index, synced, modpack, cx));
        v_flex()
            .mx_5()
            .p_4()
            .rounded(theme::radius_card())
            .bg(theme::palette().page)
            .child(
                h_flex()
                    .flex_wrap()
                    .gap_3()
                    .items_center()
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(synced.name.clone()),
                    )
                    .child(widgets::badge(
                        t("badgeCloud"),
                        Some(MdIcon::Cloud),
                        theme::palette().cloud_badge_fill,
                        theme::palette().cloud_badge_text,
                    ))
                    .child(widgets::synced_badge(t("badgeSynced"))),
            )
            .child(
                div()
                    .text_color(theme::palette().text_muted)
                    .child(facts.join(" | ")),
            )
            .children(unreadable_notice(pack))
            .children(actions)
            .child(self.render_sync_panel(pack, None, cx))
    }

    /// What can be done with a cloud pack whose mods could be read.
    fn render_cloud_actions(
        &self,
        index: usize,
        synced: &SyncedModpack,
        modpack: &Rc<InstalledModpack>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let link = synced.link();
        let download = Installer::button(
            &self.installer,
            ("cloud-download", index),
            t("download"),
            modpack.clone(),
            &synced.name,
            Some(link.clone()),
            cx,
        )
        .debug_selector(|| "cloud-download".into());
        let share = {
            let button = widgets::pill_button(
                ("cloud-share", index),
                Tone::Primary,
                t("share"),
                Some(MdIcon::Share),
                cx,
            )
            .debug_selector(|| "cloud-share".into());
            // The op holds every mod, so it is only made by the press.
            let shared = modpack.clone();
            opener(
                button,
                |op| matches!(op, Op::ShareRaw(running) if running.name == modpack.name),
                move |_: &mut Self, _, cx| {
                    InFlight::start(Op::ShareRaw(Box::new((*shared).clone())), cx);
                },
                cx,
            )
        };
        let details = {
            let modpack = modpack.clone();
            widgets::pill_button(
                ("cloud-details", index),
                Tone::Neutral,
                t("details"),
                Some(MdIcon::Info),
                cx,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.show(
                    View::Shared(Box::new(super::details::SharedPack::new(
                        (*modpack).clone(),
                        Some(link.clone()),
                    ))),
                    cx,
                )
            }))
        };
        h_flex()
            .my_2()
            .flex_wrap()
            .gap_4()
            .child(download)
            .child(share)
            .child(details)
    }

    /// Opens or closes the Quadrant Sync panel of the pack with `modpack_id`.
    pub fn toggle_panel(&mut self, modpack_id: &str, cx: &mut Context<Self>) {
        match self.open_panels.iter().position(|id| id == modpack_id) {
            Some(index) => {
                self.open_panels.remove(index);
            }
            None => self.open_panels.push(modpack_id.to_string()),
        }
        cx.notify();
    }

    /// The folding Quadrant Sync panel of a card: members, kicking, inviting,
    /// deleting the cloud copy, and for an installed pack a force pull.
    pub(super) fn render_sync_panel(
        &self,
        pack: &CloudPack,
        local_name: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let account = self.cloud.read(cx).account().cloned();
        let synced = &pack.record;
        let id = synced.modpack_id.clone();
        let open = self.open_panels.contains(&id);
        let element_id = |what: &str| gpui::ElementId::Name(format!("{what}:{id}").into());
        let header = h_flex()
            .id(element_id("sync-panel"))
            .h_12()
            .p_2()
            .items_center()
            .cursor_pointer()
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| this.toggle_panel(&id, cx)
            }))
            .child(
                div()
                    .ml_2()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::BOLD)
                    .child(t("cloudMembers")),
            )
            .child(widgets::fold_arrow(open).size_6());
        let body = open.then(|| {
            let members = synced.owners.iter().map(|owner| {
                let label: SharedString = if owner.admin {
                    t_with("owner", &[("username", &owner.username)])
                } else {
                    owner.username.clone().into()
                };
                let kick = account
                    .as_ref()
                    .is_some_and(|account| can_kick(synced, account, &owner.username))
                    .then(|| {
                        let button = widgets::pill_button(
                            element_id(&format!("kick-{}", owner.username)),
                            Tone::Kick,
                            t("kick"),
                            None,
                            cx,
                        )
                        .mr_4()
                        .debug_selector(|| format!("kick-{}", owner.username));
                        let op = Op::Kick {
                            modpack_id: id.clone(),
                            username: owner.username.clone(),
                        };
                        let (username, name) = (owner.username.clone(), synced.name.clone());
                        let ask = move |_: &mut Self,
                                        op: Op,
                                        window: &mut Window,
                                        cx: &mut Context<_>| {
                            op.confirm(
                                t_with("confirmKickMember", &[("username", &username)]),
                                t_with(
                                    "confirmKickMemberText",
                                    &[("username", &username), ("name", &name)],
                                ),
                                t("kick"),
                                window,
                                cx,
                            )
                        };
                        op_button(button, op, ask, cx)
                    });
                h_flex()
                    .my_3()
                    .min_h(gpui::rems(3.5))
                    .p_2()
                    .items_center()
                    .rounded_full()
                    .bg(theme::palette().surface)
                    .font_weight(FontWeight::BOLD)
                    .child(div().flex_1().min_w_0().px_4().child(label))
                    .children(kick)
                    .into_any_element()
            });
            let members: Vec<_> = members.collect();
            let force_pull = local_name
                .zip(pack.manifest.as_ref().ok())
                .map(|(name, modpack)| {
                    Installer::button(
                        &self.installer,
                        element_id("force-pull"),
                        t("forcePull"),
                        modpack.clone(),
                        name,
                        Some(synced.link()),
                        cx,
                    )
                    .flex_1()
                    .debug_selector(|| "force-pull".into())
                });
            let delete = {
                let button = widgets::pill_button(
                    element_id("delete-synced"),
                    Tone::Destructive,
                    t("delete"),
                    Some(MdIcon::Delete),
                    cx,
                )
                .flex_1()
                .debug_selector(|| "delete-synced".into());
                let title = t_with("confirmDeleteSyncedModpack", &[("name", &synced.name)]);
                let ask = move |_: &mut Self, op: Op, window: &mut Window, cx: &mut Context<_>| {
                    let text = t("confirmDeleteSyncedModpackText");
                    op.confirm(title.clone(), text, t("delete"), window, cx)
                };
                op_button(button, Op::DeleteSynced(id.clone()), ask, cx)
            };
            let invite = {
                let button = widgets::pill_button(
                    element_id("invite"),
                    Tone::Positive,
                    t("invite"),
                    Some(MdIcon::PersonAdd),
                    cx,
                )
                .flex_1();
                let pack = id.clone();
                opener(
                    button,
                    |op| matches!(op, Op::Invite { modpack_id, .. } if *modpack_id == id),
                    move |this: &mut Self, window, cx| {
                        this.open_invite_dialog(pack.clone(), window, cx)
                    },
                    cx,
                )
            };
            v_flex().p_4().children(members).child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .gap_2()
                    .children(force_pull)
                    .child(delete)
                    .child(invite),
            )
        });
        v_flex()
            .w_full()
            .rounded(theme::radius_card())
            .bg(theme::palette().control)
            .child(header)
            .children(body)
            .into_any_element()
    }

    /// Asks who to invite to a Quadrant Sync pack, and whether as an admin.
    pub fn open_invite_dialog(
        &mut self,
        modpack_id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let username = cx.new(|cx| InputState::new(window, cx).placeholder(t("username")));
        let admin: Entity<bool> = cx.new(|_| false);
        let body = {
            let (username, admin) = (username.clone(), admin.clone());
            move |_: &mut Window, cx: &mut App| {
                let is_admin = *admin.read(cx);
                let admin = admin.clone();
                v_flex()
                    .gap_4()
                    .child(pill(Input::new(&username).appearance(false)))
                    .child(
                        h_flex()
                            .items_center()
                            .child(widgets::setting_switch("invite-admin", is_admin).on_click(
                                move |_, window, cx| {
                                    admin.update(cx, |admin, _| *admin = !*admin);
                                    window.refresh();
                                },
                            ))
                            .child(
                                div()
                                    .mx_2()
                                    .font_weight(FontWeight::BLACK)
                                    .child(t("admin")),
                            ),
                    )
            }
        };
        Ask::new(t("invite"), t("invite")).open(
            body,
            move |_, cx| {
                let op = Op::Invite {
                    modpack_id,
                    username: username.read(cx).value().trim().to_string(),
                    admin: *admin.read(cx),
                };
                InFlight::start(op, cx);
            },
            window,
            cx,
        );
    }

    /// The desktop app's question when the cloud copy is newer than this one.
    pub fn confirm_sync_anyway(
        &mut self,
        modpack: Arc<LocalModpack>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = t_with("cloudSyncNewerQuestionText", &[("name", &modpack.name)]);
        Ask::new(t("cloudSyncNewerQuestion"), t("syncAnyway")).open(
            dialog::text(text),
            move |_, cx| {
                let op = Op::Sync {
                    modpack,
                    overwrite: true,
                };
                InFlight::start(op, cx);
            },
            window,
            cx,
        );
    }

    /// The banner a Quadrant Share code in the search box brings up.
    pub(super) fn render_share_banner(
        &self,
        code: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let resolving = InFlight::global(cx)
            .read(cx)
            .any(|op| matches!(op, Op::ResolveShare(_)));
        let label = if resolving {
            t("loadingMore")
        } else {
            t("download")
        };
        let tone = if resolving {
            Tone::Control
        } else {
            Tone::Positive
        };
        let button = widgets::pill_button("share-download", tone, label, None, cx)
            .w_full()
            .mt_4()
            .on_click(cx.listener({
                let code = code.clone();
                move |this, _, _, cx| this.import_share(code.clone(), cx)
            }));
        v_flex()
            .mx_8()
            .mb_2()
            .p_4()
            .items_center()
            .rounded(theme::radius_card())
            .bg(theme::palette().surface)
            .font_weight(FontWeight::BOLD)
            .child(t_with("shareCodeDetected", &[("code", &code)]))
            .child(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::modpacks::{install, review::Review};
    use gpui_component::WindowExt as _;
    use quadrant_core::{
        account::quadrant_sync::ModpackOwner,
        models::{InstalledMod, ModLoader, ModSource, SyncInfo},
    };

    fn local(name: &str, id: Option<&str>) -> Arc<LocalModpack> {
        Arc::new(LocalModpack {
            name: name.into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
            unknown_mods: false,
            is_applied: false,
            last_synced: 0,
            modpack_id: id.map(Into::into),
            manifest_error: None,
        })
    }

    fn cloud(name: &str, id: &str, last_synced: i64) -> SyncedModpack {
        SyncedModpack {
            name: name.into(),
            minecraft_version: "1.20.1".into(),
            mod_loader: ModLoader::Forge,
            mods:
                r#"[{"id":"jei","source":"ModSource.modRinth","downloadUrl":"https://x/jei.jar"}]"#
                    .into(),
            owners: vec![
                ModpackOwner {
                    username: "alex".into(),
                    admin: true,
                },
                ModpackOwner {
                    username: "sam".into(),
                    admin: false,
                },
            ],
            last_synced,
            modpack_id: id.into(),
        }
    }

    #[test]
    fn a_cloud_packs_manifest_has_its_cloud_name() {
        let pack = CloudPack::from(cloud("Two", "two", 2));
        let manifest = pack.manifest.unwrap();
        assert_eq!(manifest.name, "Two");
        assert_eq!(manifest.mods.len(), 1);
    }

    #[test]
    fn only_admins_kick_and_never_themselves() {
        let pack = cloud("Cloud", "one", 1);
        let account = |login: &str| AccountInfo {
            id: String::new(),
            name: String::new(),
            email: String::new(),
            quadrant_sync_limit: 1,
            quadrant_share_limit: 1,
            login: login.into(),
            notifications: Vec::new(),
            can_upload_mods: false,
        };
        assert!(can_kick(&pack, &account("alex"), "sam"));
        assert!(!can_kick(&pack, &account("alex"), "alex"));
        assert!(!can_kick(&pack, &account("sam"), "alex"));
    }

    /// Presses Download on a pack `name` with `mods`, which is the cloud
    /// pack `sync` or a share, with a local "Pack" that tracks `mine.jar`
    /// and is linked to the cloud pack `linked`.
    fn press_download(
        name: &str,
        mods: Vec<InstalledMod>,
        linked: Option<&str>,
        sync: Option<&str>,
        dir: &std::path::Path,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<ModpacksPage>, gpui::VisualTestContext) {
        let folder = dir.join("mc/modpacks/Pack");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("mine.jar"), b"mine").unwrap();
        let shared = |name: &str, mods| InstalledModpack {
            mod_config_version: "2".into(),
            quadrant_version: String::new(),
            name: name.into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::Fabric,
            mods,
        };
        let mine = InstalledMod {
            // An unnamed mod is looked up at its provider.
            name: "Mine".into(),
            ..InstalledMod::minimal(
                "mine".into(),
                ModSource::Modrinth,
                "https://cdn.modrinth.com/data/mine/versions/1/mine.jar".into(),
            )
        };
        let manifest = serde_json::to_string(&shared("Pack", vec![mine])).unwrap();
        std::fs::write(folder.join("modConfigV2.json"), manifest).unwrap();
        if let Some(id) = linked {
            let sync = SyncInfo {
                last_synced: 1,
                modpack_id: Some(id.into()),
            };
            let sync = serde_json::to_string(&sync).unwrap();
            std::fs::write(folder.join("quadrantSync.json"), sync).unwrap();
        }
        let (page, mut cx) = crate::test_app::open(dir, cx, ModpacksPage::new);
        let modpack = shared(name, mods);
        let link = sync.map(|id| cloud(name, id, 1).link());
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                page.installer.update(cx, |installer, cx| {
                    installer.install(Rc::new(modpack), name.into(), link, window, cx)
                })
            })
        });
        (page, cx)
    }

    fn running_in(cx: &mut App) -> Vec<String> {
        let ops = InFlight::<Op>::global(cx);
        ops.read(cx).iter().map(|op| format!("{op:?}")).collect()
    }

    fn running(cx: &mut gpui::VisualTestContext) -> Vec<String> {
        cx.update(|_, cx| running_in(cx))
    }

    fn asks(cx: &mut gpui::VisualTestContext) -> bool {
        cx.update(|window, cx| window.has_active_dialog(cx))
    }

    #[gpui::test]
    fn a_share_never_replaces_a_local_pack_unasked(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mine = dir.path().join("mc/modpacks/Pack/mine.jar");
        let (_, mut cx) = press_download("Pack", Vec::new(), None, None, dir.path(), cx);
        crate::test_app::wait_for(&mut cx, "an answer", |cx| asks(cx) || !mine.exists());
        assert!(mine.exists(), "the local pack lost its mod unasked");
        assert!(running(&mut cx).is_empty());
    }

    #[gpui::test]
    fn a_pack_with_a_free_name_installs_at_once(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = press_download("Other", Vec::new(), None, None, dir.path(), cx);
        let installed = dir.path().join("mc/modpacks/Other/modConfigV2.json");
        crate::test_app::wait_for(&mut cx, "the install", |_| installed.exists());
        assert!(!asks(&mut cx));
    }

    #[gpui::test]
    fn the_accounts_own_cloud_copy_installs_at_once(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = press_download(
            "Pack",
            Vec::new(),
            Some("cloud"),
            Some("cloud"),
            dir.path(),
            cx,
        );
        let mine = dir.path().join("mc/modpacks/Pack/mine.jar");
        crate::test_app::wait_for(&mut cx, "the install", |_| !mine.exists());
        assert!(!asks(&mut cx));
    }

    /// An open page that shows the local modpack "Pack", with the cloud pack
    /// `synced` beside it when there is one.
    fn open_list(
        synced: Option<SyncedModpack>,
        dir: &std::path::Path,
        cx: &mut gpui::TestAppContext,
    ) -> (Entity<ModpacksPage>, gpui::VisualTestContext) {
        let folder = dir.join("mc/modpacks/Pack");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join("modConfigV2.json"),
            r#"{"modConfigVersion":"2","name":"Pack","version":"1.21.1","modLoader":"Fabric","mods":[]}"#,
        )
        .unwrap();
        let (page, mut cx) = crate::test_app::open(dir, cx, ModpacksPage::new);
        cx.simulate_resize(gpui::size(gpui::px(1082.), gpui::px(900.)));
        crate::test_app::wait_for(&mut cx, "the list", |cx| {
            cx.debug_bounds("delete-0").is_some()
        });
        if let Some(synced) = synced {
            cx.update(|_, cx| {
                let account = AccountInfo {
                    id: String::new(),
                    name: String::new(),
                    email: String::new(),
                    quadrant_sync_limit: 1,
                    quadrant_share_limit: 1,
                    login: "alex".into(),
                    notifications: Vec::new(),
                    can_upload_mods: false,
                };
                Session::global(cx)
                    .update(cx, |session, cx| session.preview_signed_in(account, cx));
            });
            cx.run_until_parked();
            page.update(&mut cx, |page, cx| {
                page.toggle_panel(&synced.modpack_id, cx);
                page.cloud
                    .update(cx, |cloud, cx| cloud.preview(vec![synced], cx));
            });
            cx.run_until_parked();
        }
        (page, cx)
    }

    fn press(button: &'static str, cx: &mut gpui::VisualTestContext) {
        let at = cx.debug_bounds(button).expect(button).center();
        cx.simulate_click(at, Default::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn deleting_a_modpack_asks_first(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let pack = dir.path().join("mc/modpacks/Pack");
        let (_, mut cx) = open_list(None, dir.path(), cx);
        press("delete-0", &mut cx);
        assert!(asks(&mut cx));
        assert!(running(&mut cx).is_empty());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!asks(&mut cx));
        assert!(running(&mut cx).is_empty());
        assert!(pack.exists());

        press("delete-0", &mut cx);
        press("confirm", &mut cx);
        crate::test_app::wait_for(&mut cx, "the deletion", |_| !pack.exists());
    }

    #[gpui::test]
    fn deleting_a_synced_pack_and_kicking_a_member_ask_first(cx: &mut gpui::TestAppContext) {
        for (button, op) in [
            ("delete-synced", "DeleteSynced(\"one\")"),
            (
                "kick-sam",
                "Kick { modpack_id: \"one\", username: \"sam\" }",
            ),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (_, mut cx) = open_list(Some(cloud("Pack", "one", 1)), dir.path(), cx);
            press(button, &mut cx);
            assert!(asks(&mut cx), "{button}");
            assert!(running(&mut cx).is_empty());
            // Pressed without parking, so the op is still running.
            let at = cx.debug_bounds("confirm").unwrap().center();
            cx.update(|window, cx| {
                for event in [
                    gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                        position: at,
                        button: gpui::MouseButton::Left,
                        modifiers: Default::default(),
                        click_count: 1,
                        first_mouse: false,
                    }),
                    gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                        position: at,
                        button: gpui::MouseButton::Left,
                        modifiers: Default::default(),
                        click_count: 1,
                    }),
                ] {
                    window.dispatch_event(event, cx);
                }
                assert_eq!(running_in(cx), [op]);
            });
        }
    }

    #[gpui::test]
    fn a_cloud_pack_that_cant_be_read_says_so_and_isnt_offered(cx: &mut gpui::TestAppContext) {
        let unreadable = |name: &str| SyncedModpack {
            mods: r#"[
                {"id":"jei","source":"ModSource.modRinth","downloadUrl":"https://x/jei.jar"},
                {"id":"new","source":"ModSource.future","downloadUrl":"https://x/new.jar"}
            ]"#
            .into(),
            ..cloud(name, "one", 1)
        };
        for (synced, offered) in [
            (cloud("Pack", "one", 1), vec!["force-pull"]),
            (
                cloud("Elsewhere", "one", 1),
                vec!["cloud-download", "cloud-share"],
            ),
            (unreadable("Pack"), vec![]),
            (unreadable("Elsewhere"), vec![]),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let name = synced.name.clone();
            let (_, mut cx) = open_list(Some(synced), dir.path(), cx);
            let mut shown = |button| cx.debug_bounds(button).is_some();
            let buttons = ["force-pull", "cloud-download", "cloud-share"];
            let shown_buttons: Vec<_> = buttons.into_iter().filter(|each| shown(each)).collect();
            assert_eq!(shown_buttons, offered, "{name}");
            assert_eq!(shown("cloud-unreadable"), offered.is_empty(), "{name}");
            // Its members can still delete it.
            assert!(shown("delete-synced"), "{name}");
        }
    }

    #[gpui::test]
    fn a_failed_listing_keeps_the_cloud_packs_and_says_so(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
        assert!(cx.debug_bounds("sync-failed").is_none());
        // The test account has no token, so the host refuses the listing.
        let list = page.read_with(&cx, |page, _| page.cloud.clone());
        list.update(&mut cx, |list, cx| list.load(cx));
        crate::test_app::wait_for(&mut cx, "the notice", |cx| {
            cx.debug_bounds("sync-failed").is_some()
        });
        assert!(cx.debug_bounds("cloud-download").is_some());

        list.update(&mut cx, |list, cx| list.preview(Vec::new(), cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("cloud-download").is_none());
        assert!(cx.debug_bounds("sync-failed").is_none());
    }

    #[gpui::test]
    fn an_account_that_cant_be_read_keeps_its_cloud_packs(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
        let session = cx.update(|_, cx| Session::global(cx));
        session.update(&mut cx, |session, cx| session.preview_failed(cx));
        crate::test_app::wait_for(&mut cx, "the notice", |cx| {
            cx.debug_bounds("sync-failed").is_some()
        });
        assert!(cx.debug_bounds("cloud-download").is_some());
        assert!(cx.debug_bounds("delete-synced").is_some(), "its panel");

        // The test account has no token, so a check finds nobody signed in.
        session.update(&mut cx, |session, cx| session.refresh(cx));
        crate::test_app::wait_for(&mut cx, "the sign-out", |cx| {
            cx.debug_bounds("cloud-download").is_none()
        });
        assert!(cx.debug_bounds("sync-failed").is_none());
    }

    #[gpui::test]
    fn pressing_download_twice_asks_once(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = press_download("Pack", Vec::new(), None, None, dir.path(), cx);
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                let modpack = InstalledModpack {
                    mod_config_version: "2".into(),
                    quadrant_version: String::new(),
                    name: "Pack".into(),
                    version: "1.21.1".into(),
                    mod_loader: ModLoader::Fabric,
                    mods: Vec::new(),
                };
                page.installer.update(cx, |installer, cx| {
                    installer.install(Rc::new(modpack), "Pack".into(), None, window, cx)
                });
            })
        });
        crate::test_app::wait_for(&mut cx, "the question", asks);
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!asks(&mut cx), "a second question was behind the first");
    }

    fn press_replace(cx: &mut gpui::VisualTestContext) {
        crate::test_app::wait_for(cx, "the question", asks);
        let button = cx.debug_bounds("confirm").unwrap().center();
        cx.simulate_click(button, Default::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_confirmed_replacement_installs(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mine = dir.path().join("mc/modpacks/Pack/mine.jar");
        let (_, mut cx) = press_download("Pack", Vec::new(), None, None, dir.path(), cx);
        press_replace(&mut cx);
        crate::test_app::wait_for(&mut cx, "the install", |_| !mine.exists());
        assert!(!asks(&mut cx));
    }

    #[gpui::test]
    fn a_confirmed_replacement_still_asks_about_its_mods(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let linked = InstalledMod::minimal(
            "x".into(),
            ModSource::Online,
            "https://example.com/x.jar".into(),
        );
        let (_, mut cx) = press_download("Pack", vec![linked], None, None, dir.path(), cx);
        press_replace(&mut cx);
        assert!(asks(&mut cx), "the review didn't open");
        assert!(running(&mut cx).is_empty());
    }

    #[gpui::test]
    fn leaving_the_view_drops_the_question(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = press_download("Pack", Vec::new(), None, None, dir.path(), cx);
        page.update(&mut cx, |page, cx| page.show(View::List, cx));
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!asks(&mut cx));
    }

    #[gpui::test]
    fn leaving_the_view_keeps_an_install_without_questions(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = press_download("Other", Vec::new(), None, None, dir.path(), cx);
        page.update(&mut cx, |page, cx| page.hidden(cx));
        let installed = dir.path().join("mc/modpacks/Other/modConfigV2.json");
        crate::test_app::wait_for(&mut cx, "the install", |_| installed.exists());
    }

    #[gpui::test]
    fn pressing_again_during_an_install_asks_nothing(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = press_download("Other", Vec::new(), None, None, dir.path(), cx);
        // The running install has made its folder already.
        std::fs::create_dir_all(dir.path().join("mc/modpacks/Other")).unwrap();
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                let modpack = InstalledModpack {
                    mod_config_version: "2".into(),
                    quadrant_version: String::new(),
                    name: "Other".into(),
                    version: "1.21.1".into(),
                    mod_loader: ModLoader::Fabric,
                    mods: Vec::new(),
                };
                let op = Op::Install {
                    modpack: Box::new(modpack.clone()),
                    link: None,
                };
                InFlight::global(cx).update(cx, |ops, cx| ops.preview([op], cx));
                page.installer.update(cx, |installer, cx| {
                    installer.install(Rc::new(modpack), "Other".into(), None, window, cx)
                });
            })
        });
        for _ in 0..20 {
            cx.run_until_parked();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!asks(&mut cx));
    }

    type OpenDialog = fn(&mut ModpacksPage, &mut Window, &mut Context<ModpacksPage>);

    /// Types `keys` into the dialog `open` shows, presses Enter, and returns
    /// what then runs.
    fn enter_runs(open: OpenDialog, keys: &str, cx: &mut gpui::TestAppContext) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open_list(None, dir.path(), cx);
        cx.update(|window, cx| {
            window.activate_window();
            page.update(cx, |page, cx| {
                // Loaded, the version is a dropdown that takes the first Enter;
                // whether it loads in time depends on the network.
                page.editor.update(cx, |editor, _| editor.forget_versions());
                open(page, window, cx)
            });
        });
        cx.run_until_parked();
        assert!(asks(&mut cx));
        for key in keys.split_whitespace() {
            if key == "tab" {
                cx.simulate_keystrokes(key);
            } else {
                cx.simulate_input(key);
            }
            cx.run_until_parked();
        }
        // Pressed without parking, so the op is still running.
        cx.update(|window, cx| {
            let keystroke = gpui::Keystroke::parse("enter").unwrap();
            window.dispatch_event(
                gpui::PlatformInput::KeyDown(gpui::KeyDownEvent {
                    keystroke: keystroke.clone(),
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            window.dispatch_event(
                gpui::PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }),
                cx,
            );
            window.draw(cx).clear(cx);
        });
        let running = running(&mut cx);
        if running
            .first()
            .is_none_or(|op| !op.starts_with("Update {") && !op.starts_with("Create("))
        {
            assert!(!asks(&mut cx), "the dialog stayed open");
        }
        running
    }

    const INSTALL: OpenDialog = |_, window, cx| {
        let op = Op::Delete("the install".into());
        install::confirm(op, "Pack", Review::default(), window, cx)
    };
    const SYNC: OpenDialog =
        |page, window, cx| page.confirm_sync_anyway(local("Pack", Some("one")), window, cx);
    const INVITE: OpenDialog = |page, window, cx| page.open_invite_dialog("one".into(), window, cx);
    const CREATE: OpenDialog = |page, window, cx| {
        page.editor
            .update(cx, |editor, cx| editor.create(window, cx))
    };
    const EDIT: OpenDialog = |page, window, cx| {
        page.editor.update(cx, |editor, cx| {
            editor.edit(local("Pack", None), window, cx)
        })
    };

    #[gpui::test]
    fn enter_answers_a_dialog_like_its_first_button(cx: &mut gpui::TestAppContext) {
        assert_eq!(enter_runs(INSTALL, "", cx), ["Delete(\"the install\")"]);
        let sync = enter_runs(SYNC, "", cx);
        assert!(sync[0].starts_with("Sync {"), "{sync:?}");
        assert!(sync[0].ends_with("overwrite: true }"), "{sync:?}");
        assert_eq!(
            enter_runs(INVITE, "bob", cx),
            ["Invite { modpack_id: \"one\", username: \"bob\", admin: false }"]
        );
        let edit = enter_runs(EDIT, "", cx);
        assert!(edit[0].starts_with("Update { from: \"Pack\""), "{edit:?}");
    }

    #[gpui::test]
    fn enter_on_cancel_only_closes_the_dialog(cx: &mut gpui::TestAppContext) {
        for (name, open, stops) in [
            ("install", INSTALL, 2),
            ("sync", SYNC, 2),
            ("invite", INVITE, 3),
            ("create", CREATE, 4),
            ("edit", EDIT, 5),
        ] {
            let keys = vec!["tab"; stops].join(" ");
            let running = enter_runs(open, &keys, cx);
            assert!(running.is_empty(), "{name}: {running:?}");
        }
    }
}
