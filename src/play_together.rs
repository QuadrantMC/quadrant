//! Playing in one world with friends (feature `launcher`): the worlds that are
//! open on this computer, the one that friends are let into, and the one of a
//! friend that the user is on the way to or in. The host has them; the views read
//! [`Together`]. [`host`] and [`guest`] are the two dialogs about it.

use std::{mem::discriminant, time::Duration};

use gpui::{App, AppContext as _, ClipboardItem, Context, Entity, Global, SharedString, Window};
use gpui_component::dialog::DialogId;
use quadrant_core::{
    account::play::{JoinBy, Visibility},
    error::ErrorCode,
    events::{HostEvent, PlayTogetherChange, Progress},
};
use quadrant_host::{
    QuadrantHost,
    launcher::PlayOptions,
    play_together::{
        hosting::{HostStep, Hosting},
        joining::{JoinStep, Joining},
        worlds::OpenWorld,
    },
};
use tokio::sync::broadcast::{Receiver, error::RecvError};

use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::{describe, t, t_with},
    instances::Outcome,
    ops,
    snackbar::{self, Action, Snack, SnackbarKind},
};

pub mod guest;
pub mod host;

#[cfg(test)]
mod tests;

#[derive(Default)]
pub struct Together {
    worlds: Vec<OpenWorld>,
    hosting: Option<Hosting>,
    joining: Option<Joining>,
    /// How far the modpack for the friend's world is.
    installed: Option<Progress>,
    /// How the user came to that world, to try it again.
    joined_by: Option<JoinBy>,
    /// The dialog about that world, while it is open.
    guest_dialog: Option<DialogId>,
}

struct GlobalTogether(Entity<Together>);

impl Global for GlobalTogether {}

impl Together {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(together) = cx.try_global::<GlobalTogether>() {
            return together.0.clone();
        }
        let together = cx.new(|cx| {
            cx.subscribe(&HostEvents::global(cx), Self::receive)
                .detach();
            let mut this = Self::default();
            this.read(cx);
            this
        });
        cx.set_global(GlobalTogether(together.clone()));
        together
    }

    fn receive(&mut self, _: Entity<HostEvents>, event: &HostEvent, cx: &mut Context<Self>) {
        let HostEvent::ModpackDownloadProgress { modpack, progress } = event else {
            return;
        };
        if let Some(JoinStep::Installing(plan)) = self.step()
            && plan
                .modpack
                .as_ref()
                .is_some_and(|pack| pack.contents.name == *modpack)
        {
            self.installed = Some(*progress);
            cx.notify();
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        (self.worlds, self.hosting, self.joining) = Backend::global(cx).play_together();
        if !matches!(self.step(), Some(JoinStep::Installing(_))) {
            self.installed = None;
        }
        cx.notify();
    }

    pub fn worlds(&self) -> &[OpenWorld] {
        &self.worlds
    }

    /// The world that is open in the game of this instance.
    pub fn world_of(&self, instance: &str) -> Option<&OpenWorld> {
        self.worlds.iter().find(|world| world.instance == instance)
    }

    /// The world that friends are let into, or were until something went wrong.
    pub fn hosting(&self) -> Option<&Hosting> {
        self.hosting.as_ref()
    }

    /// Whether friends are let into the world of this instance now, or soon.
    pub fn hosts(&self, instance: &str) -> bool {
        self.hosting.as_ref().is_some_and(|hosting| {
            hosting.world.instance == instance && !matches!(hosting.step, HostStep::Ended(_))
        })
    }

    pub fn joining(&self) -> Option<&Joining> {
        self.joining.as_ref()
    }

    fn step(&self) -> Option<&JoinStep> {
        self.joining.as_ref().map(|joining| &joining.step)
    }

    /// Shows these as if the host had them.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn preview(
        &mut self,
        worlds: Vec<OpenWorld>,
        hosting: Option<Hosting>,
        joining: Option<Joining>,
        cx: &mut Context<Self>,
    ) {
        (self.worlds, self.hosting, self.joining) = (worlds, hosting, joining);
        cx.notify();
    }

    #[cfg(feature = "screenshot")]
    pub fn preview_installed(&mut self, installed: Progress, cx: &mut Context<Self>) {
        self.installed = Some(installed);
        cx.notify();
    }
}

/// Takes over what the host says now.
pub fn follow_host(cx: &mut App) {
    if let Some(together) = cx.try_global::<GlobalTogether>() {
        let together = together.0.clone();
        together.update(cx, Together::read);
    }
}

/// Takes over what the host reported, and tells the user what no dialog shows.
pub fn heard(change: &PlayTogetherChange, cx: &mut App) {
    let together = Together::global(cx);
    let (hosted, played) = together.update(cx, |this, cx| {
        let before = (
            matches!(&this.hosting, Some(it) if matches!(it.step, HostStep::Open(_))),
            matches!(this.step(), Some(JoinStep::Playing { .. })),
        );
        this.read(cx);
        before
    });
    let this = together.read(cx);
    let ended = match change {
        PlayTogetherChange::WorldOpened { instance } => {
            if let Some(world) = this.world_of(instance).filter(|_| !this.hosts(instance)) {
                offer(world.clone(), cx);
            }
            return;
        }
        PlayTogetherChange::WorldClosed { .. } => return,
        PlayTogetherChange::Hosting => match &this.hosting {
            Some(hosting) if hosted => match &hosting.step {
                // The user closed it themselves.
                HostStep::Ended(ErrorCode::WorldNotOpen) => None,
                HostStep::Ended(why) => Some(*why),
                _ => None,
            },
            _ => None,
        },
        PlayTogetherChange::Joining => match this.step() {
            Some(JoinStep::Ended(why)) if played => Some(*why),
            _ => None,
        },
    };
    if let Some(why) = ended {
        snackbar::present(cx, snackbar::warning(describe(why.into())));
    }
}

/// Offers to let friends into a world that was just opened. It stays for a
/// while, since the user is in the game at that moment.
pub fn offer(world: OpenWorld, cx: &mut App) {
    let snack = Snack {
        kind: SnackbarKind::Neutral,
        message: t_with("worldOpened", &[("name", &world.name)]).into(),
        timeout: Duration::from_secs(60),
        remember: false,
    };
    let invite = Action::new("inviteFriends", move |window: &mut Window, cx: &mut App| {
        host::open(&world.instance, window, cx)
    });
    snackbar::put_up(cx, snack, vec![invite]);
}

/// What the user does in a world with others. The guests and the friends go by
/// their ids.
#[derive(Clone, Debug)]
pub enum Op {
    /// Lets friends into the world of this instance.
    Host(String),
    StopHosting,
    Show(Visibility),
    Invite(String),
    Answer {
        guest: String,
        accept: bool,
    },
    TakeOut(String),
    Join(JoinBy),
    Play(PlayOptions),
    /// Takes the way into the world for a game of another launcher.
    CopyAddress,
    Leave,
}

impl ops::Op for Op {
    type Done = Outcome;

    fn waits_for(&self, running: &Self) -> bool {
        match (self, running) {
            (Self::Invite(friend), Self::Invite(other)) => friend == other,
            (
                Self::Answer { guest, .. } | Self::TakeOut(guest),
                Self::Answer { guest: other, .. } | Self::TakeOut(other),
            ) => guest == other,
            _ => discriminant(self) == discriminant(running),
        }
    }

    /// The two answers have a button each.
    fn same(&self, running: &Self) -> bool {
        match (self, running) {
            (Self::Answer { accept, .. }, Self::Answer { accept: other, .. }) => {
                accept == other && self.waits_for(running)
            }
            _ => discriminant(self) == discriminant(running) && self.waits_for(running),
        }
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        match self {
            // Who sees it is up to the user, and until then only the invited do.
            Self::Host(instance) => host.host_world(&instance, Visibility::Invited)?,
            Self::StopHosting => host.stop_hosting(),
            Self::Show(visibility) => host.set_world_visibility(visibility).await?,
            Self::Invite(friend) => host.invite_to_world(&friend).await?,
            Self::Answer { guest, accept } => host.answer_guest(&guest, accept).await?,
            Self::TakeOut(guest) => host.remove_guest(&guest).await?,
            Self::Join(by) => host.join_world(by)?,
            Self::Play(how) => {
                let events = host.subscribe_events();
                // Dropping it leaves off where it is.
                return tokio::select! {
                    biased;
                    started = host.play_joined_world(how) => Outcome::of_start(started),
                    () = way_ends(&host, events) => Ok(Outcome::Cancelled),
                };
            }
            Self::CopyAddress => drop(host.joined_address().await?),
            Self::Leave => host.leave_world(),
        }
        Ok(Outcome::Done)
    }

    fn ended(&self, result: &Result<Outcome, SharedString>, cx: &mut App) {
        let outcome = match result {
            Ok(outcome) => outcome,
            Err(error) => return snackbar::show(cx, SnackbarKind::Error, error.clone()),
        };
        outcome.tell(cx);
        if matches!(self, Self::CopyAddress)
            && let Some(joining) = Together::global(cx).read(cx).joining()
            && let Some(address) = joining.address.clone()
        {
            cx.write_to_clipboard(ClipboardItem::new_string(address));
            snackbar::show(cx, SnackbarKind::Success, t("addressCopied"));
        }
    }
}

/// Ends once the user is on no way to a world any more.
async fn way_ends(host: &QuadrantHost, mut events: Receiver<HostEvent>) {
    let is_over = || {
        let joining = host.joining();
        joining.is_none_or(|joining| matches!(joining.step, JoinStep::Ended(_)))
    };
    while !is_over() {
        if let Err(RecvError::Closed) = events.recv().await {
            return std::future::pending().await;
        }
    }
}
