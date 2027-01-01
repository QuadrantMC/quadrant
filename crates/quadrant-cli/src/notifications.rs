use std::collections::HashSet;

use anyhow::{Result, anyhow};
use chrono::DateTime;
use clap::Subcommand;
use quadrant_core::{
    account::{
        id::{AccountInfo, NotificationCursor},
        notice::{Body, FriendNotice, Notice, Reader},
    },
    error::is_signed_out,
    events::{HostEvent, ModpackSyncWarning},
    models::Notification,
    settings,
};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::{
    Ctx,
    output::{Report, date, plain},
};

#[derive(Debug, Subcommand)]
pub enum NotificationsCommand {
    /// List notifications, newest first.
    List {
        /// Include the modpack update notifications the app hides.
        #[arg(long)]
        all: bool,
    },
    /// Mark a notification as read.
    Read { id: String },
    /// Accept the invite or the friend request a notification carries.
    Accept { id: String },
    /// Decline the invite or the friend request a notification carries.
    Decline { id: String },
    /// Print notifications until Ctrl+C or a sign-out while running the
    /// desktop app's background workers, which sync settings and can update
    /// modpacks.
    ///
    /// Those workers change state: settings sync may pull the cloud settings
    /// over the local ones or push the local ones, modpacks with a remote
    /// update are updated when autoQuadrantSync is on, and the notification
    /// cursor the desktop app shares moves forward, so an app started later
    /// may not show what was printed here.
    Watch,
}

/// A notification with the text and invite the app shows for it.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct Shown {
    #[serde(flatten)]
    notification: Notification,
    text: String,
    invite: Option<Invite>,
    friend_request: Option<FriendRequest>,
}

/// Somebody who would like to be a friend.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct FriendRequest {
    friend_id: String,
    username: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct Invite {
    invite_id: String,
    inviter: Option<String>,
}

pub async fn run(command: NotificationsCommand, ctx: &Ctx) -> Result<Report> {
    ctx.require_account_build()?;
    let host = &ctx.host;
    match command {
        NotificationsCommand::List { all } => {
            let info = host.get_account_info().await?;
            let show_updates = host.setting(&settings::SHOW_MODPACK_UPDATE_NOTIFICATIONS)?;
            let reader = Reader::from(&info);
            let shown = newest_first(history(ctx).await?, |notice| {
                host.shows_notice(notice) && (all || notice.is_for(&reader, show_updates))
            });
            Report::new(&shown, |shown| {
                if shown.is_empty() {
                    return "No notifications.".to_string();
                }
                shown.iter().map(describe).collect::<Vec<_>>().join("\n\n")
            })
        }
        NotificationsCommand::Read { id } => {
            host.read_notification(id.clone()).await?;
            Ok(Report::message(format!("Marked {id} as read.")))
        }
        NotificationsCommand::Accept { id } => answer(ctx, id, true).await,
        NotificationsCommand::Decline { id } => answer(ctx, id, false).await,
        NotificationsCommand::Watch => watch(ctx).await,
    }
}

/// Every notification, oldest first. The account info has only the last few,
/// and none about modpack updates.
async fn history(ctx: &Ctx) -> Result<Vec<Notification>> {
    let from_the_start = NotificationCursor::default();
    let account = ctx.host.account();
    let (history, _) = account.get_notifications_since(from_the_start).await?;
    Ok(history)
}

fn newest_first(history: Vec<Notification>, is_shown: impl Fn(&Notice) -> bool) -> Vec<Shown> {
    let newest_first = history.into_iter().rev();
    newest_first
        .filter_map(|notification| {
            let notice = Notice::from(&notification);
            is_shown(&notice).then(|| show(notification, notice.body))
        })
        .collect()
}

async fn answer(ctx: &Ctx, id: String, accept: bool) -> Result<Report> {
    let history = history(ctx).await?;
    let notification = history
        .iter()
        .find(|notification| notification.notification_id == id)
        .ok_or_else(|| anyhow!("no notification {id}"))?;
    let notice = Notice::from(notification);
    if ctx.host.shows_notice(&notice)
        && let Some(request) = friend_request(&notice.body)
    {
        return Ok(Report::message(if accept {
            ctx.host.accept_friend(&request.friend_id).await?;
            format!("You and {} are friends now.", request.username)
        } else {
            ctx.host.remove_friend(&request.friend_id).await?;
            "Declined the friend request.".to_string()
        }));
    }
    let invite = invite(notice.body).ok_or_else(|| anyhow!("{id} is not an invite"))?;
    ctx.host.answer_invite(invite.invite_id, id, accept).await?;
    Ok(Report::message(if accept {
        "Accepted the invite."
    } else {
        "Declined the invite."
    }))
}

async fn watch(ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    let info = host.get_account_info().await?;
    let reader = Reader::from(&info);
    let show_updates = host.setting(&settings::SHOW_MODPACK_UPDATE_NOTIFICATIONS)?;
    let mut seen = Seen::listed_in(&info);
    let mut events = host.subscribe_events();
    host.start_background_workers().await?;
    ctx.out
        .note("Waiting for notifications; press Ctrl+C to stop.");

    loop {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => break,
            event = events.recv() => match event {
                Ok(HostEvent::NotificationsChanged(notifications)) => {
                    for notification in notifications {
                        if !seen.is_news(&notification) {
                            continue;
                        }
                        let notice = Notice::from(&notification);
                        if !notice.is_for(&reader, show_updates) {
                            continue;
                        }
                        let shown = show(notification, notice.body);
                        if ctx.out.json {
                            println!("{}", serde_json::to_string(&shown)?);
                        } else {
                            println!("{}\n", plain(&describe(&shown)));
                        }
                    }
                }
                Ok(HostEvent::ModpackSyncWarning(warning)) => {
                    if ctx.out.json {
                        println!("{}", sync_warning_json(&warning));
                    } else {
                        println!("{}\n", plain(&sync_warning_text(&warning)));
                    }
                }
                // Raised for a refreshed token as well as for a lost sign-in,
                // after which nothing more would come.
                Ok(HostEvent::AccountChanged) => {
                    if let Err(error) = host.get_account_info().await
                        && is_signed_out(&error)
                    {
                        return Err(error);
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => break,
            },
        }
    }
    host.stop_background_workers().await?;
    Ok(Report::streamed())
}

/// The versions of notifications that are no news to whoever watches.
struct Seen(HashSet<(String, String)>);

impl Seen {
    fn listed_in(info: &AccountInfo) -> Self {
        Self(
            info.notifications
                .iter()
                .map(Notification::version)
                .collect(),
        )
    }

    fn is_news(&mut self, notification: &Notification) -> bool {
        // The account info has the time in seconds.
        let listed = (
            notification.notification_id.clone(),
            notification.created_at_unix.to_string(),
        );
        !self.0.contains(&listed) && self.0.insert(notification.version())
    }
}

/// What a held-back or unverified automatic modpack update tells the user.
fn sync_warning_text(warning: &ModpackSyncWarning) -> String {
    if warning.applied {
        format!(
            "Updated {}, but {} file(s) couldn't be verified.",
            warning.name,
            warning.unverified_mods.len()
        )
    } else {
        format!(
            "An update to {} needs your review. Install it with `quadrantmc sync pull {}`.",
            warning.name, warning.modpack_id
        )
    }
}

/// The line `watch --json` prints for one, which has to say what it is among
/// the notifications.
fn sync_warning_json(warning: &ModpackSyncWarning) -> Value {
    json!({ "event": "modpackSyncWarning", "payload": warning })
}

fn show(notification: Notification, body: Body) -> Shown {
    Shown {
        text: text(&body),
        friend_request: friend_request(&body),
        invite: invite(body),
        notification,
    }
}

fn describe(shown: &Shown) -> String {
    let marker = if shown.notification.read {
        ""
    } else {
        " (unread)"
    };
    let created_at = DateTime::from_timestamp(shown.notification.created_at_unix, 0);
    let mut text = format!(
        "[{}] {}{marker}\n{}",
        shown.notification.notification_id,
        created_at.map(date).unwrap_or_default(),
        shown.text
    );
    if shown.invite.is_some() || shown.friend_request.is_some() {
        text.push_str(&format!(
            "\n`quadrantmc notifications accept {id}` or `quadrantmc notifications decline {id}`",
            id = shown.notification.notification_id
        ));
    }
    text
}

fn text(body: &Body) -> String {
    match body {
        Body::Text(text)
        | Body::ModpackUpdate { text, .. }
        | Body::Friend { text, .. }
        | Body::Play { text, .. } => text.clone(),
        Body::Invite { inviter, .. } => format!(
            "You have been invited to collaborate on a Quadrant Sync modpack by {}",
            inviter.as_deref().unwrap_or_default()
        ),
    }
}

fn invite(body: Body) -> Option<Invite> {
    match body {
        Body::Invite {
            modpack_id,
            inviter,
        } => Some(Invite {
            invite_id: modpack_id,
            inviter,
        }),
        _ => None,
    }
}

fn friend_request(body: &Body) -> Option<FriendRequest> {
    match body {
        Body::Friend {
            about: FriendNotice::Request { friend_id, from },
            ..
        } => Some(FriendRequest {
            friend_id: friend_id.clone(),
            username: from.username.clone(),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_warnings_say_whether_the_update_waits_for_the_user() {
        let warning = |applied| ModpackSyncWarning {
            modpack_id: "pack-1".to_string(),
            name: "Survival".to_string(),
            applied,
            online_mods: vec!["Linked".to_string()],
            unverified_mods: vec!["One".to_string(), "Two".to_string()],
            uploaded_mods: Vec::new(),
        };
        assert_eq!(
            sync_warning_text(&warning(false)),
            "An update to Survival needs your review. Install it with `quadrantmc sync pull pack-1`."
        );
        assert_eq!(
            sync_warning_text(&warning(true)),
            "Updated Survival, but 2 file(s) couldn't be verified."
        );
        assert_eq!(
            sync_warning_json(&warning(true)),
            json!({
                "event": "modpackSyncWarning",
                "payload": {
                    "modpackId": "pack-1",
                    "name": "Survival",
                    "applied": true,
                    "onlineMods": ["Linked"],
                    "unverifiedMods": ["One", "Two"],
                    "uploadedMods": [],
                },
            })
        );
    }

    #[test]
    fn every_push_to_a_modpack_is_news_once() {
        let info: AccountInfo = serde_json::from_value(json!({
            "id": "user-1",
            "name": "Me",
            "login": "me",
            "email": "",
            "quadrant_sync_limit": 3,
            "quadrant_share_limit": 5,
            "notifications": [{
                "notification_id": "invite",
                "user_id": "user-1",
                "message": "{}",
                "created_at": 1_796_083_200,
                "read": false,
            }],
        }))
        .unwrap();
        let mut seen = Seen::listed_in(&info);
        let at = |id: &str, created_at: &str, created_at_unix, read| Notification {
            notification_id: id.to_string(),
            user_id: "user-1".to_string(),
            notification_type: None,
            resource_id: None,
            message: "{}".to_string(),
            created_at: created_at.to_string(),
            created_at_unix,
            read,
        };

        let listed = at("invite", "2026-12-01T00:00:00.123456Z", 1_796_083_200, true);
        assert!(!seen.is_news(&listed));
        let again = at(
            "invite",
            "2026-12-01T00:01:00.123456Z",
            1_796_083_260,
            false,
        );
        assert!(seen.is_news(&again));

        for time in ["2026-12-01T00:00:00.1Z", "2026-12-01T00:00:00.9Z"] {
            assert!(seen.is_news(&at("push", time, 1_796_083_200, false)));
            assert!(!seen.is_news(&at("push", time, 1_796_083_200, true)));
        }
    }

    #[test]
    fn the_list_runs_from_new_to_old_and_leaves_out_what_the_app_hides() {
        let at = |id: &str, kind: &str, created_at_unix| Notification {
            notification_id: id.to_string(),
            user_id: "u1".to_string(),
            notification_type: Some(kind.to_string()),
            resource_id: None,
            message: json!({ "simple_message": id, "updated_by": "me" }).to_string(),
            created_at: String::new(),
            created_at_unix,
            read: true,
        };
        let history = || {
            vec![
                at("older", "generic", 1_796_083_200),
                at("own push", "modpack_sync", 1_796_083_260),
                at("newer", "generic", 1_796_083_320),
            ]
        };
        let me = Reader::Known(vec!["me".to_string()]);
        let printed = |shown: Vec<Shown>| shown.iter().map(describe).collect::<Vec<_>>();
        assert_eq!(
            printed(newest_first(history(), |notice| notice.is_for(&me, true))),
            [
                "[newer] 2026-12-01 00:02 UTC\nnewer",
                "[older] 2026-12-01 00:00 UTC\nolder",
            ]
        );
        assert_eq!(newest_first(history(), |_| true).len(), 3);
    }

    #[test]
    fn a_friend_request_carries_its_answer() {
        let notification = Notification {
            notification_id: "n1".to_string(),
            user_id: "u1".to_string(),
            notification_type: Some("friend_request".to_string()),
            resource_id: Some("f1".to_string()),
            message: json!({
                "simple_message": "Bob would like to be your friend",
                "friend_id": "f1",
                "person": { "username": "bob", "display_name": "Bob" },
            })
            .to_string(),
            created_at: String::new(),
            created_at_unix: 0,
            read: false,
        };
        let body = Notice::from(&notification).body;
        let shown = show(notification, body);
        assert!(describe(&shown).contains("quadrantmc notifications accept n1"));
        let shown = serde_json::to_value(shown).unwrap();
        assert_eq!(
            shown["friendRequest"],
            json!({ "friendId": "f1", "username": "bob" })
        );
    }

    #[test]
    fn a_listed_invite_carries_its_answer() {
        let notification = Notification {
            notification_id: "n1".to_string(),
            user_id: "u1".to_string(),
            notification_type: None,
            resource_id: None,
            message: json!({
                "notification_type": "invite_to_sync",
                "invite_id": "pack-1",
                "message": "You have been invited to collaborate on a modpack by bob"
            })
            .to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            created_at_unix: 0,
            read: false,
        };
        let body = Notice::from(&notification).body;
        let shown = serde_json::to_value(show(notification, body)).unwrap();
        assert_eq!(shown["notification_id"], "n1");
        assert_eq!(
            shown["text"],
            "You have been invited to collaborate on a Quadrant Sync modpack by bob"
        );
        assert_eq!(
            shown["invite"],
            json!({ "inviteId": "pack-1", "inviter": "bob" })
        );
    }
}
