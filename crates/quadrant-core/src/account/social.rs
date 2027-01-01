//! The account's friends, the requests and the people it blocked. Everything
//! here fails with [`ErrorCode::SocialUnavailable`] for an account that doesn't
//! have them.

use chrono::{DateTime, Utc};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::client::AccountClient;
use crate::{Result, error::ErrorCode, models::Person, ports::SecretStore};

const FRIENDS: &str = "social/friends";
const BLOCKS: &str = "social/blocks";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Friends {
    /// How many the account may have.
    pub limit: usize,
    pub friends: Vec<Friend>,
    /// Those who ask the account.
    pub incoming: Vec<Acquaintance>,
    /// Those whom the account asked.
    pub outgoing: Vec<Acquaintance>,
    pub blocked: Vec<Acquaintance>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Friend {
    /// The friendship's.
    pub id: String,
    pub person: Person,
    pub since: DateTime<Utc>,
    /// The world of theirs that the account can ask to join. `None` too while
    /// the account can't play together.
    #[serde(default)]
    pub playing: Option<Playing>,
}

/// Somebody who isn't a friend.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Acquaintance {
    /// The request's or the block's.
    pub id: String,
    pub person: Person,
    pub created_at: DateTime<Utc>,
}

/// A world that is open for friends.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Playing {
    pub session_id: String,
    pub world_name: String,
    pub minecraft_version: String,
    pub loader: String,
    /// `None` for a game without a modpack.
    pub pack_name: Option<String>,
    pub mod_count: u32,
}

/// What asking somebody came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asked {
    /// They have to accept it.
    Requested,
    /// They had asked as well.
    Friends,
}

/// Whom to block.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToBlock {
    /// The one in this friendship or request, whatever their name is by now.
    FriendId(String),
    /// By their username. A variant of that name makes CodeQL take whatever is
    /// logged for one.
    #[serde(rename = "username")]
    Named(String),
}

#[derive(Deserialize)]
struct Answer {
    state: Asked,
}

impl<S: SecretStore> AccountClient<S> {
    pub async fn friends(&self) -> Result<Friends> {
        let unknown = ErrorCode::SocialUnavailable;
        self.ask(Method::GET, FRIENDS, unknown, |request| request)
            .await
    }

    /// Somebody who blocked the account looks as if the request waited.
    pub async fn add_friend(&self, username: &str) -> Result<Asked> {
        let body = json!({ "username": username.trim() });
        let unknown = ErrorCode::SocialUnavailable;
        let answer: Answer = self
            .ask(Method::POST, FRIENDS, unknown, |request| {
                request.json(&body)
            })
            .await?;
        Ok(answer.state)
    }

    /// Accepts the request with this id.
    pub async fn accept_friend(&self, id: &str) -> Result<()> {
        let path = format!("{FRIENDS}/{id}/accept");
        let unknown = ErrorCode::SocialUnavailable;
        self.ask::<Answer>(Method::POST, &path, unknown, |request| request)
            .await?;
        Ok(())
    }

    /// Ends the friendship, declines the request or takes it back.
    pub async fn remove_friend(&self, id: &str) -> Result<()> {
        self.delete(&format!("{FRIENDS}/{id}")).await
    }

    /// Ends a friendship or request with them too. They aren't told.
    pub async fn block(&self, who: &ToBlock) -> Result<()> {
        let unknown = ErrorCode::SocialUnavailable;
        self.ask::<Value>(Method::POST, BLOCKS, unknown, |request| request.json(who))
            .await?;
        Ok(())
    }

    pub async fn unblock(&self, id: &str) -> Result<()> {
        self.delete(&format!("{BLOCKS}/{id}")).await
    }

    async fn delete(&self, path: &str) -> Result<()> {
        let unknown = ErrorCode::SocialUnavailable;
        self.tell(Method::DELETE, path, unknown, |request| request)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use httpmock::Method::{DELETE, GET, POST};

    use super::*;
    use crate::account::client::testing::{Api, MemorySecrets, client};

    fn sam() -> Value {
        json!({ "username": "sam", "display_name": "Sam" })
    }

    #[tokio::test]
    async fn friends_come_with_what_they_play() {
        let server = Api::start();
        server.mock(|when, then| {
            when.method(GET)
                .path("/social/friends")
                .header("authorization", "Bearer access");
            let at = "2027-01-01T10:00:00.123456+00:00";
            let other = |id: &str| json!([{ "id": id, "person": sam(), "created_at": at }]);
            then.status(200).json_body(json!({
                "limit": 200,
                "friends": [
                    { "id": "f1", "person": sam(), "since": at, "playing": {
                        "session_id": "s", "world_name": "Home", "minecraft_version": "1.21.1",
                        "loader": "Fabric", "pack_name": null, "mod_count": 3,
                    } },
                    { "id": "f2", "person": sam(), "since": at, "playing": null },
                ],
                "incoming": other("in"), "outgoing": other("out"), "blocked": other("no"),
            }));
        });
        let friends = client(&MemorySecrets::signed_in()).friends().await.unwrap();
        assert_eq!(friends.friends[0].playing.as_ref().unwrap().mod_count, 3);
        assert_eq!(friends.friends[1].playing, None);
        let ids = [friends.incoming, friends.outgoing, friends.blocked].map(|it| it[0].id.clone());
        assert_eq!(ids, ["in", "out", "no"]);
    }

    #[tokio::test]
    async fn people_are_asked_answered_and_blocked() {
        let server = Api::start();
        let named = |path: &'static str, answer: Value| {
            server.mock(|when, then| {
                when.method(POST)
                    .path(path)
                    .json_body(json!({ "username": "sam" }));
                then.status(200).json_body(answer);
            })
        };
        let add = named(
            "/social/friends",
            json!({ "id": "f", "state": "requested" }),
        );
        let block = named("/social/blocks", json!({ "id": "b" }));
        let block_friend = server.mock(|when, then| {
            when.method(POST)
                .path("/social/blocks")
                .json_body(json!({ "friend_id": "f" }));
            then.status(200).json_body(json!({ "id": "c" }));
        });
        let accept = server.mock(|when, then| {
            when.method(POST).path("/social/friends/f/accept");
            then.status(200)
                .json_body(json!({ "id": "f", "state": "friends" }));
        });
        let gone = ["/social/friends/f", "/social/blocks/b"].map(|path| {
            server.mock(|when, then| {
                when.method(DELETE).path(path);
                then.status(204);
            })
        });
        let client = client(&MemorySecrets::signed_in());

        assert_eq!(client.add_friend(" sam ").await.unwrap(), Asked::Requested);
        client.accept_friend("f").await.unwrap();
        client.remove_friend("f").await.unwrap();
        client.block(&ToBlock::Named("sam".into())).await.unwrap();
        client.block(&ToBlock::FriendId("f".into())).await.unwrap();
        client.unblock("b").await.unwrap();
        for mock in [&add, &block, &block_friend, &accept]
            .into_iter()
            .chain(&gone)
        {
            mock.assert();
        }
    }

    #[tokio::test]
    async fn a_refusal_is_told_by_its_code() {
        let server = Api::start();
        let client = client(&MemorySecrets::signed_in());
        for (status, name, expected) in [
            (
                403,
                Some("social_not_available"),
                Some(ErrorCode::SocialUnavailable),
            ),
            (
                404,
                Some("account_not_found"),
                Some(ErrorCode::PersonMissing),
            ),
            (
                409,
                Some("person_blocked_by_you"),
                Some(ErrorCode::PersonBlocked),
            ),
            (404, None, Some(ErrorCode::SocialUnavailable)),
            (429, None, Some(ErrorCode::RateLimited)),
            (503, None, Some(ErrorCode::Server)),
            (400, Some("from_the_future"), None),
        ] {
            let mut mock = server.mock(|when, then| {
                when.method(POST).path("/social/friends");
                let then = then.status(status).body("The server's words");
                if let Some(name) = name {
                    then.header("X-Quadrant-Error-Code", name);
                }
            });
            let error = client.add_friend("sam").await.unwrap_err();
            assert_eq!(ErrorCode::classify(&error), expected, "{status} {name:?}");
            if expected.is_none() {
                assert_eq!(error.to_string(), "The server's words");
            }
            mock.delete();
        }
    }

    #[tokio::test]
    async fn an_endless_answer_is_given_up() {
        let server = Api::start();
        server.mock(|when, then| {
            when.method(GET).path("/social/friends");
            then.status(200).body(" ".repeat((1 << 20) + 1));
        });
        let error = client(&MemorySecrets::signed_in()).friends().await;
        let code = ErrorCode::classify(&error.unwrap_err());
        assert_eq!(code, Some(ErrorCode::BadResponse));
    }
}
