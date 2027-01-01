//! The folding Quadrant Sync panel in the Details of a pack: its members, whom
//! an admin can kick, inviting, deleting the cloud copy, and for an installed
//! pack a force pull.

use gpui::accesskit::Role;
use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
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
    motion::{PART, arriving},
    ops::{InFlight, op_button, opener},
    pages::pack_ui,
    prefs::Prefs,
    social::{self, friends::FriendList, person},
    theme::{self, Colors, Tone},
    widgets::{self, Joins},
};

pub struct SyncPanel {
    cloud: Entity<CloudList>,
    installer: Entity<Installer>,
    modpack_id: String,
    /// The name of the pack on this computer, if it is installed.
    local_name: Option<String>,
    open: bool,
    /// The members in the order they were first listed. Streamer mode numbers
    /// them by it, so a number stays someone's when another member is kicked.
    met: Vec<String>,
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
            met: Vec::new(),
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
        shown: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let username = member.username.clone();
        let label = if member.admin {
            t_with("owner", &[("username", shown)])
        } else {
            shown.to_string().into()
        };
        let kick = self.cloud.read(cx).can_kick(synced, &username).then(|| {
            let button = widgets::pill_button(
                SharedString::from(format!("kick-{username}")),
                Tone::DestructiveControl,
                t("kick"),
                None,
                cx,
            )
            .debug_selector(|| format!("kick-{username}"));
            let op = Op::Kick {
                modpack_id: synced.modpack_id.clone(),
                username: username.clone(),
            };
            let title = t_with("confirmKickMember", &[("username", shown)]);
            let text = t_with(
                "confirmKickMemberText",
                &[("username", shown), ("name", &synced.name)],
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
            .min_h(rems(3.))
            .items_center()
            .font_weight(FontWeight::BOLD)
            .child(div().flex_1().min_w_0().child(label))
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
            let record = pack.record.clone();
            opener(
                button,
                |op| matches!(op, Op::Invite { modpack_id, .. } if modpack_id == id),
                move |_: &mut Self, window, cx| ask_invite(&record, window, cx),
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
        for member in owners {
            if !self.met.contains(&member.username) {
                self.met.push(member.username.clone());
            }
        }
        let names = names(owners, &self.met, Prefs::global(cx).streamer_mode);
        let p = theme::palette();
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
            .focus_visible(|this| this.bg(p.control))
            .on_click(cx.listener(|this, _, _, cx| this.toggle(cx)));
        let colors = Colors::new(p.control.alpha(0.), p.control, p.text);
        let header = widgets::glow(header, colors)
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
            .child(widgets::fold_arrow("arrow", self.open, rems(1.5)));
        let body = self.open.then(|| {
            let members: Vec<_> = owners
                .iter()
                .zip(&names)
                .map(|(member, shown)| self.member(&pack.record, member, shown, cx))
                .collect();
            v_flex()
                .px_4()
                .pb_4()
                .children(members)
                .child(div().h_3())
                .child(self.actions(&pack, cx))
        });
        v_flex()
            .map(pack_ui::over_the_mods)
            .child(header)
            .child(arriving(div().children(body), "body", self.open, PART))
            .children(
                widgets::strip(
                    unreadable_cloud(&pack),
                    Joins::Bottom(theme::radius_card().into()),
                )
                .map(|strip| strip.px_4()),
            )
    }
}

/// What the members of a pack are called on screen. Streamer mode numbers them
/// as they are in `met`, so that whom to kick can still be told.
fn names(members: &[ModpackOwner], met: &[String], streamer_mode: bool) -> Vec<SharedString> {
    let name = |member: &ModpackOwner| {
        let place = met.iter().position(|known| *known == member.username);
        match place.filter(|_| streamer_mode) {
            Some(place) => t_with("hiddenMember", &[("number", &(place + 1).to_string())]),
            None => member.username.clone().into(),
        }
    };
    members.iter().map(name).collect()
}

/// Why a cloud pack can't be installed or shared, when its mod list can't be
/// read.
pub fn unreadable_cloud(pack: &CloudPack) -> Option<Div> {
    let error = pack.manifest.as_ref().err()?.clone();
    Some(widgets::note(error).debug_selector(|| "cloud-unreadable".into()))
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
/// Friends who aren't a member of it yet can be picked.
pub fn ask_invite(record: &SyncedModpack, window: &mut Window, cx: &mut App) {
    let modpack_id = record.modpack_id.clone();
    let members = record.owners.iter();
    let members: Vec<_> = members.map(|member| member.username.clone()).collect();
    let hides = Prefs::global(cx).streamer_mode;
    let username = cx.new(|cx| {
        InputState::new(window, cx)
            .placeholder(t("username"))
            .masked(hides)
    });
    let friends = social::is_shown(cx).then(|| {
        let friends = FriendList::global(cx);
        friends.update(cx, |friends, cx| friends.revalidate(cx));
        friends
    });
    let admin: Entity<bool> = cx.new(|_| false);
    let body = {
        let (username, admin) = (username.clone(), admin.clone());
        move |_: &mut Window, cx: &mut App| {
            let is_admin = *admin.read(cx);
            let admin = admin.clone();
            v_flex()
                .gap_4()
                .child(pill(Input::new(&username).appearance(false)))
                .children(pick_friend(friends.as_ref(), &members, &username, cx))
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

/// The friends, each a button that puts them into the field `username`.
fn pick_friend(
    friends: Option<&Entity<FriendList>>,
    members: &[String],
    username: &Entity<InputState>,
    cx: &App,
) -> Option<Div> {
    let typed = username.read(cx).value();
    let friends = friends?.read(cx).ready()?.friends.iter();
    let friends = friends.filter(|friend| !members.contains(&friend.person.username));
    let buttons: Vec<_> = friends
        .map(|friend| {
            let (person, username) = (friend.person.clone(), username.clone());
            let id = format!("pick-{}", friend.id);
            let is_picked = typed.trim() == person.username;
            let tone = match is_picked {
                true => Tone::Primary,
                false => Tone::Control,
            };
            let name = person::name(&person, cx);
            widgets::small_pill_button(SharedString::from(id.clone()), tone, name, None, cx)
                .debug_selector(move || id)
                .toggled(is_picked)
                .on_click(move |_, window, cx| {
                    let name = person.username.clone();
                    username.update(cx, |input, cx| input.set_value(name, window, cx));
                    window.refresh();
                })
        })
        .collect();
    (!buttons.is_empty()).then(|| {
        let buttons = h_flex()
            .id("friends-to-pick")
            .flex_wrap()
            .gap_2()
            .max_h(rems(11.))
            .overflow_y_scroll()
            .children(buttons);
        pack_ui::field(t("friends"), buttons)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streamer_mode_numbers_the_members() {
        let member = |name: &str| ModpackOwner {
            username: name.into(),
            admin: false,
        };
        let met = ["alex", "sam", "kim"].map(String::from);
        let listed = [member("alex"), member("sam")];
        assert_eq!(names(&listed, &met, false), ["alex", "sam"]);
        assert_eq!(names(&listed, &met, true), ["Member 1", "Member 2"]);
        // Listed in another order, without the one who was kicked.
        let listed = [member("kim"), member("alex")];
        assert_eq!(names(&listed, &met, true), ["Member 3", "Member 1"]);
    }
}
