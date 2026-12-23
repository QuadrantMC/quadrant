use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use clap::Subcommand;
use quadrant_core::account::{id::AccountInfo, pkce::Pkce};
use serde_json::Value;

use crate::{
    Ctx, config, oauth,
    output::{Report, table},
};

const ACCOUNT_URL: &str = "https://mrquantumoff.dev/account";
const REGISTER_URL: &str = "https://mrquantumoff.dev/account/register";
const OAUTH_STATE: &str = "oauthState";
/// Kept between `account login` and a `quadrantnext://login` link, which the
/// OS hands to a different process.
const OAUTH_VERIFIER: &str = "oauthVerifier";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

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
            let info = host.account().get_account_info().await?;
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
    ctx.require_account_build()?;
    let state = oauth::new_state()?;
    let pkce = Pkce::generate()?;
    ctx.host
        .set_config_value(OAUTH_STATE, Value::String(state.clone()))?;
    ctx.host
        .set_config_value(OAUTH_VERIFIER, Value::String(pkce.verifier.clone()))?;
    let result = run_login(ctx, no_browser, &state, &pkce).await;
    // A finished, failed or timed-out sign-in leaves nothing a later link
    // could reuse.
    forget_sign_in(ctx, &state);
    result
}

async fn run_login(ctx: &Ctx, no_browser: bool, state: &str, pkce: &Pkce) -> Result<Report> {
    let (listener, port) = oauth::bind().await?;
    let redirect_uri = format!("http://127.0.0.1:{port}");
    let url = oauth::authorize_url(
        &ctx.host.options().oauth_client_id,
        &redirect_uri,
        state,
        &pkce.challenge,
    );

    // Printed even with --quiet: without a browser this link is the only way in.
    eprintln!("Sign in to Quadrant ID at:\n{url}");
    if !no_browser && let Err(error) = open::that_detached(url.as_str()) {
        ctx.out.note(format!("Couldn't open a browser: {error}"));
    }

    let code = tokio::time::timeout(LOGIN_TIMEOUT, oauth::wait_for_callback(listener, state))
        .await
        .map_err(|_| anyhow!("the sign-in timed out; run `quadrantmc account login` again"))??;
    finish_login(ctx, code, redirect_uri, Some(pkce.verifier.clone())).await
}

/// Clears what [`login`] stored for the sign-in with this state. One started
/// since, here or in the app, keeps its own.
fn forget_sign_in(ctx: &Ctx, state: &str) {
    let forget = || {
        if config::get_string(&ctx.host, OAUTH_STATE)?.as_deref() == Some(state) {
            ctx.host.remove_config_value(OAUTH_STATE)?;
            ctx.host.remove_config_value(OAUTH_VERIFIER)?;
        }
        anyhow::Ok(())
    };
    if let Err(error) = forget() {
        ctx.out
            .note(format!("Couldn't forget the finished sign-in: {error}"));
    }
}

/// Completes a sign-in from a `quadrantnext://login` link, which only counts
/// when its state is the one `account login` stored.
pub async fn login_from_link(
    ctx: &Ctx,
    state: Option<String>,
    code: Option<String>,
    redirect_uri: String,
) -> Result<Report> {
    ctx.require_account_build()?;
    let expected = config::get_string(&ctx.host, OAUTH_STATE)?;
    let Some(state) = state.filter(|state| Some(state) == expected.as_ref()) else {
        bail!("this sign-in link doesn't belong to the sign-in in progress");
    };
    let verifier = config::get_string(&ctx.host, OAUTH_VERIFIER)?;
    // The state is single-use: a link that matched it can't be replayed.
    forget_sign_in(ctx, &state);
    let code = code.ok_or_else(|| anyhow!("the sign-in link has no code"))?;
    finish_login(ctx, code, redirect_uri, verifier).await
}

async fn finish_login(
    ctx: &Ctx,
    code: String,
    redirect_uri: String,
    verifier: Option<String>,
) -> Result<Report> {
    ctx.host.oauth2_login(code, redirect_uri, verifier).await?;
    let info = ctx.host.account().get_account_info().await?;
    Report::new(&info, |info| format!("Signed in as {}.", info.name))
}

#[cfg(test)]
mod tests {
    use quadrant_host::{QuadrantHost, QuadrantHostOptions};

    use super::*;
    use crate::output::Output;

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
        }
    }

    #[test]
    fn a_finished_sign_in_forgets_only_itself() {
        let dir = tempfile::tempdir().unwrap();
        let mut options = QuadrantHostOptions::new(dir.path().join("data"), "", "", "");
        options.mc_folder = Some(dir.path().join("mc"));
        let ctx = Ctx {
            host: QuadrantHost::new(options).unwrap(),
            out: Output {
                json: false,
                quiet: true,
            },
        };
        let stored =
            || [OAUTH_STATE, OAUTH_VERIFIER].map(|key| config::get_string(&ctx.host, key).unwrap());
        for (key, value) in [(OAUTH_STATE, "newer"), (OAUTH_VERIFIER, "its verifier")] {
            ctx.host.set_config_value(key, value.into()).unwrap();
        }

        forget_sign_in(&ctx, "older");
        assert_eq!(
            stored(),
            [Some("newer".to_string()), Some("its verifier".to_string())]
        );

        forget_sign_in(&ctx, "newer");
        assert_eq!(stored(), [None, None]);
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
