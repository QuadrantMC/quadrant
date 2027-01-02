//! Playing together: the session of a host, and the way of a guest into it. The
//! API only brings the two together. What they play goes through a tunnel that
//! neither it nor the relay can read.
//!
//! Everything here fails with [`ErrorCode::PlayUnavailable`] or
//! [`ErrorCode::SocialUnavailable`] for an account that can't, and with
//! [`ErrorCode::PlayOver`] once the session is over.
//!
//! The server decides for each host whether the game in their world may go
//! through its relay. Where it may not, the two connect directly or don't play.
//! An API from before that says nothing about it, and means that it may.

use reqwest::{Method, RequestBuilder, StatusCode};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use super::{
    answers::{accepted, bounded},
    client::{AccountClient, ERROR_CODE_HEADER},
};
use crate::{Result, error::ErrorCode, links::PlayCode, models::Person, ports::SecretStore};

const SESSIONS: &str = "play/sessions";
const JOINS: &str = "play/joins";
const LOOK: &str = "play/look";

/// The longest name of a world or modpack the API takes, in characters.
const MAX_NAME: usize = 128;
/// The longest Minecraft version or loader.
const MAX_VERSION: usize = 64;
const MAX_MODS: usize = 10_000;

/// Who can see a session without being invited.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Nobody: it takes an invitation or the code.
    #[default]
    Invited,
    /// Every friend, who still has to be let in.
    Friends,
}

/// What a host tells about their world.
#[derive(Debug, Clone)]
pub struct NewSession {
    /// The public key that guests know the host by, in base64.
    pub host_key: String,
    pub world_name: String,
    pub minecraft_version: String,
    pub loader: String,
    /// `None` for a game without a modpack.
    pub pack_name: Option<String>,
    pub mod_count: usize,
    pub visibility: Visibility,
    /// The id of the host's endpoint for direct connections, made anew for each
    /// session. It is there only if the user agreed to those.
    pub endpoint_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PlaySession {
    pub id: String,
    pub relay: Relay,
    /// The port that is the host's at the relay.
    pub relay_port: u16,
    pub visibility: Visibility,
    pub guests: Vec<Guest>,
    pub max_guests: usize,
    /// Where guests who agreed to direct connections look for this host, who
    /// did too.
    #[serde(default, deserialize_with = "if_readable")]
    pub direct: Option<MeetingPoint>,
    /// Whether the game may go through the relay. It can change during the
    /// session.
    #[serde(default = "yes", deserialize_with = "unless_no")]
    pub relayed: bool,
}

/// Where the tunnels of host and guests meet.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Relay {
    /// `host:port`.
    pub address: String,
    pub public_key: String,
}

/// The iroh relay server over which two find each other who both agreed to
/// connect directly.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MeetingPoint {
    pub relay_url: String,
    /// The server's own certificate, DER in base64.
    pub relay_cert: String,
}

/// A host who agreed to direct connections, as the guest did.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct DirectHost {
    pub endpoint_id: String,
    #[serde(flatten)]
    pub at: MeetingPoint,
}

/// `None` for what this version can't read: there is another way, so it is no
/// reason to fail.
fn if_readable<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    answer: D,
) -> std::result::Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(answer)?).ok())
}

/// Only a clear no is one.
fn unless_no<'de, D: Deserializer<'de>>(answer: D) -> std::result::Result<bool, D::Error> {
    Ok(Value::deserialize(answer)? != Value::Bool(false))
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Guest {
    pub id: String,
    pub person: Person,
    /// The public key they come with, once they joined.
    pub guest_key: Option<String>,
    pub state: GuestState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuestState {
    /// Can come in when they like.
    Invited,
    /// Waits for the host.
    Asking,
    Accepted,
    Refused,
}

/// How a guest knows the session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JoinBy {
    Code(PlayCode),
    /// By its id, for who is invited or can see it.
    Session(String),
}

impl JoinBy {
    fn write(&self, body: &mut Value) {
        match self {
            Self::Code(code) => body["code"] = code.as_str().into(),
            Self::Session(id) => body["session_id"] = id.as_str().into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Join {
    pub id: String,
    pub session_id: String,
    pub state: GuestState,
    pub host: Person,
    pub world_name: String,
    pub minecraft_version: String,
    pub loader: String,
    pub pack_name: Option<String>,
    pub mod_count: u32,
    /// As [`PlaySession::relayed`].
    #[serde(default = "yes", deserialize_with = "unless_no")]
    pub relayed: bool,
    // These three are there once the guest is accepted.
    relay: Option<Relay>,
    relay_port: Option<u16>,
    host_key: Option<String>,
    #[serde(default, deserialize_with = "if_readable")]
    direct: Option<DirectHost>,
}

/// What an accepted guest reaches the host with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    pub relay: Relay,
    pub relay_port: u16,
    pub host_key: String,
    /// Only if both agreed to connect directly.
    pub direct: Option<DirectHost>,
}

impl Join {
    pub fn way(&self) -> Option<Way> {
        Some(Way {
            relay: self.relay.clone()?,
            relay_port: self.relay_port?,
            host_key: self.host_key.clone()?,
            direct: self.direct.clone(),
        })
    }
}

/// `text` as the API takes it: without what it refuses, and not too long. It is
/// `other` when nothing is left.
fn said(text: &str, max: usize, other: &str) -> String {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    let text: String = text.trim().chars().take(max).collect();
    match text.trim_end() {
        "" => other.to_string(),
        text => text.to_string(),
    }
}

impl<S: SecretStore> AccountClient<S> {
    /// Whether the game in the world that is joined `by` this, or in one of the
    /// account's own, may go through the relay. It tells nobody, and is for
    /// asking the right question before anything is opened or joined.
    pub async fn look_at_play(&self, by: Option<&JoinBy>) -> Result<bool> {
        let mut body = json!({});
        if let Some(by) = by {
            by.write(&mut body);
        }
        let build = |request: RequestBuilder| request.json(&body);
        let response = self.send(Method::POST, LOOK, build).await?;
        let is_missing = matches!(
            response.status(),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
        );
        if is_missing && !response.headers().contains_key(ERROR_CODE_HEADER) {
            return Ok(true);
        }
        let response = accepted(LOOK, ErrorCode::PlayUnavailable, response).await?;
        let answer: Value = serde_json::from_slice(&bounded(response).await?).unwrap_or_default();
        Ok(answer["relayed"] != Value::Bool(false))
    }
}

/// For the host.
impl<S: SecretStore> AccountClient<S> {
    /// Opens the account's session, which ends any other it has, and returns the
    /// code that lets somebody ask to join.
    pub async fn open_play_session(&self, new: &NewSession) -> Result<(PlaySession, PlayCode)> {
        #[derive(Deserialize)]
        struct Opened {
            code: String,
            #[serde(flatten)]
            session: PlaySession,
        }
        let mut body = json!({
            "host_key": new.host_key,
            "world_name": said(&new.world_name, MAX_NAME, "World"),
            "minecraft_version": said(&new.minecraft_version, MAX_VERSION, "?"),
            "loader": said(&new.loader, MAX_VERSION, "?"),
            "pack_name": new.pack_name.as_ref().map(|name| said(name, MAX_NAME, "Modpack")),
            "mod_count": new.mod_count.min(MAX_MODS),
            "visibility": new.visibility,
            "without_relay": true,
        });
        if let Some(id) = &new.endpoint_id {
            body["endpoint_id"] = id.as_str().into();
        }
        let opened: Opened = self.play(Method::POST, SESSIONS, Some(&body)).await?;
        Ok((opened.session, code(&opened.code)?))
    }

    /// Says that the host is still there, and hears who the guests are. Without
    /// it for 90 seconds the session is over.
    pub async fn play_session_alive(&self, id: &str) -> Result<PlaySession> {
        let path = format!("{SESSIONS}/{id}/alive");
        self.play(Method::POST, &path, None).await
    }

    pub async fn set_play_visibility(
        &self,
        id: &str,
        visibility: Visibility,
    ) -> Result<PlaySession> {
        let body = json!({ "visibility": visibility });
        let path = format!("{SESSIONS}/{id}");
        self.play(Method::PATCH, &path, Some(&body)).await
    }

    /// A new code, after which the last one leads nowhere.
    pub async fn new_play_code(&self, id: &str) -> Result<PlayCode> {
        #[derive(Deserialize)]
        struct New {
            code: String,
        }
        let path = format!("{SESSIONS}/{id}/code");
        let new: New = self.play(Method::POST, &path, None).await?;
        code(&new.code)
    }

    pub async fn end_play_session(&self, id: &str) -> Result<()> {
        self.leave_play(&format!("{SESSIONS}/{id}")).await
    }

    /// Lets the friend of this friendship in, once they come.
    pub async fn invite_to_play(&self, id: &str, friend_id: &str) -> Result<Guest> {
        let body = json!({ "friend_id": friend_id });
        let path = format!("{SESSIONS}/{id}/invites");
        self.play(Method::POST, &path, Some(&body)).await
    }

    /// Somebody who was refused and is accepted after all has to join again.
    pub async fn answer_play_guest(&self, id: &str, guest_id: &str, accept: bool) -> Result<Guest> {
        let body = json!({ "accept": accept });
        let path = format!("{SESSIONS}/{id}/guests/{guest_id}");
        self.play(Method::POST, &path, Some(&body)).await
    }

    /// Takes them out, and refuses them from then on.
    pub async fn remove_play_guest(&self, id: &str, guest_id: &str) -> Result<()> {
        self.leave_play(&format!("{SESSIONS}/{id}/guests/{guest_id}"))
            .await
    }

    async fn play<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> Result<T> {
        let build = |request: RequestBuilder| match body {
            Some(body) => request.json(body),
            None => request,
        };
        self.ask(method, path, ErrorCode::PlayUnavailable, build)
            .await
    }

    async fn leave_play(&self, path: &str) -> Result<()> {
        let unknown = ErrorCode::PlayUnavailable;
        self.tell(Method::DELETE, path, unknown, |request| request)
            .await?;
        Ok(())
    }
}

/// For the guest.
impl<S: SecretStore> AccountClient<S> {
    /// Joins with a public key in base64. Somebody invited is accepted at once,
    /// everybody else waits for the host. `endpoint_id` is that of the guest's
    /// endpoint for direct connections, if the user agreed to those. Another
    /// key needs another one.
    pub async fn join_play(
        &self,
        guest_key: &str,
        endpoint_id: Option<&str>,
        by: &JoinBy,
    ) -> Result<Join> {
        let mut body = json!({ "guest_key": guest_key, "without_relay": true });
        if let Some(id) = endpoint_id {
            body["endpoint_id"] = id.into();
        }
        by.write(&mut body);
        self.play(Method::POST, JOINS, Some(&body)).await
    }

    pub async fn play_join(&self, id: &str) -> Result<Join> {
        self.play(Method::GET, &format!("{JOINS}/{id}"), None).await
    }

    /// Leaves, stops asking or declines an invitation.
    pub async fn leave_play_join(&self, id: &str) -> Result<()> {
        self.leave_play(&format!("{JOINS}/{id}")).await
    }
}

fn code(code: &str) -> Result<PlayCode> {
    Ok(PlayCode::parse(code).ok_or(ErrorCode::BadResponse)?)
}

#[cfg(test)]
mod tests {
    use httpmock::Method::{DELETE, GET, PATCH, POST};

    use super::*;
    use crate::account::client::testing::{Api, MemorySecrets, client};

    fn session() -> Value {
        json!({
            "id": "s",
            "relay": { "address": "relay.example.com:7780", "public_key": "key" },
            "relay_port": 20001,
            "visibility": "invited",
            "guests": [{
                "id": "g", "state": "asking", "guest_key": null,
                "person": { "username": "sam", "display_name": "Sam" },
            }],
            "max_guests": 8,
        })
    }

    #[tokio::test]
    async fn a_session_is_opened_with_what_the_api_takes() {
        let server = Api::start();
        let opens = server.mock(|when, then| {
            when.method(POST).path("/play/sessions").json_body(json!({
                "host_key": "host", "world_name": "é".repeat(128), "minecraft_version": "1.21.1",
                "loader": "Fabric", "pack_name": "Modpack", "mod_count": 10000,
                "visibility": "friends", "without_relay": true,
            }));
            let mut opened = session();
            opened["code"] = "01ABCDEFGH".into();
            then.status(201).json_body(opened);
        });
        let new = NewSession {
            host_key: "host".into(),
            world_name: format!("\n{}", "é".repeat(200)),
            minecraft_version: "1.21.1".into(),
            loader: "Fabric".into(),
            pack_name: Some("\u{0}".into()),
            mod_count: 20_000,
            visibility: Visibility::Friends,
            endpoint_id: None,
        };
        let client = client(&MemorySecrets::signed_in());
        let (opened, code) = client.open_play_session(&new).await.unwrap();
        opens.assert();
        assert_eq!((opened.direct, opened.relayed), (None, true));
        assert_eq!(code.as_str(), "01ABCDEFGH");
        assert_eq!((opened.relay_port, opened.max_guests), (20001, 8));
        assert_eq!(opened.guests[0].state, GuestState::Asking);
    }

    #[tokio::test]
    async fn the_host_says_who_comes_in() {
        let server = Api::start();
        let guest = |state: &str| {
            let mut guest = session()["guests"][0].clone();
            guest["state"] = state.into();
            guest
        };
        let mocks = [
            server.mock(|when, then| {
                when.method(POST).path("/play/sessions/s/alive");
                then.status(200).json_body(session());
            }),
            server.mock(|when, then| {
                when.method(PATCH)
                    .path("/play/sessions/s")
                    .json_body(json!({ "visibility": "invited" }));
                then.status(200).json_body(session());
            }),
            server.mock(|when, then| {
                when.method(POST).path("/play/sessions/s/code");
                then.status(200).json_body(json!({ "code": "0000000000" }));
            }),
            server.mock(|when, then| {
                when.method(POST)
                    .path("/play/sessions/s/invites")
                    .json_body(json!({ "friend_id": "f" }));
                then.status(200).json_body(guest("invited"));
            }),
            server.mock(|when, then| {
                when.method(POST)
                    .path("/play/sessions/s/guests/g")
                    .json_body(json!({ "accept": true }));
                then.status(200).json_body(guest("accepted"));
            }),
            server.mock(|when, then| {
                when.method(DELETE).path("/play/sessions/s/guests/g");
                then.status(204);
            }),
            server.mock(|when, then| {
                when.method(DELETE).path("/play/sessions/s");
                then.status(204);
            }),
        ];
        let client = client(&MemorySecrets::signed_in());
        client.play_session_alive("s").await.unwrap();
        let invited = Visibility::Invited;
        client.set_play_visibility("s", invited).await.unwrap();
        let code = client.new_play_code("s").await.unwrap();
        assert_eq!(code.as_str(), "0000000000");
        let invited = client.invite_to_play("s", "f").await.unwrap();
        assert_eq!(invited.state, GuestState::Invited);
        let accepted = client.answer_play_guest("s", "g", true).await.unwrap();
        assert_eq!(accepted.state, GuestState::Accepted);
        client.remove_play_guest("s", "g").await.unwrap();
        client.end_play_session("s").await.unwrap();
        mocks.iter().for_each(|mock| mock.assert());
    }

    #[tokio::test]
    async fn a_guest_learns_the_way_once_they_are_accepted() {
        let server = Api::start();
        let join = |state: &str, way: Value| {
            let mut join = json!({
                "id": "g", "session_id": "s", "state": state,
                "host": { "username": "sam", "display_name": "Sam" },
                "world_name": "Home", "minecraft_version": "1.21.1", "loader": "Fabric",
                "pack_name": "Pack", "mod_count": 3,
                "relay": null, "relay_port": null, "host_key": null,
            });
            join.as_object_mut()
                .unwrap()
                .extend(way.as_object().unwrap().clone());
            join
        };
        for by in [
            json!({ "guest_key": "me", "without_relay": true, "code": "01ABCDEFGH" }),
            json!({ "guest_key": "me", "without_relay": true, "session_id": "s" }),
        ] {
            server.mock(|when, then| {
                when.method(POST).path("/play/joins").json_body(by);
                then.status(200).json_body(join("asking", json!({})));
            });
        }
        server.mock(|when, then| {
            when.method(GET).path("/play/joins/g");
            let way = json!({
                "relay": session()["relay"], "relay_port": 20001, "host_key": "host",
            });
            then.status(200).json_body(join("accepted", way));
        });
        server.mock(|when, then| {
            when.method(DELETE).path("/play/joins/g");
            then.status(404)
                .header("X-Quadrant-Error-Code", "play_session_not_found")
                .body("Over");
        });
        let client = client(&MemorySecrets::signed_in());
        let code = PlayCode::parse("01ABC-DEFGH").unwrap();
        for by in [JoinBy::Code(code), JoinBy::Session("s".into())] {
            let asked = client.join_play("me", None, &by).await.unwrap();
            assert_eq!((asked.state, asked.way()), (GuestState::Asking, None));
        }
        let way = client.play_join("g").await.unwrap().way().unwrap();
        assert_eq!((way.relay_port, way.host_key.as_str()), (20001, "host"));
        assert_eq!(way.direct, None);
        let over = client.leave_play_join("g").await.unwrap_err();
        assert_eq!(ErrorCode::classify(&over), Some(ErrorCode::PlayOver));
    }

    #[tokio::test]
    async fn who_agrees_says_so_with_an_id_and_hears_of_the_other() {
        let server = Api::start();
        let at = json!({ "relay_url": "https://relay.example.com:7780", "relay_cert": "AAAA" });
        server.mock(|when, then| {
            when.method(POST)
                .path("/play/sessions")
                .json_body_includes(r#"{ "endpoint_id": "mine" }"#);
            let mut opened = session();
            opened["code"] = "01ABCDEFGH".into();
            opened["direct"] = at.clone();
            then.status(201).json_body(opened);
        });
        server.mock(|when, then| {
            when.method(POST).path("/play/joins").json_body(json!({
                "guest_key": "me", "without_relay": true, "endpoint_id": "mine",
                "session_id": "s",
            }));
            let mut direct = at.clone();
            direct["endpoint_id"] = "theirs".into();
            then.status(200).json_body(json!({
                "id": "g", "session_id": "s", "state": "accepted",
                "host": { "username": "sam", "display_name": "Sam" },
                "world_name": "Home", "minecraft_version": "1.21.1", "loader": "Fabric",
                "pack_name": null, "mod_count": 0, "relay": session()["relay"],
                "relay_port": 20001, "host_key": "host", "direct": direct,
            }));
        });
        let new = NewSession {
            host_key: "host".into(),
            world_name: "Home".into(),
            minecraft_version: "1.21.1".into(),
            loader: "Fabric".into(),
            pack_name: None,
            mod_count: 0,
            visibility: Visibility::Invited,
            endpoint_id: Some("mine".into()),
        };
        let client = client(&MemorySecrets::signed_in());
        let at = MeetingPoint {
            relay_url: "https://relay.example.com:7780".into(),
            relay_cert: "AAAA".into(),
        };
        let (opened, _) = client.open_play_session(&new).await.unwrap();
        assert_eq!(opened.direct, Some(at.clone()));
        let by = JoinBy::Session("s".into());
        let join = client.join_play("me", Some("mine"), &by).await.unwrap();
        let host = DirectHost {
            endpoint_id: "theirs".into(),
            at,
        };
        assert_eq!(join.way().unwrap().direct, Some(host));
    }

    #[test]
    fn what_cant_be_read_of_a_direct_way_is_none() {
        for direct in [
            Value::Null,
            json!("later"),
            json!({ "relay_url": "https://relay.example.com:7780" }),
            json!({ "relay_url": 1, "relay_cert": "AAAA" }),
        ] {
            let mut answer = session();
            answer["direct"] = direct;
            let read: PlaySession = serde_json::from_value(answer).unwrap();
            assert_eq!(read.direct, None);
        }
    }

    #[test]
    fn only_a_clear_no_keeps_the_game_off_the_relay() {
        let read = |relayed: Option<Value>| {
            let mut answer = session();
            answer["relayed"] = relayed.unwrap_or_default();
            serde_json::from_value::<PlaySession>(answer)
                .unwrap()
                .relayed
        };
        assert!(!read(Some(false.into())));
        for other in [None, Some(true.into()), Some("no".into()), Some(0.into())] {
            assert!(read(other.clone()), "{other:?}");
        }
    }

    #[tokio::test]
    async fn a_look_says_whether_the_relay_may_carry_the_game() {
        let server = Api::start();
        for (body, answer) in [
            (json!({}), json!({ "relayed": false })),
            (json!({ "code": "01ABCDEFGH" }), json!({ "relayed": true })),
            (json!({ "session_id": "s" }), json!({ "relayed": false })),
            (json!({ "session_id": "later" }), json!({ "relay": 1 })),
        ] {
            server.mock(|when, then| {
                when.method(POST).path("/play/look").json_body(body);
                then.status(200).json_body(answer);
            });
        }
        let client = client(&MemorySecrets::signed_in());
        let code = JoinBy::Code(PlayCode::parse("01ABC-DEFGH").unwrap());
        let session = |id: &str| JoinBy::Session(id.into());
        for (by, relayed) in [
            (None, false),
            (Some(code), true),
            (Some(session("s")), false),
            (Some(session("later")), true),
        ] {
            let looked = client.look_at_play(by.as_ref()).await.unwrap();
            assert_eq!(looked, relayed, "{by:?}");
        }
    }

    #[tokio::test]
    async fn an_api_without_the_look_has_a_relay_for_everybody() {
        for (status, named, expected) in [
            (404, None, Ok(true)),
            (405, None, Ok(true)),
            (
                404,
                Some("play_code_unknown"),
                Err(ErrorCode::PlayCodeUnknown),
            ),
            (
                403,
                Some("p2p_not_available"),
                Err(ErrorCode::PlayUnavailable),
            ),
            (429, None, Err(ErrorCode::RateLimited)),
        ] {
            let server = Api::start();
            server.mock(|when, then| {
                when.method(POST).path("/play/look");
                match named {
                    Some(name) => then.status(status).header("X-Quadrant-Error-Code", name),
                    None => then.status(status),
                };
            });
            let client = client(&MemorySecrets::signed_in());
            let looked = client.look_at_play(None).await;
            let looked = looked.map_err(|error| ErrorCode::classify(&error).unwrap());
            assert_eq!(looked, expected, "{status} {named:?}");
        }
    }

    #[tokio::test]
    async fn a_world_that_needs_a_direct_way_says_so() {
        let server = Api::start();
        server.mock(|when, then| {
            when.method(POST).path("/play/joins");
            then.status(409)
                .header("X-Quadrant-Error-Code", "play_direct_only")
                .body("This world only works with direct connections");
        });
        let client = client(&MemorySecrets::signed_in());
        let by = JoinBy::Session("s".into());
        let refused = client.join_play("me", None, &by).await.unwrap_err();
        let code = ErrorCode::classify(&refused);
        assert_eq!(code, Some(ErrorCode::PlayDirectOnly));
    }
}
