use anyhow::{Result, anyhow};
use clap::Subcommand;
use quadrant_core::{account::id::AccountInfo, links::SignInLink};
use quadrant_host::sign_in::{AnswerPages, PORTS, SignInError};
use url::Url;

use crate::{
    Ctx, NO_ACCOUNT,
    i18n::Language,
    output::{Report, table},
};

const ACCOUNT_URL: &str = "https://mrquantumoff.dev/account";
const REGISTER_URL: &str = "https://mrquantumoff.dev/account/register";

#[derive(Debug, Subcommand)]
pub enum AccountCommand {
    /// Sign in to Quadrant ID through the browser.
    Login {
        /// Only print the sign-in link.
        #[arg(long)]
        no_browser: bool,
    },
    /// Sign out of Quadrant ID on this computer, the desktop app included.
    Logout,
    /// Show the signed-in account.
    Info,
    /// Open the Quadrant ID account page.
    Open,
    /// Open the Quadrant ID sign-up page.
    Register,
}

pub async fn run(command: AccountCommand, ctx: &Ctx) -> Result<Report> {
    let host = &ctx.host;
    match command {
        AccountCommand::Login { no_browser } => login(ctx, no_browser).await,
        AccountCommand::Logout => {
            host.clear_account_token().await?;
            Ok(Report::message("Signed out."))
        }
        AccountCommand::Info => {
            ctx.require_account_build()?;
            let info = host.get_account_info().await?;
            Report::new(&info, info_table)
        }
        AccountCommand::Open => Ok(browse(ctx, ACCOUNT_URL)),
        AccountCommand::Register => Ok(browse(ctx, REGISTER_URL)),
    }
}

fn info_table(info: &AccountInfo) -> String {
    let unread = info
        .notifications
        .iter()
        .filter(|notification| !notification.read)
        .count();
    let mut rows = vec![
        ["name".to_string(), info.name.clone()],
        ["login".to_string(), info.login.clone()],
    ];
    // Quadrant ID sends an empty email to a token without an email scope,
    // which the desktop sign-in doesn't request.
    if !info.email.is_empty() {
        rows.push(["email".to_string(), info.email.clone()]);
    }
    rows.extend([
        [
            "sync limit".to_string(),
            info.quadrant_sync_limit.to_string(),
        ],
        [
            "share limit".to_string(),
            info.quadrant_share_limit.to_string(),
        ],
        ["unread notifications".to_string(), unread.to_string()],
    ]);
    table(&rows)
}

fn browse(ctx: &Ctx, url: &str) -> Report {
    if let Err(error) = open::that_detached(url) {
        ctx.out.note(format!("Couldn't open a browser: {error}"));
    }
    Report::message(url)
}

async fn login(ctx: &Ctx, no_browser: bool) -> Result<Report> {
    let open = |url: &Url| {
        // Printed even with --quiet: without a browser this link is the only way in.
        eprintln!("Sign in to Quadrant ID at:\n{url}");
        if !no_browser && let Err(error) = open::that_detached(url.as_str()) {
            ctx.out.note(format!("Couldn't open a browser: {error}"));
        }
    };
    let page = |key| {
        Language::ENGLISH
            .translate(key)
            .unwrap_or("You can close this tab.")
    };
    let pages = AnswerPages {
        signed_in: page("returnToTheApp").into(),
        denied: page("signInDeniedPage").into(),
        foreign: page("signInForeignPage").into(),
    };
    let outcome = ctx.host.sign_in(open, std::future::pending(), pages).await;
    signed_in(ctx, outcome).await
}

/// Completes a sign-in from a `quadrantnext://login` link, which only counts
/// for the one `account login` or the app has under way.
pub async fn login_from_link(ctx: &Ctx, link: SignInLink) -> Result<Report> {
    ctx.require_account_build()?;
    let outcome = ctx.host.finish_sign_in(link).await;
    signed_in(ctx, outcome).await
}

async fn signed_in(ctx: &Ctx, outcome: Result<(), SignInError>) -> Result<Report> {
    outcome.map_err(explain)?;
    let info = ctx.host.get_account_info().await?;
    Report::new(&info, |info| format!("Signed in as {}.", info.name))
}

fn explain(error: SignInError) -> anyhow::Error {
    match error {
        SignInError::NoCredentials => anyhow!("{NO_ACCOUNT}"),
        SignInError::PortsBusy => anyhow!(
            "ports {}-{} are all in use; close whatever holds them and try again",
            PORTS.start(),
            PORTS.end()
        ),
        SignInError::TimedOut => {
            anyhow!("the sign-in timed out; run `quadrantmc account login` again")
        }
        SignInError::Cancelled => anyhow!("the sign-in was cancelled"),
        SignInError::Denied(reason) => anyhow!("the sign-in was not completed: {reason}"),
        SignInError::Foreign => {
            anyhow!("this sign-in link doesn't belong to the sign-in in progress")
        }
        SignInError::NoCode => anyhow!("the sign-in link has no code"),
        SignInError::Failed(error) => error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn account(email: &str) -> AccountInfo {
        AccountInfo {
            id: "id".to_string(),
            name: "Me".to_string(),
            email: email.to_string(),
            quadrant_sync_limit: 3,
            quadrant_share_limit: 5,
            login: "me".to_string(),
            notifications: Vec::new(),
            can_upload_mods: false,
            features: Vec::new(),
        }
    }

    #[test]
    fn info_leaves_out_an_email_the_server_withheld() {
        let table = info_table(&account(""));
        assert!(!table.contains("email"), "{table}");
        assert!(table.contains("login"), "{table}");

        let table = info_table(&account("me@example.com"));
        assert!(table.contains("me@example.com"), "{table}");
    }
}
