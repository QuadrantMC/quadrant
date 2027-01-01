//! The friends of the account as they were asked for last, and the changes to
//! them.

use gpui::{App, AppContext as _, Context, Entity, Global, SharedString};
use quadrant_core::{
    account::social::{Asked, Friends, ToBlock},
    events::HostEvent,
};
use quadrant_host::QuadrantHost;

use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::t,
    loadable::{Loadable, Reload},
    ops::{self, InFlight},
    snackbar::{self, SnackbarKind},
};

/// Asks for the friends only once a view wants them.
pub struct FriendList {
    friends: Loadable<Friends>,
    asking: Reload,
    /// Whose they are.
    login: Option<String>,
}

struct GlobalFriendList(Entity<FriendList>);

impl Global for GlobalFriendList {}

impl FriendList {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(list) = cx.try_global::<GlobalFriendList>() {
            return list.0.clone();
        }
        let list = cx.new(Self::new);
        cx.set_global(GlobalFriendList(list.clone()));
        list
    }

    fn new(cx: &mut Context<Self>) -> Self {
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            // A change that the user made here brings them along.
            let is_own = || InFlight::<Op>::is_any(cx, |_| true);
            if matches!(event, HostEvent::FriendsChanged) && !is_own() {
                this.revalidate(cx);
            }
            if matches!(event, HostEvent::AccountChanged) {
                this.start_over_for_another(cx);
            }
        })
        .detach();
        super::observe(cx, |this, cx| {
            if !super::is_shown(cx) {
                this.forget(cx);
            }
        });
        Self {
            friends: Loadable::Idle,
            asking: Reload::default(),
            login: Backend::global(cx).last_login(),
        }
    }

    fn forget(&mut self, cx: &mut Context<Self>) {
        self.friends = Loadable::Idle;
        self.asking = Reload::default();
        cx.notify();
    }

    /// The account also changes when its tokens do, which keeps the friends.
    fn start_over_for_another(&mut self, cx: &mut Context<Self>) {
        let login = Backend::global(cx).last_login();
        if login == self.login {
            return;
        }
        self.login = login;
        let is_wanted = !matches!(self.friends, Loadable::Idle);
        self.forget(cx);
        if is_wanted {
            self.revalidate(cx);
        }
    }

    pub fn friends(&self) -> &Loadable<Friends> {
        &self.friends
    }

    pub fn ready(&self) -> Option<&Friends> {
        match &self.friends {
            Loadable::Ready(friends) => Some(friends),
            _ => None,
        }
    }

    /// Asks for the friends again. Those shown stay until the answer comes, and
    /// if none does.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        if super::is_shown(cx) && self.asking.ask() {
            self.friends.reload();
            self.load(cx);
            cx.notify();
        }
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move { host.friends().await });
        self.asking.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Err(error) if this.ready().is_some() => {
                        log::warn!("Couldn't ask for the friends again: {error:#}");
                    }
                    result => this.friends = Loadable::from_result(result),
                }
                cx.notify();
                if this.asking.landed() {
                    this.load(cx);
                }
            });
        }));
    }

    fn found(&mut self, friends: Friends, cx: &mut Context<Self>) {
        self.asking = Reload::default();
        self.friends = Loadable::Ready(friends);
        cx.notify();
    }

    /// Shows `friends` without asking for them.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn preview(&mut self, friends: Friends, cx: &mut Context<Self>) {
        self.found(friends, cx);
    }
}

/// A change to the friends. All but the first go by the id of the friendship,
/// the request or the block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// By the username.
    Add(String),
    Accept(String),
    /// Ends a friendship, declines a request or takes one back.
    Remove(String),
    Block(String),
    Unblock(String),
}

impl Op {
    fn target(&self) -> &str {
        let (Self::Add(target)
        | Self::Accept(target)
        | Self::Remove(target)
        | Self::Block(target)
        | Self::Unblock(target)) = self;
        target
    }
}

#[derive(Default)]
pub struct Done {
    asked: Option<Asked>,
    /// As they are after it, unless the server didn't say.
    friends: Option<Friends>,
}

impl ops::Op for Op {
    type Done = Done;

    fn waits_for(&self, running: &Self) -> bool {
        self.target() == running.target()
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Done> {
        let mut done = Done::default();
        match self {
            Self::Add(username) => done.asked = Some(host.add_friend(&username).await?),
            Self::Accept(id) => host.accept_friend(&id).await?,
            Self::Remove(id) => host.remove_friend(&id).await?,
            Self::Block(id) => host.block(&ToBlock::FriendId(id)).await?,
            Self::Unblock(id) => host.unblock(&id).await?,
        }
        done.friends = host.friends().await.ok();
        Ok(done)
    }

    fn ended(&self, result: &Result<Done, SharedString>, cx: &mut App) {
        let list = FriendList::global(cx);
        list.update(cx, |list, cx| match result {
            Ok(Done {
                friends: Some(friends),
                ..
            }) => list.found(friends.clone(), cx),
            _ => list.revalidate(cx),
        });
        let (kind, text) = match result {
            Ok(Done {
                asked: Some(asked), ..
            }) => {
                let said = match asked {
                    Asked::Requested => "friendRequested",
                    Asked::Friends => "friendAdded",
                };
                (SnackbarKind::Success, t(said))
            }
            Ok(_) => return,
            Err(error) => (SnackbarKind::Error, error.clone()),
        };
        snackbar::show(cx, kind, text);
    }
}
