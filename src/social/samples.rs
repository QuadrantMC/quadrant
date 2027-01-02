//! Made-up friends and worlds for tests and pictures.

use quadrant_core::{account::social::Friends, models::Notification};
use serde_json::{Value, json};

fn person(username: &str, display_name: &str) -> Value {
    json!({ "username": username, "display_name": display_name })
}

/// Sam plays, Ada asks, Kim was asked and Max is blocked.
pub fn friends() -> Friends {
    let at = "2026-12-24T18:00:00Z";
    let other = |id: &str, person: Value| json!({ "id": id, "person": person, "created_at": at });
    serde_json::from_value(json!({
        "limit": 200,
        "friends": [
            { "id": "f-dana", "person": person("dana", "Dana"), "since": at },
            { "id": "f-sam", "person": person("sam", "Sam"), "since": at, "playing": {
                "session_id": "s-sam", "world_name": "Isles", "minecraft_version": "1.21.1",
                "loader": "Fabric", "pack_name": "Isles Pack", "mod_count": 42,
            } },
            { "id": "f-olena", "person": person("olena.k", "Olena Kovalenko"), "since": at },
        ],
        "incoming": [other("r-ada", person("ada", "Ada"))],
        "outgoing": [other("r-kim", person("kim", "Kim"))],
        "blocked": [other("b-max", person("max", "Max"))],
    }))
    .expect("the sample friends")
}

pub fn no_friends() -> Friends {
    Friends {
        limit: 200,
        friends: Vec::new(),
        incoming: Vec::new(),
        outgoing: Vec::new(),
        blocked: Vec::new(),
    }
}

/// One of every kind about friends and their worlds, the newest first, with the
/// kind as its id.
pub fn notifications() -> Vec<Notification> {
    let (sam, ada) = (person("sam", "Sam"), person("ada", "Ada"));
    let kinds = [
        (
            "friend_request",
            json!({ "friend_id": "r-ada", "person": ada }),
        ),
        (
            "play_invite",
            json!({ "session_id": "s-sam", "guest_id": "g-me", "person": sam, "world_name": "Isles" }),
        ),
        (
            "play_join_request",
            json!({ "session_id": "s-me", "guest_id": "g-ada", "person": ada }),
        ),
        (
            "friend_accepted",
            json!({ "friend_id": "f-sam", "person": sam }),
        ),
        (
            "play_guest_joined",
            json!({ "session_id": "s-me", "guest_id": "g-sam", "person": sam }),
        ),
        (
            "play_join_answer",
            json!({ "session_id": "s-sam", "accepted": true }),
        ),
    ];
    let newest_first = (0..kinds.len() as i64).rev();
    let notices = kinds.into_iter().zip(newest_first);
    notices
        .map(|((kind, mut message), at)| {
            message["notification_type"] = kind.into();
            message["simple_message"] = "What the server says".into();
            Notification {
                notification_id: kind.into(),
                user_id: "u1".into(),
                notification_type: Some(kind.into()),
                resource_id: None,
                message: message.to_string(),
                created_at: String::new(),
                created_at_unix: at,
                read: false,
            }
        })
        .collect()
}

#[cfg(feature = "launcher")]
pub use playing::*;

#[cfg(feature = "launcher")]
mod playing {
    use quadrant_core::{
        account::play::Visibility,
        links::PlayCode,
        models::{InstalledModpack, ModLoader},
    };
    use quadrant_host::play_together::{
        hosting::{HostStep, Hosting, OpenSession},
        joining::{JoinStep, Joining, PackHere, Plan, PlannedPack},
        worlds::OpenWorld,
    };

    use super::*;

    pub fn world(instance: &str) -> OpenWorld {
        OpenWorld {
            instance: instance.into(),
            name: "Isles".into(),
            port: 50_000,
        }
    }

    /// Dana asks, Sam is in, Kim is invited and Max was refused.
    pub fn open_session() -> OpenSession {
        let guest = |id: &str, name: &str, state: &str| {
            let person = person(&name.to_lowercase(), name);
            json!({ "id": id, "person": person, "guest_key": null, "state": state })
        };
        let guests = json!([
            guest("g-max", "Max", "refused"),
            guest("g-kim", "Kim", "invited"),
            guest("g-sam", "Sam", "accepted"),
            guest("g-dana", "Dana", "asking"),
        ]);
        OpenSession {
            code: PlayCode::parse("K7QM2XW9RT").expect("the sample code"),
            visibility: Visibility::Invited,
            guests: serde_json::from_value(guests).expect("the sample guests"),
            max_guests: 8,
            is_connected: true,
            relayed: true,
        }
    }

    pub fn hosting(instance: &str, step: HostStep) -> Hosting {
        Hosting {
            world: world(instance),
            step,
        }
    }

    /// On the way into Sam's world.
    pub fn joining(step: JoinStep) -> Joining {
        let world = json!({
            "id": "j-sam", "session_id": "s-sam", "state": "accepted",
            "host": person("sam", "Sam"), "world_name": "Isles",
            "minecraft_version": "1.21.1", "loader": "Fabric",
            "pack_name": "Isles Pack", "mod_count": 42,
        });
        Joining {
            world: Some(serde_json::from_value(world).expect("the sample world")),
            step,
            address: None,
            way: None,
        }
    }

    pub fn plan(here: PackHere) -> Plan {
        let contents: InstalledModpack = serde_json::from_value(json!({
            "name": "Isles Pack", "version": "1.21.1", "modLoader": "Fabric", "mods": [],
        }))
        .expect("the sample modpack");
        Plan {
            minecraft_version: "1.21.1".into(),
            loader: Some((ModLoader::Fabric, "0.16.5".into())),
            modpack: Some(PlannedPack { contents, here }),
            instance: None,
            only_on_host: Vec::new(),
        }
    }
}
