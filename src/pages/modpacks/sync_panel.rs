//! The folding Quadrant Sync panel in the Details of a pack: its members, whom
//! an admin can kick, inviting, deleting the cloud copy, and for an installed
//! pack a force pull.

use gpui::accesskit::Role;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use quadrant_core::account::quadrant_sync::{ModpackOwner, SyncedModpack};

use super::{
    cloud::{CloudList, CloudPack},
    install::Installer,
    op::Op,
    pill,
};
use crate::{
    assets::MdIcon,
    dialog::Ask,
    i18n::{t, t_with},
    ops::{InFlight, op_button, opener},
    pages::pack_ui,
    theme::{self, Tone},
    widgets,
};

pub struct SyncPanel {
    cloud: Entity<CloudList>,
    installer: Entity<Installer>,
    modpack_id: String,
    /// The name of the pack on this computer, if it is installed.
    local_name: Option<String>,
    open: bool,
}

impl SyncPanel {
    pub fn new(
        cloud: Entity<CloudList>,
        installer: Entity<Installer>,
        modpack_id: String,
        local_name: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Signing out folds it.
        cx.observe(&cloud, |this, _, cx| {
            this.open &= this.pack(cx).is_some();
            cx.notify();
        })
        .detach();
        cx.observe(&installer, |_, _, cx| cx.notify()).detach();
        InFlight::<Op>::follow(cx);
        Self {
            cloud,
            installer,
            modpack_id,
            local_name,
            open: false,
        }
    }

    pub fn is_of(&self, modpack_id: &str, local_name: Option<&str>) -> bool {
        self.modpack_id == modpack_id && self.local_name.as_deref() == local_name
    }

    fn pack<'a>(&self, cx: &'a App) -> Option<&'a CloudPack> {
        let packs = self.cloud.read(cx).packs();
        packs
            .iter()
            .find(|pack| pack.record.modpack_id == self.modpack_id)
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        self.open = !self.open;
        cx.notify();
    }

    fn member(
        &self,
        synced: &SyncedModpack,
        member: &ModpackOwner,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let username = member.username.clone();
        let label = if member.admin {
            t_with("owner", &[("username", &username)])
        } else {
            username.clone().into()
        };
        let kick = self.cloud.read(cx).can_kick(synced, &username).then(|| {
            let button = widgets::pill_button(
                SharedString::from(format!("kick-{username}")),
                Tone::Destructive,
                t("kick"),
                None,
                cx,
            )
            .mr_4()
            .debug_selector(|| format!("kick-{username}"));
            let op = Op::Kick {
                modpack_id: synced.modpack_id.clone(),
                username: username.clone(),
            };
            let title = t_with("confirmKickMember", &[("username", &username)]);
            let text = t_with(
                "confirmKickMemberText",
                &[("username", &username), ("name", &synced.name)],
            );
            op_button(
                button,
                op,
                move |_: &mut Self, op: Op, window, cx| {
                    op.confirm(title.clone(), text.clone(), t("kick"), window, cx)
                },
                cx,
            )
        });
        h_flex()
            .my_3()
            .min_h(rems(3.5))
            .p_2()
            .items_center()
            .rounded(theme::radius_pill())
            .bg(theme::palette().control)
            .font_weight(FontWeight::BOLD)
            .child(div().flex_1().min_w_0().px_4().child(label))
            .children(kick)
            .into_any_element()
    }

    fn actions(&self, pack: &CloudPack, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let id = &pack.record.modpack_id;
        let force_pull = self
            .local_name
            .as_deref()
            .zip(pack.manifest.as_ref().ok())
            .map(|(name, modpack)| {
                Installer::button(
                    &self.installer,
                    "force-pull",
                    t("forcePull"),
                    modpack.clone(),
                    name,
                    Some(pack.record.link()),
                    cx,
                )
                .flex_1()
                .debug_selector(|| "force-pull".into())
            });
        let delete = {
            let button = widgets::pill_button(
                "delete-synced",
                Tone::DestructiveControl,
                t("deleteFromSync"),
                Some(MdIcon::Delete),
                cx,
            )
            .flex_1()
            .debug_selector(|| "delete-synced".into());
            let record = pack.record.clone();
            opener(
                button,
                |op| matches!(op, Op::DeleteSynced(running) if running == id),
                move |_: &mut Self, window, cx| ask_delete(&record, window, cx),
                cx,
            )
        };
        let invite = {
            let button = widgets::pill_button(
                "invite",
                Tone::Positive,
                t("invite"),
                Some(MdIcon::PersonAdd),
                cx,
            )
            .flex_1();
            let pack = id.clone();
            opener(
                button,
                |op| matches!(op, Op::Invite { modpack_id, .. } if modpack_id == id),
                move |_: &mut Self, window, cx| ask_invite(pack.clone(), window, cx),
                cx,
            )
        };
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .children(force_pull)
            .child(delete)
            .child(invite)
    }
}

impl Render for SyncPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(pack) = self.pack(cx).cloned() else {
            return div();
        };
        let owners = &pack.record.owners;
        let names: Vec<_> = owners.iter().map(|each| each.username.as_str()).collect();
        let header = h_flex()
            .id("sync-panel")
            .debug_selector(|| "sync-panel".into())
            .px_4()
            .py_3()
            .gap_3()
            .items_center()
            .role(Role::Button)
            .aria_label(t("cloudMembers"))
            .aria_expanded(self.open)
            .tab_index(0)
            .rounded(theme::radius_card())
            .cursor_pointer()
            .hover(|this| this.bg(theme::palette().control))
            .focus_visible(|this| this.bg(theme::palette().control))
            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)))
            .child(div().font_weight(FontWeight::BOLD).child(t("cloudMembers")))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(theme::palette().text_soft)
                    .child(names.join(", ")),
            )
            .child(widgets::fold_arrow(self.open).size_6());
        let body = self.open.then(|| {
            let members: Vec<_> = owners
                .iter()
                .map(|member| self.member(&pack.record, member, cx))
                .collect();
            v_flex()
                .px_4()
                .pb_4()
                .children(members)
                .child(self.actions(&pack, cx))
        });
        v_flex()
            .map(pack_ui::over_the_mods)
            .child(header)
            .children(unreadable_cloud(&pack).map(|notice| div().px_4().pb_4().child(notice)))
            .children(body)
    }
}

/// Why a cloud pack can't be installed or shared, when its mod list can't be
/// read.
pub fn unreadable_cloud(pack: &CloudPack) -> Option<impl IntoElement + use<>> {
    let error = pack.manifest.as_ref().err()?.clone();
    Some(
        div()
            .debug_selector(|| "cloud-unreadable".into())
            .child(widgets::warning_box(error)),
    )
}

/// Asks before the copy in Quadrant Sync is deleted.
pub fn ask_delete(record: &SyncedModpack, window: &mut Window, cx: &mut App) {
    Op::DeleteSynced(record.modpack_id.clone()).confirm(
        t_with("confirmDeleteSyncedModpack", &[("name", &record.name)]),
        t("confirmDeleteSyncedModpackText"),
        t("delete"),
        window,
        cx,
    )
}

/// Asks who to invite to a Quadrant Sync pack, and whether as an admin.
pub fn ask_invite(modpack_id: String, window: &mut Window, cx: &mut App) {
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
