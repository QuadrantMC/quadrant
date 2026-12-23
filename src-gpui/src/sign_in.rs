//! The app's words for quadrant-host's Quadrant ID sign-in.

use gpui::SharedString;
use quadrant_host::sign_in::{AnswerPages, PORTS, SignInError};

use crate::i18n::{self, t, t_with};

pub fn pages() -> AnswerPages {
    AnswerPages {
        signed_in: t("returnToTheApp").into(),
        denied: t("signInDeniedPage").into(),
        foreign: t("signInForeignPage").into(),
    }
}

/// Why a sign-in didn't happen; nothing where there is nothing to tell, for
/// one that was cancelled and for a link that answers none started here.
pub fn describe(error: SignInError) -> Option<SharedString> {
    Some(match error {
        SignInError::NoCredentials => t("signInNoCredentials"),
        SignInError::PortsBusy => {
            let ports = format!("{}-{}", PORTS.start(), PORTS.end());
            t_with("signInPortsBusy", &[("ports", &ports)])
        }
        SignInError::TimedOut => t("signInTimedOut"),
        SignInError::Denied(reason) => t_with("signInDenied", &[("reason", &reason)]),
        SignInError::Failed(error) => i18n::describe(error),
        SignInError::Cancelled | SignInError::Foreign | SignInError::NoCode => return None,
    })
}
