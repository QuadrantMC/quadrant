//! What can go wrong with a Minecraft account.

use std::fmt;

use anyhow::anyhow;

use super::envelope::EnvelopeError;

/// Why something about the Minecraft account didn't work. Each program has its
/// own words for these; `Display` has the ones of `quadrantmc`.
#[derive(Debug)]
pub enum MinecraftError {
    /// The API doesn't offer Minecraft accounts.
    Unavailable,
    /// This sign-in to Quadrant ID is from before Minecraft accounts, and only
    /// signing in again gets one that may use them.
    SignInAgain,
    /// No Minecraft account is connected, or not the one that is meant.
    NotConnected,
    /// The Minecraft account that was chosen for this isn't connected.
    AccountGone,
    /// The offline name that was chosen for this was removed.
    NameGone,
    /// There are as many connected as a Quadrant ID can have.
    TooManyAccounts,
    /// The sign-in at Microsoft was to another Minecraft account than the one
    /// to connect again. Nothing changed.
    OtherAccount,
    /// The saved sign-in is locked with a password this computer has to ask
    /// for.
    PasswordRequired,
    WrongPassword,
    /// Microsoft no longer accepts the saved sign-in.
    ReconnectNeeded,
    /// Another computer changed the connection meanwhile. Trying again works
    /// on what it stored.
    Changed,
    /// The saved sign-in was locked by a newer Quadrant.
    UpdateNeeded,
    /// The saved sign-in can't be read. Connecting again replaces it.
    Damaged,
    /// The Microsoft account never made an Xbox profile.
    NoXboxAccount,
    /// Xbox Live isn't available in the account's country.
    CountryUnavailable,
    /// Xbox wants proof that the user is an adult.
    AdultVerification,
    /// A child's account that isn't in a family group.
    ChildAccount,
    /// Mojang hasn't let this app in yet.
    NotApproved,
    /// The Microsoft account doesn't own Minecraft: Java Edition, or never
    /// picked a name in it.
    NoMinecraft,
    /// Playing offline takes a Minecraft session on this computer first.
    NeverOnline,
    /// Somebody who plays on this computer has the name already.
    NameTaken,
    /// Minecraft asked to slow down with changes of the skin or the cape, so
    /// none is sent for some minutes.
    TooManyChanges,
    /// Xbox Live or Minecraft turned the account or a request of it down, for a
    /// reason that has no error of its own. This is what they answered.
    Refused(String),
    Failed(anyhow::Error),
}

impl fmt::Display for MinecraftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "Minecraft accounts are not available on this server",
            Self::SignInAgain => "sign in to Quadrant ID again to use a Minecraft account",
            Self::NotConnected => "no Minecraft account is connected",
            Self::AccountGone => "the Minecraft account chosen for this isn't connected any more",
            Self::NameGone => "the offline name chosen for this was removed",
            Self::TooManyAccounts => {
                "no more Minecraft accounts can be connected; disconnect one first"
            }
            Self::OtherAccount => {
                "that was another Minecraft account than the one to connect again; nothing changed"
            }
            Self::PasswordRequired => "the Minecraft password is needed on this computer",
            Self::WrongPassword => "wrong Minecraft password",
            Self::ReconnectNeeded => {
                "Microsoft no longer accepts the saved sign-in; connect Minecraft again"
            }
            Self::Changed => "another computer changed the Minecraft account; try again",
            Self::UpdateNeeded => "the saved sign-in was made by a newer Quadrant; update this one",
            Self::Damaged => "the saved sign-in can't be read; connect Minecraft again",
            Self::NoXboxAccount => "this Microsoft account has no Xbox profile yet",
            Self::CountryUnavailable => "Xbox Live isn't available in this account's country",
            Self::AdultVerification => "Xbox needs this account's owner to verify their age",
            Self::ChildAccount => {
                "this is a child's account; an adult has to add it to a Microsoft family group"
            }
            Self::NotApproved => "Mojang hasn't approved Quadrant for Minecraft sign-ins yet",
            Self::NoMinecraft => "this Microsoft account has no Minecraft: Java Edition profile",
            Self::NeverOnline => "play online once on this computer before you play offline",
            Self::NameTaken => "somebody on this computer has that name already",
            Self::TooManyChanges => {
                "Minecraft takes no more changes of the skin for now; try again in a few minutes"
            }
            Self::Refused(said) => {
                return write!(f, "Xbox or Minecraft refused this account: {said}");
            }
            Self::Failed(error) => return write!(f, "{error:#}"),
        })
    }
}

impl From<anyhow::Error> for MinecraftError {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

impl From<reqwest::Error> for MinecraftError {
    fn from(error: reqwest::Error) -> Self {
        Self::Failed(error.into())
    }
}

/// `MinecraftError` is no `std::error::Error`, so that this can keep the
/// [`ErrorCode`] of a failure that has one.
impl From<MinecraftError> for anyhow::Error {
    fn from(error: MinecraftError) -> Self {
        match error {
            MinecraftError::Failed(error) => error,
            error => anyhow!("{error}"),
        }
    }
}

/// For an envelope read with a data key. One read with a password has the
/// wrong one instead of being [`MinecraftError::Damaged`].
impl From<EnvelopeError> for MinecraftError {
    fn from(error: EnvelopeError) -> Self {
        match error {
            EnvelopeError::Unsupported => Self::UpdateNeeded,
            EnvelopeError::Damaged | EnvelopeError::WrongKey => Self::Damaged,
            EnvelopeError::Failed => {
                Self::Failed(anyhow!("this computer couldn't lock or unlock the sign-in"))
            }
        }
    }
}
