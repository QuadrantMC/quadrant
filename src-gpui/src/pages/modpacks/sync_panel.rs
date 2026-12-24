//! The folding Quadrant Sync panel of a card, after the desktop app's
//! `CloudMembersPanel`: the pack's members, whom an admin can kick, inviting,
//! deleting the cloud copy, and for an installed pack a force pull.

use gpui::{
    AnyElement, App, AppContext as _, Context, ElementId, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, StatefulInteractiveElement as _,
    Styled as _, Window, div, rems,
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
    theme::{self, Tone},
    widgets,
};

pub struct SyncPanels {
    cloud: Entity<CloudList>,
    installer: Entity<Installer>,
    /// The packs whose panel is unfolded, by cloud modpack id.
    open: Vec<String>,
}

impl SyncPanels {
    pub fn new(
        cloud: Entity<CloudList>,
        installer: Entity<Installer>,
        cx: &mut Context<Self>,
    ) -> Self {
        // Signing out folds them all.
        cx.observe(&cloud, |this, cloud, cx| {
            let packs = cloud.read(cx).packs();
            this.open
                .retain(|id| packs.iter().any(|pack| pack.record.modpack_id == *id));
        })
        .detach();
        Self {
            cloud,
            installer,
            open: Vec::new(),
        }
    }

    /// Unfolds or folds the panel of the pack with `modpack_id`.
    pub fn toggle(&mut self, modpack_id: &str, cx: &mut Context<Self>) {
        match self.open.iter().position(|id| id == modpack_id) {
            Some(index) => {
                self.open.remove(index);
            }
            None => self.open.push(modpack_id.to_string()),
        }
        cx.notify();
    }

    /// The panel of `pack`, which is installed here as `local_name` if it is.
    pub fn render(
        &self,
        pack: &CloudPack,
        local_name: Option<&str>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = &pack.record.modpack_id;
        let open = self.open.contains(id);
        let header = h_flex()
            .id(element_id("sync-panel", id))
            .debug_selector(|| "sync-panel".into())
            .h_12()
            .p_2()
            .items_center()
            .cursor_pointer()
            .on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| this.toggle(&id, cx)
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
            let members: Vec<_> = pack
                .record
                .owners
                .iter()
                .map(|member| self.member(&pack.record, member, cx))
                .collect();
            v_flex()
                .p_4()
                .children(members)
                .child(self.actions(pack, local_name, cx))
        });
        v_flex()
            .w_full()
            .rounded(theme::radius_card())
            .bg(theme::palette().control)
            .child(header)
            .children(body)
            .into_any_element()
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
                element_id(&format!("kick-{username}"), &synced.modpack_id),
                Tone::Kick,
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
            .rounded_full()
            .bg(theme::palette().surface)
            .font_weight(FontWeight::BOLD)
            .child(div().flex_1().min_w_0().px_4().child(label))
            .children(kick)
            .into_any_element()
    }

    fn actions(
        &self,
        pack: &CloudPack,
        local_name: Option<&str>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let id = &pack.record.modpack_id;
        let force_pull = local_name
            .zip(pack.manifest.as_ref().ok())
            .map(|(name, modpack)| {
                Installer::button(
                    &self.installer,
                    element_id("force-pull", id),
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
                element_id("delete-synced", id),
                Tone::Destructive,
                t("delete"),
                Some(MdIcon::Delete),
                cx,
            )
            .flex_1()
            .debug_selector(|| "delete-synced".into());
            let title = t_with("confirmDeleteSyncedModpack", &[("name", &pack.record.name)]);
            op_button(
                button,
                Op::DeleteSynced(id.clone()),
                move |_: &mut Self, op: Op, window, cx| {
                    let text = t("confirmDeleteSyncedModpackText");
                    op.confirm(title.clone(), text, t("delete"), window, cx)
                },
                cx,
            )
        };
        let invite = {
            let button = widgets::pill_button(
                element_id("invite", id),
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

fn element_id(what: &str, modpack_id: &str) -> ElementId {
    ElementId::Name(format!("{what}:{modpack_id}").into())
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
