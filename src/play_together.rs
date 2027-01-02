//! Playing in one world with friends (feature `launcher`): the worlds that are
//! open on this computer, the one that friends are let into, and the one of a
//! friend that the user is on the way to or in. The host has them; the views read
//! [`Together`]. [`host`] and [`guest`] are the two dialogs about it, and [`way`]
//! is what is asked before anything of it begins.

use std::{mem::discriminant, time::Duration};

use gpui::{
    App, AppContext as _, ClipboardItem, Context, Entity, Global, SharedString, WeakEntity, Window,
};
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
    snackbar::{self, Action, PutUp, Snack, SnackbarKind},
};

pub mod guest;
pub mod host;
mod way;

#[cfg(feature = "screenshot")]
pub use way::preview as preview_question;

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
    /// Whether the user agreed to connect directly for that world alone.
    agreed_to_join: bool,
    /// The own world for which the user agreed to that.
    agreed_to_host: Option<OpenWorld>,
    /// The dialog about that world, while it is open.
    guest_dialog: Option<DialogId>,
    /// The last one about the user's own world, which is gone with its dialog.
    host_dialog: Option<WeakEntity<host::HostDialog>>,
    /// The instance whose world the snackbar offers to invite friends into.
    offered: Option<(String, PutUp)>,
    question: way::Question,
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

    /// Where a game of another launcher finds the friend's world, while the user
    /// may start that one: what Quadrant plays itself has its own way in.
    fn address(&self) -> Option<&str> {
        let joining = self.joining.as_ref()?;
        let is_ready = matches!(joining.step, JoinStep::Ready(_));
        joining.address.as_deref().filter(|_| is_ready)
    }

    fn untold(&self) -> Untold {
        let dialog = self.host_dialog.as_ref();
        let has_dialog = dialog.is_some_and(|dialog| dialog.upgrade().is_some());
        let plays_elsewhere = self.address().is_some() && self.guest_dialog.is_none();
        Untold {
            hosting: match self.hosting.as_ref().map(|it| &it.step) {
                Some(HostStep::Opening) => !has_dialog,
                Some(HostStep::Open(_)) => true,
                Some(HostStep::Ended(_)) | None => false,
            },
            joining: plays_elsewhere || matches!(self.step(), Some(JoinStep::Playing { .. })),
        }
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

    #[cfg(test)]
    pub fn way(&self) -> Option<JoinBy> {
        self.joined_by.clone()
    }

    #[cfg(feature = "screenshot")]
    pub fn preview_installed(&mut self, installed: Progress, cx: &mut Context<Self>) {
        self.installed = Some(installed);
        cx.notify();
    }
}

/// Whether friends are in a world of the user or the user in one of theirs, or
/// soon will be.
pub fn is_under_way(cx: &App) -> bool {
    let Some(GlobalTogether(together)) = cx.try_global() else {
        return false;
    };
    let together = together.read(cx);
    let hosting = together.hosting.as_ref();
    let hosts = hosting.is_some_and(|it| !matches!(it.step, HostStep::Ended(_)));
    let step = together.step();
    hosts || step.is_some_and(|step| !matches!(step, JoinStep::Ended(_)))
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
    let before = together.update(cx, |this, cx| {
        let before = this.untold();
        this.read(cx);
        before
    });
    tell(change, before, cx);
}

/// The ways whose end the user has to be told of.
struct Untold {
    hosting: bool,
    joining: bool,
}

fn tell(change: &PlayTogetherChange, before: Untold, cx: &mut App) {
    let together = Together::global(cx);
    let this = together.read(cx);
    let ended = match change {
        PlayTogetherChange::WorldOpened { instance } => {
            if let Some(world) = this.world_of(instance).filter(|_| !this.hosts(instance)) {
                offer(world.clone(), cx);
            }
            return;
        }
        PlayTogetherChange::WorldClosed { instance } => {
            let offered = together.update(cx, |this, _| {
                let offered = this.offered.take_if(|(offered, _)| offered == instance);
                offered.map(|(_, snackbar)| snackbar)
            });
            if let Some(snackbar) = offered {
                snackbar.withdraw(cx);
            }
            return;
        }
        PlayTogetherChange::Hosting => match &this.hosting {
            Some(hosting) if before.hosting => match &hosting.step {
                // The user closed it themselves.
                HostStep::Ended(ErrorCode::WorldNotOpen) => None,
                HostStep::Ended(why) => Some(*why),
                _ => None,
            },
            _ => None,
        },
        PlayTogetherChange::Joining => match this.step() {
            Some(JoinStep::Ended(why)) if before.joining => Some(*why),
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
    let instance = world.instance.clone();
    let invite = Action::new("inviteFriends", move |window: &mut Window, cx: &mut App| {
        host::open(&world.instance, window, cx)
    });
    let put_up = snackbar::put_up(cx, snack, vec![invite]);
    Together::global(cx).update(cx, |this, _| {
        this.offered = put_up.map(|put_up| (instance, put_up));
    });
}

/// What the user does in a world with others. The guests and the friends go by
/// their ids.
#[derive(Clone, Debug)]
pub enum Op {
    /// Lets friends into the world of this instance.
    Host {
        instance: String,
        /// To direct connections, for this world alone.
        agrees: bool,
    },
    StopHosting,
    Show(Visibility),
    Invite(String),
    Answer {
        guest: String,
        accept: bool,
    },
    TakeOut(String),
    Join {
        by: JoinBy,
        agrees: bool,
    },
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
            Self::Host { instance, agrees } => {
                host.host_world(&instance, Visibility::Invited, agrees)?
            }
            Self::StopHosting => host.stop_hosting(),
            Self::Show(visibility) => host.set_world_visibility(visibility).await?,
            Self::Invite(friend) => host.invite_to_world(&friend).await?,
            Self::Answer { guest, accept } => host.answer_guest(&guest, accept).await?,
            Self::TakeOut(guest) => host.remove_guest(&guest).await?,
            Self::Join { by, agrees } => host.join_world(by, agrees)?,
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
