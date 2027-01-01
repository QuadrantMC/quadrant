//! The account's friends. All of it fails with `SocialUnavailable`, without
//! asking the server, while friends aren't shown.

use quadrant_core::{
    Result,
    account::{
        notice::{Body, FriendNotice},
        social::{Asked, Friends, ToBlock},
    },
    error::ErrorCode,
    events::HostEvent,
    ports::{EventSink as _, SettingsStore as _},
};

use crate::{QuadrantHost, keyring::LAST_LOGIN};

impl QuadrantHost {
    /// The friends, the requests and who is blocked, as they are now.
    pub async fn friends(&self) -> Result<Friends> {
        // Not one that comes while the server answers.
        let told = self.inner.notifications.friend_requests();
        let friends = self.social(self.account().friends()).await?;
        let is_over = |id: &String| {
            told.contains(id) && !friends.incoming.iter().any(|request| request.id == *id)
        };
        self.settle_requests(is_over);
        Ok(friends)
    }

    /// Asks somebody to be a friend, by their username.
    pub async fn add_friend(&self, username: &str) -> Result<Asked> {
        self.changing(self.account().add_friend(username)).await
    }

    /// Accepts the request with this id.
    pub async fn accept_friend(&self, id: &str) -> Result<()> {
        self.answered(id, self.account().accept_friend(id)).await
    }

    /// Ends a friendship, declines a request or takes one back.
    pub async fn remove_friend(&self, id: &str) -> Result<()> {
        self.answered(id, self.account().remove_friend(id)).await
    }

    /// Blocks somebody, which ends a friendship or a request with them too. They
    /// aren't told.
    pub async fn block(&self, who: &ToBlock) -> Result<()> {
        let account = self.account();
        let blocks = account.block(who);
        match who {
            ToBlock::FriendId(id) => self.answered(id, blocks).await,
            ToBlock::Username(_) => self.changing(blocks).await,
        }
    }

    /// Ends the block with this id.
    pub async fn unblock(&self, id: &str) -> Result<()> {
        self.changing(self.account().unblock(id)).await
    }

    async fn answered(&self, id: &str, answer: impl Future<Output = Result<()>>) -> Result<()> {
        let answered = self.changing(answer).await;
        // One that is gone needs no answer either.
        let is_gone = |error| ErrorCode::classify(error) == Some(ErrorCode::FriendMissing);
        if answered.is_ok() || answered.as_ref().is_err_and(is_gone) {
            self.settle_requests(|request| request == id);
        }
        answered
    }

    fn settle_requests(&self, is_over: impl Fn(&String) -> bool) {
        self.inner
            .notifications
            .settle(|notice| match &notice.body {
                Body::Friend {
                    about: FriendNotice::Request { friend_id, .. },
                    ..
                } => is_over(friend_id),
                _ => false,
            });
    }

    async fn changing<T>(&self, change: impl Future<Output = Result<T>>) -> Result<T> {
        let changed = self.social(change).await;
        if changed.is_ok() {
            self.inner.events.publish(HostEvent::FriendsChanged);
        }
        changed
    }

    async fn social<T>(&self, asks: impl Future<Output = Result<T>>) -> Result<T> {
        if !self.shows_social() {
            return Err(ErrorCode::SocialUnavailable.into());
        }
        let answer = asks.await;
        if let Err(error) = &answer {
            self.look_at_features_after(error).await;
        }
        answer
    }

    /// Names the last sign-in on this computer. Tokens that are refreshed keep it.
    pub fn last_login(&self) -> Option<String> {
        self.inner.config_store.get(&LAST_LOGIN).ok().flatten()
    }

    /// Finds out what the account has now, if `error` says that it lost
    /// something.
    pub(crate) async fn look_at_features_after(&self, error: &anyhow::Error) {
        let lost = [ErrorCode::SocialUnavailable, ErrorCode::PlayUnavailable];
        if ErrorCode::classify(error).is_some_and(|code| lost.contains(&code))
            && let Err(error) = self.inner.session.account_info().await
        {
            log::warn!("Couldn't ask which features the account has: {error:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use httpmock::Method::{GET, POST};
    use quadrant_core::models::Notification;
    use serde_json::json;
    use tokio::sync::broadcast::Receiver;

    use super::*;
    use crate::testing::{Fixture, notification};

    fn request(id: &str) -> Notification {
        let person = json!({ "username": id, "display_name": id });
        Notification {
            notification_type: Some("friend_request".to_string()),
            resource_id: Some(id.to_string()),
            message: json!({ "friend_id": id, "person": person }).to_string(),
            ..notification(id)
        }
    }

    /// The lists that came so far, and how often the friends changed.
    fn told(events: &mut Receiver<HostEvent>) -> (Vec<Vec<String>>, usize) {
        let mut told = (Vec::new(), 0);
        while let Ok(event) = events.try_recv() {
            match event {
                HostEvent::NotificationsChanged(list) => {
                    told.0
                        .push(list.into_iter().map(|it| it.notification_id).collect());
                }
                HostEvent::FriendsChanged => told.1 += 1,
                _ => {}
            }
        }
        told
    }

    #[tokio::test]
    async fn an_answered_request_leaves_the_notifications() {
        let fixture = Fixture::new();
        fixture.folders.store_tokens("access");
        let accept = fixture.server.mock(|when, then| {
            when.method(POST).path("/social/friends/sam/accept");
            then.status(200)
                .json_body(json!({ "id": "sam", "state": "friends" }));
        });
        let gone = fixture.server.mock(|when, then| {
            when.method(POST).path("/social/friends/kim/accept");
            then.status(404)
                .header("X-Quadrant-Error-Code", "friend_not_found");
        });
        fixture.server.mock(|when, then| {
            when.method(GET).path("/social/friends");
            then.status(200).json_body(json!({
                "limit": 200, "friends": [], "incoming": [], "outgoing": [], "blocked": [],
            }));
        });
        let host = fixture.folders.host_with(&["social"]);
        let mut events = host.subscribe_events();
        let notifications = &host.inner.notifications;
        let requests = ["sam", "kim", "alex"].map(request);
        notifications.take_in(requests.to_vec()).await.unwrap();
        assert_eq!(told(&mut events).1, 1);

        host.accept_friend("sam").await.unwrap();
        let (lists, changes) = told(&mut events);
        assert_eq!((lists.last().unwrap().len(), changes), (2, 1));
        // Taken back meanwhile.
        let error = host.accept_friend("kim").await.unwrap_err();
        assert_eq!(ErrorCode::classify(&error), Some(ErrorCode::FriendMissing));
        assert_eq!(told(&mut events).0, [["alex"]]);
        // Answered on the website.
        host.friends().await.unwrap();
        assert_eq!(told(&mut events).0, [[""; 0]]);
        accept.assert();
        gone.assert();
    }

    #[tokio::test]
    async fn hidden_nothing_is_asked_or_shown() {
        let fixture = Fixture::new();
        fixture.folders.store_tokens("access");
        let any = fixture.server.mock(|when, then| {
            when.path_prefix("/social");
            then.status(500);
        });
        let host = fixture.folders.host_with(&[]);
        let mut events = host.subscribe_events();
        let news = vec![request("sam"), notification("other")];
        host.inner.notifications.take_in(news).await.unwrap();
        assert_eq!(told(&mut events).0, [["other"]]);
        let who = ToBlock::Username("sam".to_string());
        for refused in [
            host.friends().await.map(drop),
            host.add_friend("sam").await.map(drop),
            host.accept_friend("sam").await,
            host.remove_friend("sam").await,
            host.block(&who).await,
            host.unblock("sam").await,
        ] {
            let code = ErrorCode::classify(&refused.unwrap_err());
            assert_eq!(code, Some(ErrorCode::SocialUnavailable));
        }
        any.assert_calls(0);
        assert_eq!(told(&mut events).1, 0);

        // It is turned on, with a request from before.
        fixture.serve_account("access", &["social"]);
        host.get_account_info().await.unwrap();
        assert_eq!(told(&mut events).0.last().unwrap().len(), 2);
    }
}
