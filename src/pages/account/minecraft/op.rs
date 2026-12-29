//! What the section does to a connected account, and the words for what can go
//! wrong with it.

use gpui::{App, SharedString};
use quadrant_core::account::minecraft::{MinecraftError, secret::Password};
use quadrant_host::QuadrantHost;

use crate::{
    i18n::{describe, t},
    ops,
    snackbar::{self, SnackbarKind},
};

#[derive(Clone)]
pub enum Op {
    /// Finds out whether Microsoft and Minecraft still accept the account.
    Check,
    Unlock(Password),
    ChangePassword {
        current: Password,
        new: Password,
    },
    RemovePassword(Password),
    AskEveryTime(bool),
    Disconnect,
}

/// How an op ended. A failure that isn't about the Minecraft account goes the
/// way of every other op's instead, so [`MinecraftError::Failed`] isn't here.
pub type Outcome = Result<(), MinecraftError>;

impl ops::Op for Op {
    type Done = Outcome;

    /// They all work on the one connection.
    fn waits_for(&self, _: &Self) -> bool {
        true
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Outcome> {
        let minecraft = host.minecraft();
        let outcome = match self {
            Self::Check => minecraft.check().await,
            Self::Unlock(password) => minecraft.unlock(password).await.map(drop),
            Self::ChangePassword { current, new } => {
                minecraft.change_password(current, new).await.map(drop)
            }
            Self::RemovePassword(current) => minecraft.remove_password(current).await.map(drop),
            Self::AskEveryTime(ask) => minecraft.ask_every_time(ask),
            Self::Disconnect => match minecraft.disconnect().await {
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
            Self::Check => "minecraftChecked",
            Self::Unlock(_) => "minecraftUnlocked",
            Self::ChangePassword { .. } => "minecraftPasswordChanged",
            Self::RemovePassword(_) => "minecraftPasswordRemoved",
            Self::Disconnect => "minecraftDisconnected",
            // The switch shows it.
            Self::AskEveryTime(_) => return,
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
        | MinecraftError::NoMinecraft => Remedy::TryAgain,
        MinecraftError::Unavailable
        | MinecraftError::SignInAgain
        | MinecraftError::NotConnected
        | MinecraftError::PasswordRequired
        | MinecraftError::WrongPassword
        | MinecraftError::Changed
        | MinecraftError::Failed(_) => return None,
    };
    Some((t(key(error)?), remedy))
}
