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
    ports::EventSink as _,
};

use crate::QuadrantHost;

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
