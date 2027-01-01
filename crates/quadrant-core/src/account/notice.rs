//! What an account notification says. Its message is a JSON object whose
//! fields depend on the kind, or plain text; it is read here and nowhere else.

use serde_json::Value;

use super::{id::AccountInfo, quadrant_sync::SyncedModpack};
use crate::models::{Notification, Person};

const MODPACK_SYNC: &str = "modpack_sync";
const INVITE_TO_SYNC: &str = "invite_to_sync";
/// What an invite's message says before the inviter's name.
const INVITED_BY: &str = "You have been invited to collaborate on a modpack by ";

/// An account notification with its message read.
#[derive(Clone, Debug)]
pub struct Notice {
    pub id: String,
    pub created_at_unix: i64,
    pub read: bool,
    pub body: Body,
}

#[derive(Clone, Debug)]
pub enum Body {
    /// Words alone, which is also how a kind this version doesn't know shows.
    Text(String),
    /// An invite to a Quadrant Sync modpack.
    Invite {
        modpack_id: String,
        inviter: Option<String>,
    },
    /// A Quadrant Sync modpack has a new version.
    ModpackUpdate {
        text: String,
        /// Who made it, as [`Reader::Known`] has names.
        by: Option<String>,
        /// The new version, where the server sent it along.
        modpack: Option<Box<SyncedModpack>>,
    },
    /// About a friend, for who is shown friends.
    Friend { text: String, about: FriendNotice },
    /// About playing together, for who is shown that.
    Play { text: String, about: PlayNotice },
}

/// `friend_id` names the friendship, and is the id to answer with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FriendNotice {
    Request { friend_id: String, from: Person },
    Accepted { friend_id: String, by: Person },
}

/// `guest_id` names somebody in a session, and is the id to answer with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlayNotice {
    /// A friend would like the user in their world.
    Invite {
        session_id: String,
        guest_id: String,
        from: Person,
        world_name: String,
    },
    /// Somebody asks to come into the user's world.
    Request {
        session_id: String,
        guest_id: String,
        from: Person,
    },
    /// Somebody invited is there.
    Joined {
        session_id: String,
        guest_id: String,
        who: Person,
    },
    /// What the host said to the user.
    Answer { session_id: String, accepted: bool },
}

/// Who reads the notices: a modpack updated by the account itself is no news
/// to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reader {
    /// The account is still being asked about.
    Checking,
    /// The names the account goes by; none for one that is signed out or
    /// couldn't be read.
    Known(Vec<String>),
}

impl From<&AccountInfo> for Reader {
    fn from(account: &AccountInfo) -> Self {
        Self::Known(
            [&account.name, &account.login]
                .into_iter()
                .filter_map(|name| normalize(name))
                .collect(),
        )
    }
}

impl From<&Notification> for Notice {
    fn from(notification: &Notification) -> Self {
        Self {
            id: notification.notification_id.clone(),
            created_at_unix: notification.created_at_unix,
            read: notification.read,
            body: Body::read(notification),
        }
    }
}

impl Notice {
    /// Whether `reader` is told of this. An update is not while `updates` are
    /// off, nor before it is known whether the reader made it.
    pub fn is_for(&self, reader: &Reader, updates: bool) -> bool {
        let Body::ModpackUpdate { by, .. } = &self.body else {
            return true;
        };
        updates
            && match (by, reader) {
                (None, _) => true,
                (Some(_), Reader::Checking) => false,
                (Some(by), Reader::Known(names)) => !names.contains(by),
            }
    }
}

impl Body {
    fn read(notification: &Notification) -> Self {
        let raw = notification.message.as_str();
        let detail: Value = serde_json::from_str(raw).unwrap_or_default();
        let field = |key: &str| detail.get(key).and_then(Value::as_str);
        let text = field("simple_message").unwrap_or(raw);
        match field("notification_type").or(notification.notification_type.as_deref()) {
            Some(MODPACK_SYNC) => Self::ModpackUpdate {
                text: text.to_string(),
                by: field("updated_by").and_then(normalize),
                modpack: detail
                    .get("modpack")
                    .and_then(|modpack| serde_json::from_value(modpack.clone()).ok())
                    .map(Box::new),
            },
            Some(INVITE_TO_SYNC) => {
                let id = field("invite_id").or(notification.resource_id.as_deref());
                match id.filter(|id| !id.is_empty()) {
                    Some(id) => Self::Invite {
                        modpack_id: id.to_string(),
                        inviter: field("message")
                            .unwrap_or(text)
                            .split_once(INVITED_BY)
                            .map(|(_, inviter)| inviter.trim().to_string()),
                    },
                    None => Self::Text(text.to_string()),
                }
            }
            Some(kind) => {
                let id = notification.resource_id.as_deref();
                let text = text.to_string();
                if let Some(about) = FriendNotice::read(kind, id, &detail) {
                    Self::Friend { text, about }
                } else if let Some(about) = PlayNotice::read(kind, id, &detail) {
                    Self::Play { text, about }
                } else {
                    Self::Text(text)
                }
            }
            None => Self::Text(text.to_string()),
        }
    }
}

impl FriendNotice {
    fn read(kind: &str, id: Option<&str>, detail: &Value) -> Option<Self> {
        let person = || person(detail);
        let friend_id = string(detail, "friend_id").or_else(|| id.map(str::to_string));
        Some(match kind {
            "friend_request" => Self::Request {
                friend_id: friend_id?,
                from: person()?,
            },
            "friend_accepted" => Self::Accepted {
                friend_id: friend_id?,
                by: person()?,
            },
            _ => return None,
        })
    }
}

impl PlayNotice {
    fn read(kind: &str, id: Option<&str>, detail: &Value) -> Option<Self> {
        let person = || person(detail);
        let session_id = string(detail, "session_id");
        let guest_id = string(detail, "guest_id").or_else(|| id.map(str::to_string));
        Some(match kind {
            "play_invite" => Self::Invite {
                session_id: session_id?,
                guest_id: guest_id?,
                from: person()?,
                world_name: string(detail, "world_name")?,
            },
            "play_join_request" => Self::Request {
                session_id: session_id?,
                guest_id: guest_id?,
                from: person()?,
            },
            "play_guest_joined" => Self::Joined {
                session_id: session_id?,
                guest_id: guest_id?,
                who: person()?,
            },
            "play_join_answer" => Self::Answer {
                session_id: session_id?,
                accepted: detail.get("accepted")?.as_bool()?,
            },
            _ => return None,
        })
    }
}

fn string(detail: &Value, key: &str) -> Option<String> {
    detail.get(key)?.as_str().map(str::to_string)
}

fn person(detail: &Value) -> Option<Person> {
    serde_json::from_value(detail.get("person")?.clone()).ok()
}

fn normalize(name: &str) -> Option<String> {
    let name = name.trim().to_lowercase();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn body(kind: Option<&str>, message: Value) -> Body {
        notice(kind, message).body
    }

    fn notice(kind: Option<&str>, message: Value) -> Notice {
        Notice::from(&Notification {
            notification_id: "n1".into(),
            user_id: "u1".into(),
            notification_type: kind.map(str::to_string),
            resource_id: Some("resource".into()),
            message: match message {
                Value::String(text) => text,
                message => message.to_string(),
            },
            created_at: "2026-01-01T00:00:00Z".into(),
            created_at_unix: 0,
            read: false,
        })
    }

    fn update(by: Option<&str>) -> Notice {
        notice(
            None,
            json!({ "notification_type": "modpack_sync", "updated_by": by }),
        )
    }

    #[test]
    fn friends_and_worlds_are_told_of_with_who_it_is() {
        let sam = json!({ "username": "sam", "display_name": "Sam" });
        let from = || Person {
            username: "sam".into(),
            display_name: "Sam".into(),
        };
        let said = |kind: &str, rest: Value| {
            let mut message =
                json!({ "notification_type": kind, "simple_message": "Sam!", "person": sam });
            let rest = rest.as_object().unwrap().clone();
            message.as_object_mut().unwrap().extend(rest);
            body(Some(kind), message)
        };
        let friend = |body| match body {
            Body::Friend { text, about } if text == "Sam!" => about,
            other => panic!("{other:?}"),
        };
        let play = |body| match body {
            Body::Play { text, about } if text == "Sam!" => about,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            friend(said("friend_request", json!({ "friend_id": "f" }))),
            FriendNotice::Request {
                friend_id: "f".into(),
                from: from()
            }
        );
        assert_eq!(
            friend(said("friend_accepted", json!({}))),
            FriendNotice::Accepted {
                friend_id: "resource".into(),
                by: from()
            }
        );
        assert_eq!(
            play(said(
                "play_invite",
                json!({ "session_id": "s", "world_name": "Home" })
            )),
            PlayNotice::Invite {
                session_id: "s".into(),
                guest_id: "resource".into(),
                from: from(),
                world_name: "Home".into(),
            }
        );
        let ids = json!({ "session_id": "s", "guest_id": "g" });
        assert!(matches!(
            play(said("play_join_request", ids.clone())),
            PlayNotice::Request { guest_id, .. } if guest_id == "g"
        ));
        assert!(matches!(
            play(said("play_guest_joined", ids)),
            PlayNotice::Joined { who, .. } if who == from()
        ));
        assert_eq!(
            play(said(
                "play_join_answer",
                json!({ "session_id": "s", "accepted": false })
            )),
            PlayNotice::Answer {
                session_id: "s".into(),
                accepted: false
            }
        );
        // What lacks something still says its words.
        assert!(matches!(said("play_invite", json!({})), Body::Text(text) if text == "Sam!"));
    }

    fn alice() -> Reader {
        Reader::Known(vec!["alice".into()])
    }

    #[test]
    fn other_kinds_show_their_words() {
        for (kind, message, shown) in [
            (None, json!("not json at all"), "not json at all"),
            (
                Some("generic"),
                json!({ "simple_message": "Hello" }),
                "Hello",
            ),
            (
                Some("from_the_future"),
                json!({ "notification_type": "from_the_future", "simple_message": "Hi" }),
                "Hi",
            ),
            // A field of another type is no field.
            (
                None,
                json!({ "simple_message": 3 }),
                r#"{"simple_message":3}"#,
            ),
        ] {
            let notice = notice(kind, message);
            assert!(
                matches!(&notice.body, Body::Text(text) if text == shown),
                "{notice:?}"
            );
            assert!(notice.is_for(&Reader::Checking, false));
        }
    }

    #[test]
    fn an_invite_names_its_modpack_and_the_inviter() {
        let invite = |kind, message| match body(kind, message) {
            Body::Invite {
                modpack_id,
                inviter,
            } => Some((modpack_id, inviter)),
            _ => None,
        };
        let by = "You have been invited to collaborate on a modpack by sam ";
        for message in [
            json!({ "notification_type": "invite_to_sync", "invite_id": "pack-1", "message": by }),
            json!({
                "notification_type": "invite_to_sync",
                "invite_id": "pack-1",
                "simple_message": by,
            }),
        ] {
            assert_eq!(
                invite(None, message),
                Some(("pack-1".into(), Some("sam".into())))
            );
        }
        // An older server's: plain text, and the modpack only outside it.
        assert_eq!(
            invite(Some("invite_to_sync"), json!(by)),
            Some(("resource".into(), Some("sam".into())))
        );
        assert_eq!(
            invite(Some("invite_to_sync"), json!({})),
            Some(("resource".into(), None))
        );
        assert_eq!(
            invite(Some("invite_to_sync"), json!({ "invite_id": "" })),
            None
        );
    }

    #[test]
    fn a_modpack_update_brings_the_new_version() {
        let sent = json!({
            "notification_type": "modpack_sync",
            "simple_message": "Bob updated Alpha",
            "updated_by": " Bob ",
            "modpack": {
                "name": "Alpha",
                "minecraft_version": "1.21.1",
                "mod_loader": "Fabric",
                "mods": "[]",
                "owners": [],
                "last_synced": 7,
                "modpack_id": "pack-1",
            },
        });
        let Body::ModpackUpdate { text, by, modpack } = body(None, sent) else {
            panic!("an update");
        };
        assert_eq!(text, "Bob updated Alpha");
        assert_eq!(by.as_deref(), Some("bob"));
        assert_eq!(modpack.unwrap().modpack_id, "pack-1");

        let unread = json!({ "simple_message": "Updated", "modpack": { "name": "Alpha" } });
        assert!(matches!(
            body(Some("modpack_sync"), unread),
            Body::ModpackUpdate { modpack: None, by: None, text } if text == "Updated"
        ));
    }

    #[test]
    fn an_update_is_for_whoever_didnt_make_it_and_wants_to_know() {
        assert!(update(Some("bob")).is_for(&alice(), true));
        assert!(!update(Some("bob")).is_for(&alice(), false));
        assert!(!update(Some(" ALICE ")).is_for(&alice(), true));
        assert!(update(Some("bob")).is_for(&Reader::Known(Vec::new()), true));
        // Until the account is known, an update by someone might be its own.
        assert!(!update(Some("bob")).is_for(&Reader::Checking, true));
        for nobody in [None, Some("")] {
            assert!(update(nobody).is_for(&Reader::Checking, true));
        }
    }

    #[test]
    fn a_reader_goes_by_name_and_login() {
        let account = AccountInfo {
            id: "1".into(),
            name: " Alex ".into(),
            email: String::new(),
            quadrant_sync_limit: 0,
            quadrant_share_limit: 0,
            login: "alex99".into(),
            notifications: Vec::new(),
            can_upload_mods: false,
            features: Vec::new(),
        };
        assert_eq!(
            Reader::from(&account),
            Reader::Known(vec!["alex".into(), "alex99".into()])
        );
    }
}
