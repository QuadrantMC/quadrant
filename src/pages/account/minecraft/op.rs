//! What the section does to a connected account, and the words for what can go
//! wrong with it.

use gpui::{App, SharedString};
use quadrant_core::account::minecraft::{
    ConnectionId, MinecraftError, offline_name::OfflineName, secret::Password,
};
use quadrant_host::QuadrantHost;
use uuid::Uuid;

use crate::{
    i18n::{describe, t},
    ops,
    snackbar::{self, SnackbarKind},
};

#[derive(Clone)]
pub enum Op {
    /// Finds out whether Microsoft and Minecraft still accept the account.
    Check(ConnectionId),
    Unlock(ConnectionId, Password),
    ChangePassword {
        id: ConnectionId,
        current: Password,
        new: Password,
    },
    RemovePassword(ConnectionId, Password),
    /// Has the account play wherever no other one is chosen.
    MakeDefault(ConnectionId),
    AskEveryTime(bool),
    Disconnect(ConnectionId),
    /// Adds a name to play offline with.
    AddName(OfflineName),
    RemoveName(Uuid),
}

impl Op {
    /// The connection it does something to, unless it is about all of them or
    /// about an offline name.
    pub fn account(&self) -> Option<ConnectionId> {
        match self {
            Self::Check(id)
            | Self::Unlock(id, _)
            | Self::ChangePassword { id, .. }
            | Self::RemovePassword(id, _)
            | Self::MakeDefault(id)
            | Self::Disconnect(id) => Some(*id),
            Self::AskEveryTime(_) | Self::AddName(_) | Self::RemoveName(_) => None,
        }
    }

    fn is_of_names(&self) -> bool {
        matches!(self, Self::AddName(_) | Self::RemoveName(_))
    }
}

/// How an op ended. A failure that isn't about the Minecraft account goes the
/// way of every other op's instead, so [`MinecraftError::Failed`] isn't here.
pub type Outcome = Result<(), MinecraftError>;

impl ops::Op for Op {
    type Done = Outcome;

    /// One thing at a time is done to an account. Asking every time decides
    /// what becomes of every password. The offline names are apart from both.
    fn waits_for(&self, running: &Self) -> bool {
        match (self, running) {
            (Self::MakeDefault(_), Self::MakeDefault(_)) => true,
            _ if self.is_of_names() || running.is_of_names() => {
                self.is_of_names() && running.is_of_names()
            }
            _ => {
                let (account, other) = (self.account(), running.account());
                account.is_none() || other.is_none() || account == other
            }
        }
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        let minecraft = host.minecraft();
        let outcome = match self {
            Self::Check(id) => minecraft.check(id).await,
            Self::Unlock(id, password) => minecraft.unlock(id, password).await.map(drop),
            Self::ChangePassword { id, current, new } => {
                minecraft.change_password(id, current, new).await.map(drop)
            }
            Self::RemovePassword(id, current) => {
                minecraft.remove_password(id, current).await.map(drop)
            }
            Self::MakeDefault(id) => minecraft.make_default(id).await,
            Self::AskEveryTime(ask) => minecraft.ask_every_time(ask),
            Self::AddName(name) => minecraft.add_offline_name(name).await,
            Self::RemoveName(player) => minecraft.remove_offline_name(player),
            Self::Disconnect(id) => match minecraft.disconnect(id).await {
                // Another computer was faster.
                Err(MinecraftError::NotConnected) => Ok(()),
                disconnected => disconnected,
            },
        };
        match outcome {
            Err(MinecraftError::Failed(error)) => Err(error),
            outcome => Ok(outcome),
        }
    }

    fn ended(&self, result: &Result<Outcome, SharedString>, cx: &mut App) {
        let failure = match result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => key(error).map(t),
            Err(error) => Some(error.clone()),
        };
        if let Some(failure) = failure {
            return snackbar::show(cx, SnackbarKind::Error, failure);
        }
        let done = match self {
            Self::Check(_) => "minecraftChecked",
            Self::Unlock(..) => "minecraftUnlocked",
            Self::ChangePassword { .. } => "minecraftPasswordChanged",
            Self::RemovePassword(..) => "minecraftPasswordRemoved",
            Self::Disconnect(_) => "minecraftDisconnected",
            // The section shows these.
            Self::AskEveryTime(_)
            | Self::MakeDefault(_)
            | Self::AddName(_)
            | Self::RemoveName(_) => return,
        };
        snackbar::show(cx, SnackbarKind::Success, t(done));
    }
}

/// The locale key of a failure that has words of its own.
fn key(error: &MinecraftError) -> Option<&'static str> {
    Some(match error {
        MinecraftError::Unavailable => "errorMinecraftUnavailable",
        MinecraftError::SignInAgain => "minecraftSignInAgainText",
        MinecraftError::NotConnected => "errorMinecraftNotConnected",
        MinecraftError::AccountGone => "errorMinecraftAccountGone",
        MinecraftError::NameGone => "errorMinecraftNameGone",
        MinecraftError::TooManyAccounts => "errorMinecraftTooManyAccounts",
        MinecraftError::OtherAccount => "errorMinecraftOtherAccount",
        MinecraftError::PasswordRequired => "errorMinecraftPasswordRequired",
        MinecraftError::WrongPassword => "errorMinecraftWrongPassword",
        MinecraftError::ReconnectNeeded => "errorMinecraftReconnectNeeded",
        MinecraftError::Changed => "errorMinecraftChanged",
        MinecraftError::UpdateNeeded => "errorMinecraftUpdateNeeded",
        MinecraftError::Damaged => "errorMinecraftDamaged",
        MinecraftError::NoXboxAccount => "errorMinecraftNoXboxAccount",
        MinecraftError::CountryUnavailable => "errorMinecraftCountryUnavailable",
        MinecraftError::AdultVerification => "errorMinecraftAdultVerification",
        MinecraftError::ChildAccount => "errorMinecraftChildAccount",
        MinecraftError::NotApproved => "errorMinecraftNotApproved",
        MinecraftError::NoMinecraft => "errorMinecraftNoMinecraft",
        MinecraftError::NeverOnline => "errorMinecraftNeverOnline",
        MinecraftError::NameTaken => "errorMinecraftNameTaken",
        MinecraftError::TooManyChanges => "errorMinecraftTooManyChanges",
        MinecraftError::Refused(_) => "errorMinecraftRefused",
        MinecraftError::Failed(_) => return None,
    })
}

/// What to say of a failure of the account itself.
pub fn known_words(error: &MinecraftError) -> SharedString {
    key(error).map_or_else(|| t("errorUnknownNoDetails"), t)
}

pub fn words(error: MinecraftError) -> SharedString {
    match key(&error) {
        Some(key) => t(key),
        None => describe(error.into()),
    }
}

/// What gets a connected account out of trouble.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Remedy {
    /// Only another sign-in at Microsoft.
    Reconnect,
    /// Something outside Quadrant, and then trying again.
    TryAgain,
}

/// A failure that stays true until the user does something about the account,
/// so the section keeps showing it.
pub fn lasting(error: &MinecraftError) -> Option<(SharedString, Remedy)> {
    let remedy = match error {
        MinecraftError::ReconnectNeeded | MinecraftError::Damaged => Remedy::Reconnect,
        MinecraftError::UpdateNeeded
        | MinecraftError::NoXboxAccount
        | MinecraftError::CountryUnavailable
        | MinecraftError::AdultVerification
        | MinecraftError::ChildAccount
        | MinecraftError::NotApproved
        | MinecraftError::NoMinecraft
        | MinecraftError::Refused(_) => Remedy::TryAgain,
        MinecraftError::Unavailable
        | MinecraftError::SignInAgain
        | MinecraftError::NotConnected
        | MinecraftError::AccountGone
        | MinecraftError::NameGone
        | MinecraftError::TooManyAccounts
        | MinecraftError::OtherAccount
        | MinecraftError::PasswordRequired
        | MinecraftError::WrongPassword
        | MinecraftError::Changed
        | MinecraftError::NeverOnline
        | MinecraftError::NameTaken
        | MinecraftError::TooManyChanges
        | MinecraftError::Failed(_) => return None,
    };
    Some((t(key(error)?), remedy))
}
