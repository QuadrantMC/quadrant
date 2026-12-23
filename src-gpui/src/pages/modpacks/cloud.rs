//! Quadrant Sync and Quadrant Share on the Apply page, after the desktop app's
//! `mergeModpacks`, `syncDates`, `SyncedModpack`, `CloudMembersPanel` and the
//! share code banner. All of it needs a signed-in Quadrant ID.

use std::{collections::HashSet, rc::Rc};

use chrono::{Local, TimeZone as _};
use gpui::{
    App, AppContext as _, ClickEvent, Context, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    Window, div, prelude::FluentBuilder as _,
};
use gpui_component::{
    WindowExt as _,
    button::Button,
    dialog::DialogFooter,
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use quadrant_core::{
    account::{id::AccountInfo, quadrant_sync::SyncedModpack},
    models::{InstalledModpack, LocalModpack},
};

use super::{
    ModpacksPage, Op, SyncTarget, View, pill,
    review::{self, Review},
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{describe, t, t_with},
    pages::mod_uploads::confirm,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
};

/// The address a Quadrant Share code is opened at.
pub const SHARE_URL: &str = "https://usequadrant.dev/modpack/";

/// One row of the list: a local modpack, its Quadrant Sync record, or both.
#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    pub local: Option<&'a LocalModpack>,
    pub synced: Option<&'a SyncedModpack>,
}

fn matches_query(query: &str, name: &str, version: &str, loader: &str) -> bool {
    query.is_empty()
        || [name, version, loader]
            .iter()
            .any(|field| field.to_lowercase().contains(query))
}

fn pairs_with(local: &LocalModpack, synced: &SyncedModpack) -> bool {
    match &local.modpack_id {
        Some(id) => *id == synced.modpack_id,
        None => local.name == synced.name,
    }
}

/// Pairs every local modpack with its cloud record (by modpack id, or by name
/// for packs that predate ids), then adds the cloud packs that aren't
/// installed, newest sync first. Pairing comes before the search, so a search
/// for a cloud name still finds its renamed local copy.
pub fn merge_modpacks<'a>(
    local: &'a [LocalModpack],
    synced: &'a [SyncedModpack],
    query: &str,
) -> Vec<Row<'a>> {
    let query = query.trim().to_lowercase();
    let local_ids: Vec<&str> = local
        .iter()
        .filter_map(|modpack| modpack.modpack_id.as_deref())
        .collect();
    let mut claimed: Vec<&str> = Vec::new();
    let mut rows: Vec<Row> = local
        .iter()
        .map(|modpack| {
            let counterpart = synced.iter().find(|candidate| {
                !claimed.contains(&candidate.modpack_id.as_str())
                    && (modpack.modpack_id.is_some()
                        || !local_ids.contains(&candidate.modpack_id.as_str()))
                    && pairs_with(modpack, candidate)
            });
            if let Some(counterpart) = counterpart {
                claimed.push(&counterpart.modpack_id);
            }
            Row {
                local: Some(modpack),
                synced: counterpart,
            }
        })
        .collect();
    let mut cloud_only: Vec<&SyncedModpack> = synced
        .iter()
        .filter(|modpack| !claimed.contains(&modpack.modpack_id.as_str()))
        .collect();
    cloud_only.sort_by_key(|modpack| std::cmp::Reverse(modpack.last_synced));
    rows.extend(cloud_only.into_iter().map(|synced| Row {
        local: None,
        synced: Some(synced),
    }));
    rows.retain(|row| {
        row.local.is_some_and(|local| {
            matches_query(
                &query,
                &local.name,
                &local.version,
                &local.mod_loader.to_string(),
            )
        }) || row.synced.is_some_and(|synced| {
            matches_query(
                &query,
                &synced.name,
                &synced.minecraft_version,
                &synced.mod_loader.to_string(),
            )
        })
    });
    rows
}

/// The code in a bare seven-digit code or a `usequadrant.dev/modpack/` link.
pub fn parse_share_code(input: &str) -> Option<String> {
    let input = input.trim();
    let is_code = |code: &str| code.len() == 7 && code.chars().all(|c| c.is_ascii_digit());
    if is_code(input) {
        return Some(input.to_string());
    }
    let url = url::Url::parse(input).ok()?;
    if !matches!(
        url.host_str(),
        Some("usequadrant.dev" | "www.usequadrant.dev")
    ) {
        return None;
    }
    let code = url.path().strip_prefix("/modpack/")?.trim_end_matches('/');
    is_code(code).then(|| code.to_string())
}

/// Timestamps up to this are seconds (older records); later ones milliseconds.
const SECONDS_THRESHOLD: i64 = 170_406_720_000;

/// "Saturday, 09/19/26, 14:11", for a sync time in either unit.
pub fn format_sync_date(timestamp: i64) -> String {
    let millis = if timestamp <= SECONDS_THRESHOLD {
        timestamp.saturating_mul(1000)
    } else {
        timestamp
    };
    Local
        .timestamp_millis_opt(millis)
        .single()
        .map(|date| date.format("%A, %D, %H:%M").to_string())
        .unwrap_or_default()
}

/// The manifest a Quadrant Sync record describes, or why it can't be read.
pub type CloudManifest = Result<Rc<InstalledModpack>, SharedString>;

/// The account's Quadrant Sync records, each with the manifest it describes
/// read once per listing: the cards draw from it every frame, and a pack's
/// mods JSON is too large to parse that often.
#[derive(Default)]
pub struct SyncedList {
    pub records: Vec<SyncedModpack>,
    packs: Vec<CloudManifest>,
}

impl SyncedList {
    pub fn new(records: Vec<SyncedModpack>) -> Self {
        let packs = records
            .iter()
            .map(|synced| {
                synced
                    .to_installed(&synced.name)
                    .map(Rc::new)
                    .map_err(describe)
            })
            .collect();
        Self { records, packs }
    }

    /// The record at `place` in `records` and its manifest, under its cloud
    /// name.
    pub fn get(&self, place: usize) -> (&SyncedModpack, &CloudManifest) {
        (&self.records[place], &self.packs[place])
    }
}

/// Why a cloud pack can't be installed or shared, when its mod list can't be
/// read.
pub(super) fn unreadable_notice(modpack: &CloudManifest) -> Option<impl IntoElement + use<>> {
    let error = modpack.as_ref().err()?.clone();
    Some(
        div()
            .my_2()
            .debug_selector(|| "cloud-unreadable".into())
            .child(theme::warning_box(error)),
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

/// Whether installing a pack as `name` would replace a local pack that isn't
/// the account's own copy of it: one that is linked to another cloud pack, or
/// any when it comes from a share. Names match as folders do on a
/// case-insensitive file system.
fn replaces_another(locals: &[LocalModpack], name: &str, sync: Option<&SyncTarget>) -> bool {
    locals.iter().any(|local| {
        local.name.to_lowercase() == name.to_lowercase()
            && sync.is_none_or(|sync| {
                local
                    .modpack_id
                    .as_ref()
                    .is_some_and(|id| *id != sync.modpack_id)
            })
    })
}

impl ModpacksPage {
    /// The download button of a cloud pack, which installs it as `name`,
    /// showing the install's progress while it runs.
    pub(super) fn download_button(
        &self,
        id: impl Into<gpui::ElementId>,
        label: SharedString,
        modpack: Rc<InstalledModpack>,
        name: &str,
        sync: Option<SyncTarget>,
        cx: &mut Context<Self>,
    ) -> Button {
        let installing = self.running_any(
            |op| matches!(op, Op::Install { modpack: running, .. } if running.name == name),
        );
        let name = name.to_string();
        let (tone, label) = match (installing, self.install_progress) {
            (true, Some(progress)) => (Tone::Neutral, format!("{:.2}%", progress * 100.).into()),
            (true, None) => (Tone::Neutral, "0.00%".into()),
            (false, _) => (Tone::Positive, label),
        };
        theme::pill_button(id, tone, label, Some(MdIcon::Download), cx).on_click(cx.listener(
            move |this, _, window, cx| {
                let op = Op::Install {
                    modpack: Box::new(InstalledModpack {
                        name: name.clone(),
                        ..(*modpack).clone()
                    }),
                    sync: sync.clone(),
                };
                this.review_then_install(op, name.clone(), modpack.clone(), window, cx);
            },
        ))
    }

    /// Installs `modpack` as `op`, after `useReviewedModpackInstall`'s
    /// questions: first before it replaces a local pack that isn't the
    /// account's own copy of it, then about the files it brings. A second press
    /// or leaving the view drops the questions, but not an install that has
    /// none.
    fn review_then_install(
        &mut self,
        op: Op,
        name: String,
        modpack: Rc<InstalledModpack>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.waits(&op) {
            return;
        }
        self.reviewing += 1;
        let asked = self.reviewing;
        let uploaded = review::has_uploaded_mods(&modpack.mods);
        let task = Backend::global(cx).run(cx, move |host| async move {
            let locals = host.get_modpacks(false).await?;
            let own_uploads = match uploaded {
                true => host.own_upload_hashes().await,
                false => HashSet::new(),
            };
            Ok((locals, own_uploads))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // An install that started meanwhile made the pack's folder.
                if this.waits(&op) {
                    return;
                }
                let (locals, own_uploads) = match result {
                    Ok(found) => found,
                    // Without the list, nobody knows what would be replaced.
                    Err(error) => {
                        return snackbar::show(cx, SnackbarKind::Error, describe(error));
                    }
                };
                let review = Review::of(&modpack.mods, &own_uploads);
                let sync = match &op {
                    Op::Install { sync, .. } => sync.as_ref(),
                    _ => None,
                };
                let replaces = replaces_another(&locals, &name, sync);
                if (replaces || !review.is_empty()) && this.reviewing != asked {
                    return;
                }
                if !replaces {
                    return this.decide_install(op, &name, review, window, cx);
                }
                let page = cx.entity();
                confirm(
                    t_with("replaceModpackQuestion", &[("name", &name)]),
                    t_with("replaceModpackText", &[("name", &name)]),
                    t("replace"),
                    move |window, cx| {
                        page.update(cx, |page, cx| {
                            page.decide_install(op.clone(), &name, review.clone(), window, cx)
                        })
                    },
                    |_, _| {},
                    window,
                    cx,
                );
            });
        })
        .detach();
    }

    fn decide_install(
        &mut self,
        op: Op,
        name: &str,
        review: Review,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if review.is_empty() {
            self.run(op, cx)
        } else {
            self.confirm_install(op, name, review, window, cx)
        }
    }

    /// `useReviewedModpackInstall`'s question before installing a pack with
    /// files Quadrant can't verify or mods from links.
    pub(super) fn confirm_install(
        &mut self,
        op: Op,
        name: &str,
        review: Review,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity();
        let title = t_with("reviewInstallTitle", &[("name", name)]);
        let cancel = cx.focus_handle();
        window.open_dialog(cx, move |dialog, window, cx| {
            let install = {
                let (page, op) = (page.clone(), op.clone());
                move |window: &mut Window, cx: &mut App| {
                    page.update(cx, |page, cx| page.run(op.clone(), cx));
                    window.close_dialog(cx);
                }
            };
            theme::enter_confirms(theme::dialog_surface(dialog), &cancel, install.clone())
                .w(theme::dialog_width(window))
                .title(theme::dialog_title(title.clone()))
                .child(review::warnings("install-review", &review))
                .footer(
                    DialogFooter::new()
                        .flex_wrap()
                        .justify_start()
                        .child(
                            theme::pill_button(
                                "install-anyway",
                                Tone::Positive,
                                t("reviewInstallAnyway"),
                                None,
                                cx,
                            )
                            .on_click(move |_, window, cx| install(window, cx)),
                        )
                        .child(
                            theme::cancel_button("cancel", t("cancel"), cx)
                                .track_focus(&cancel)
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                )
        });
    }

    /// A Quadrant Sync pack that isn't installed here.
    pub(super) fn render_cloud_card(
        &self,
        index: usize,
        synced: &SyncedModpack,
        modpack: &CloudManifest,
        account: &AccountInfo,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut facts = vec![
            synced.minecraft_version.clone(),
            synced.mod_loader.to_string(),
        ];
        if let Ok(modpack) = modpack {
            let count = modpack.mods.len().to_string();
            facts.push(t_with("modCount", &[("amount", &count)]).to_string());
        }
        let date = format_sync_date(synced.last_synced);
        facts.push(t_with("cloudSyncDate", &[("date", &date)]).to_string());
        let actions = modpack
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
                    .child(theme::cloud_badge(t("badgeCloud")))
                    .child(theme::synced_badge(t("badgeSynced"))),
            )
            .child(
                div()
                    .text_color(theme::palette().text_muted)
                    .child(facts.join(" | ")),
            )
            .children(unreadable_notice(modpack))
            .children(actions)
            .child(self.render_sync_panel(synced, modpack, None, account, cx))
    }

    /// What can be done with a cloud pack whose mods could be read.
    fn render_cloud_actions(
        &self,
        index: usize,
        synced: &SyncedModpack,
        modpack: &Rc<InstalledModpack>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let target = SyncTarget::of(synced);
        let download = self
            .download_button(
                ("cloud-download", index),
                t("download"),
                modpack.clone(),
                &synced.name,
                Some(target.clone()),
                cx,
            )
            .debug_selector(|| "cloud-download".into());
        let share = {
            let modpack = modpack.clone();
            theme::pill_button(
                ("cloud-share", index),
                Tone::Primary,
                t("share"),
                Some(MdIcon::Share),
                cx,
            )
            .debug_selector(|| "cloud-share".into())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.run(Op::ShareRaw(Box::new((*modpack).clone())), cx)
            }))
        };
        let details = {
            let modpack = modpack.clone();
            theme::pill_button(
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
                        Some(target.clone()),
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
        synced: &SyncedModpack,
        modpack: &CloudManifest,
        local_name: Option<&str>,
        account: &AccountInfo,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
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
            .child(
                gpui_component::Icon::new(MdIcon::ExpandMore)
                    .size_6()
                    .when(open, |icon| {
                        icon.rotate(gpui::radians(std::f32::consts::PI))
                    }),
            );
        let body = open.then(|| {
            let members = synced.owners.iter().map(|owner| {
                let label: SharedString = if owner.admin {
                    t_with("owner", &[("username", &owner.username)])
                } else {
                    owner.username.clone().into()
                };
                let kick = can_kick(synced, account, &owner.username).then(|| {
                    let (id, username) = (id.clone(), owner.username.clone());
                    let name = synced.name.clone();
                    theme::kick_button(
                        element_id(&format!("kick-{}", owner.username)),
                        t("kick"),
                        cx,
                    )
                    .mr_4()
                    .debug_selector(|| format!("kick-{}", owner.username))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_run(
                            Op::Kick {
                                modpack_id: id.clone(),
                                username: username.clone(),
                            },
                            t_with("confirmKickMember", &[("username", &username)]),
                            t_with(
                                "confirmKickMemberText",
                                &[("username", &username), ("name", &name)],
                            ),
                            t("kick"),
                            window,
                            cx,
                        )
                    }))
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
                .zip(modpack.as_ref().ok())
                .map(|(name, modpack)| {
                    self.download_button(
                        element_id("force-pull"),
                        t("forcePull"),
                        modpack.clone(),
                        name,
                        Some(SyncTarget::of(synced)),
                        cx,
                    )
                    .flex_1()
                    .debug_selector(|| "force-pull".into())
                });
            let delete = {
                let (id, name) = (id.clone(), synced.name.clone());
                theme::pill_button(
                    element_id("delete-synced"),
                    Tone::Destructive,
                    t("delete"),
                    Some(MdIcon::Delete),
                    cx,
                )
                .flex_1()
                .debug_selector(|| "delete-synced".into())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.confirm_run(
                        Op::DeleteSynced(id.clone()),
                        t_with("confirmDeleteSyncedModpack", &[("name", &name)]),
                        t("confirmDeleteSyncedModpackText"),
                        t("delete"),
                        window,
                        cx,
                    )
                }))
            };
            let invite = {
                let id = id.clone();
                theme::pill_button(
                    element_id("invite"),
                    Tone::Positive,
                    t("invite"),
                    Some(MdIcon::PersonAdd),
                    cx,
                )
                .flex_1()
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_invite_dialog(id.clone(), window, cx)
                }))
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
        let page = cx.entity();
        let cancel = cx.focus_handle();
        window.open_dialog(cx, move |dialog, window, cx| {
            let invite = {
                let (username, admin, page, modpack_id) = (
                    username.clone(),
                    admin.clone(),
                    page.clone(),
                    modpack_id.clone(),
                );
                move |window: &mut Window, cx: &mut App| {
                    let op = Op::Invite {
                        modpack_id: modpack_id.clone(),
                        username: username.read(cx).value().trim().to_string(),
                        admin: *admin.read(cx),
                    };
                    page.update(cx, |page, cx| page.run(op, cx));
                    window.close_dialog(cx);
                }
            };
            let toggle_admin = {
                let admin = admin.clone();
                move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
                    admin.update(cx, |admin, _| *admin = !*admin);
                    window.refresh();
                }
            };
            theme::enter_confirms(theme::dialog_surface(dialog), &cancel, invite.clone())
                .w(theme::dialog_width(window))
                .title(theme::dialog_title(t("invite")))
                .child(
                    v_flex()
                        .gap_4()
                        .child(pill(Input::new(&username).appearance(false)))
                        .child(
                            h_flex()
                                .items_center()
                                .child(
                                    theme::setting_switch("invite-admin", *admin.read(cx))
                                        .on_click(toggle_admin),
                                )
                                .child(
                                    div()
                                        .mx_2()
                                        .font_weight(FontWeight::BLACK)
                                        .child(t("admin")),
                                ),
                        ),
                )
                .footer(
                    DialogFooter::new()
                        .flex_wrap()
                        .justify_start()
                        .child(
                            theme::pill_button(
                                "send-invite",
                                Tone::Positive,
                                t("invite"),
                                None,
                                cx,
                            )
                            .on_click(move |_, window, cx| invite(window, cx)),
                        )
                        .child(
                            theme::cancel_button("cancel", t("cancel"), cx)
                                .track_focus(&cancel)
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                )
        });
    }

    /// The desktop app's question when the cloud copy is newer than this one.
    pub fn confirm_sync_anyway(
        &mut self,
        modpack: LocalModpack,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity();
        let cancel = cx.focus_handle();
        window.open_dialog(cx, move |dialog, window, cx| {
            let sync = {
                let (page, modpack) = (page.clone(), modpack.clone());
                move |window: &mut Window, cx: &mut App| {
                    let op = Op::Sync {
                        modpack: Box::new(modpack.clone()),
                        overwrite: true,
                    };
                    page.update(cx, |page, cx| page.run(op, cx));
                    window.close_dialog(cx);
                }
            };
            theme::enter_confirms(theme::dialog_surface(dialog), &cancel, sync.clone())
                .w(theme::dialog_width(window))
                .title(theme::dialog_title(t("cloudSyncNewerQuestion")))
                .child(div().min_w_0().child(t_with(
                    "cloudSyncNewerQuestionText",
                    &[("name", &modpack.name)],
                )))
                .footer(
                    DialogFooter::new()
                        .flex_wrap()
                        .justify_start()
                        .child(
                            theme::pill_button(
                                "sync-anyway",
                                Tone::Positive,
                                t("syncAnyway"),
                                None,
                                cx,
                            )
                            .on_click(move |_, window, cx| sync(window, cx)),
                        )
                        .child(
                            theme::cancel_button("cancel", t("cancel"), cx)
                                .track_focus(&cancel)
                                .on_click(|_, window, cx| window.close_dialog(cx)),
                        ),
                )
        });
    }

    /// The banner a Quadrant Share code in the search box brings up.
    pub(super) fn render_share_banner(
        &self,
        code: String,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let resolving = self.running_any(|op| matches!(op, Op::ResolveShare(_)));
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
        let button = theme::pill_button("share-download", tone, label, None, cx)
            .w_full()
            .mt_4()
            .on_click(cx.listener({
                let code = code.clone();
                move |this, _, _, cx| this.run(Op::ResolveShare(code.clone()), cx)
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
    use quadrant_core::{
        account::quadrant_sync::ModpackOwner,
        models::{InstalledMod, ModLoader, ModSource, SyncInfo},
    };

    fn local(name: &str, id: Option<&str>) -> LocalModpack {
        LocalModpack {
            name: name.into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::Fabric,
            mods: Vec::new(),
            unknown_mods: false,
            is_applied: false,
            last_synced: 0,
            modpack_id: id.map(Into::into),
            manifest_error: None,
        }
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

    fn names(rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|row| match (row.local, row.synced) {
                (Some(local), Some(synced)) => format!("{}+{}", local.name, synced.modpack_id),
                (Some(local), None) => local.name.clone(),
                (None, Some(synced)) => format!("cloud:{}", synced.modpack_id),
                (None, None) => unreachable!(),
            })
            .collect()
    }

    #[test]
    fn pairs_by_id_then_by_name_and_lists_the_rest_newest_first() {
        let locals = [
            local("Renamed", Some("one")),
            local("Two", None),
            local("Lonely", None),
        ];
        let clouds = [
            cloud("One", "one", 10),
            cloud("Two", "two", 20),
            cloud("Old", "old", 5),
            cloud("New", "new", 50),
        ];
        let rows = merge_modpacks(&locals, &clouds, "");
        assert_eq!(
            names(&rows),
            ["Renamed+one", "Two+two", "Lonely", "cloud:new", "cloud:old"]
        );
    }

    #[test]
    fn a_search_for_the_cloud_name_finds_the_renamed_copy() {
        let locals = [local("Renamed", Some("one"))];
        let clouds = [cloud("Original", "one", 10)];
        assert_eq!(
            names(&merge_modpacks(&locals, &clouds, "orig")),
            ["Renamed+one"]
        );
        assert!(merge_modpacks(&locals, &clouds, "nothing").is_empty());
        assert_eq!(names(&merge_modpacks(&locals, &[], "FABRIC")), ["Renamed"]);
    }

    #[test]
    fn share_codes_come_bare_or_as_links() {
        assert_eq!(parse_share_code(" 1234567 "), Some("1234567".into()));
        assert_eq!(
            parse_share_code("https://usequadrant.dev/modpack/7654321/"),
            Some("7654321".into())
        );
        assert_eq!(
            parse_share_code("https://example.com/modpack/7654321"),
            None
        );
        assert_eq!(parse_share_code("123456"), None);
        assert_eq!(parse_share_code("Alpha Pack"), None);
    }

    #[test]
    fn sync_dates_read_seconds_and_milliseconds_alike() {
        let seconds = format_sync_date(1_700_000_000);
        assert_eq!(seconds, format_sync_date(1_700_000_000_000));
        assert!(seconds.contains("/23, "), "{seconds}");
    }

    #[test]
    fn the_listing_reads_each_pack_once_under_its_cloud_name() {
        let list = SyncedList::new(vec![cloud("One", "one", 1), cloud("Two", "two", 2)]);
        let (record, pack) = list.get(1);
        let pack = pack.as_ref().unwrap();
        assert_eq!(record.modpack_id, "two");
        assert_eq!(pack.name, "Two");
        assert_eq!(pack.mods.len(), 1);
        assert!(Rc::ptr_eq(pack, list.get(1).1.as_ref().unwrap()));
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
        let op = Op::Install {
            modpack: Box::new(modpack.clone()),
            sync: sync.map(|id| SyncTarget {
                synced_at: 1,
                modpack_id: id.into(),
            }),
        };
        cx.update(|window, cx| {
            page.update(cx, |page, cx| {
                page.review_then_install(op, name.into(), Rc::new(modpack), window, cx)
            })
        });
        (page, cx)
    }

    fn asks(cx: &mut gpui::VisualTestContext) -> bool {
        cx.update(|window, cx| window.has_active_dialog(cx))
    }

    #[gpui::test]
    fn a_share_never_replaces_a_local_pack_unasked(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let mine = dir.path().join("mc/modpacks/Pack/mine.jar");
        let (page, mut cx) = press_download("Pack", Vec::new(), None, None, dir.path(), cx);
        crate::test_app::wait_for(&mut cx, "an answer", |cx| asks(cx) || !mine.exists());
        assert!(mine.exists(), "the local pack lost its mod unasked");
        assert!(page.read_with(&cx, |page, _| page.running.is_empty()));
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
            page.update(&mut cx, |page, cx| {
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
                page.session
                    .update(cx, |session, cx| session.preview_signed_in(account, cx));
            });
            cx.run_until_parked();
            page.update(&mut cx, |page, cx| {
                page.synced_listing = Default::default();
                page.open_panels.push(synced.modpack_id.clone());
                page.show_synced(Ok(vec![synced]));
                cx.notify();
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
        let (page, mut cx) = open_list(None, dir.path(), cx);
        press("delete-0", &mut cx);
        assert!(asks(&mut cx));
        assert!(page.read_with(&cx, |page, _| page.running.is_empty()));
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(!asks(&mut cx));
        assert!(page.read_with(&cx, |page, _| page.running.is_empty()));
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
            let (page, mut cx) = open_list(Some(cloud("Pack", "one", 1)), dir.path(), cx);
            press(button, &mut cx);
            assert!(asks(&mut cx), "{button}");
            assert!(page.read_with(&cx, |page, _| page.running.is_empty()));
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
                let running = format!("{:?}", page.read(cx).running);
                assert_eq!(running, format!("[{op}]"));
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
        page.update(&mut cx, |page, cx| page.load_synced(cx));
        crate::test_app::wait_for(&mut cx, "the notice", |cx| {
            cx.debug_bounds("sync-failed").is_some()
        });
        assert!(cx.debug_bounds("cloud-download").is_some());

        page.update(&mut cx, |page, cx| {
            page.show_synced(Ok(Vec::new()));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("cloud-download").is_none());
        assert!(cx.debug_bounds("sync-failed").is_none());
    }

    #[gpui::test]
    fn an_account_that_cant_be_read_keeps_its_cloud_packs(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = open_list(Some(cloud("Elsewhere", "one", 1)), dir.path(), cx);
        let session = page.read_with(&cx, |page, _| page.session.clone());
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
                let op = Op::Install {
                    modpack: Box::new(modpack.clone()),
                    sync: None,
                };
                page.review_then_install(op, "Pack".into(), Rc::new(modpack), window, cx);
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
        let (page, mut cx) = press_download("Pack", vec![linked], None, None, dir.path(), cx);
        press_replace(&mut cx);
        assert!(asks(&mut cx), "the review didn't open");
        assert!(page.read_with(&cx, |page, _| page.running.is_empty()));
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
                    sync: None,
                };
                page.running.push(op.clone());
                page.review_then_install(op, "Other".into(), Rc::new(modpack), window, cx);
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
                page.versions = crate::loadable::Loadable::Idle;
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
        let running = cx.update(|_, cx| {
            let running = &page.read(cx).running;
            running
                .iter()
                .map(|op| format!("{op:?}"))
                .collect::<Vec<_>>()
        });
        if running
            .first()
            .is_none_or(|op| !op.starts_with("Update {") && !op.starts_with("Create("))
        {
            assert!(!asks(&mut cx), "the dialog stayed open");
        }
        running
    }

    const INSTALL: OpenDialog = |page, window, cx| {
        let op = Op::Delete("the install".into());
        page.confirm_install(op, "Pack", Review::default(), window, cx)
    };
    const SYNC: OpenDialog =
        |page, window, cx| page.confirm_sync_anyway(local("Pack", Some("one")), window, cx);
    const INVITE: OpenDialog = |page, window, cx| page.open_invite_dialog("one".into(), window, cx);
    const CREATE: OpenDialog = |page, window, cx| page.open_create_dialog(window, cx);
    const EDIT: OpenDialog =
        |page, window, cx| page.open_update_dialog(local("Pack", None), window, cx);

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
