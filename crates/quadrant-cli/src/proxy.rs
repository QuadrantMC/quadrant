//! The proxy that Quadrant's connections go through.

use std::io::Read as _;

use anyhow::{Result, bail};
use clap::Subcommand;
use quadrant_core::{
    proxy::{OwnProxy, ProxyChoice},
    settings,
};

use crate::{Ctx, output::Report};

#[derive(Debug, Subcommand)]
pub enum ProxyCommand {
    /// Say which proxy Quadrant uses.
    Show,
    /// Use the system's proxy.
    System,
    /// Use none, whatever the system says.
    None,
    /// Use this one, for example socks5://proxy.example:1080. The protocol is
    /// http, https or socks5; without one it is http.
    Set {
        address: String,
        /// The name for a proxy that asks for one.
        #[arg(long, value_name = "NAME")]
        user: Option<String>,
        /// Read the password for it from stdin. The system's keyring keeps it.
        #[arg(long)]
        password_stdin: bool,
    },
}

pub fn run(command: ProxyCommand, ctx: &Ctx) -> Result<Report> {
    let (choice, password) = match command {
        ProxyCommand::Show => (None, None),
        ProxyCommand::System => (Some(ProxyChoice::System), None),
        ProxyCommand::None => (Some(ProxyChoice::None), None),
        ProxyCommand::Set {
            address,
            user,
            password_stdin,
        } => {
            let mut own = OwnProxy::parse(&address)?;
            own.user = user.or(own.user);
            if password_stdin && own.user.is_none() {
                bail!("a password needs a name; add --user");
            }
            let password = password_stdin.then(typed).transpose()?;
            (Some(ProxyChoice::Own(own)), password)
        }
    };
    if let Some(choice) = choice {
        ctx.host.set_proxy(choice, password.as_deref())?;
    }
    Report::new(
        &ctx.host.setting(&settings::PROXY)?,
        |choice| match choice {
            ProxyChoice::System => "The system's proxy, if it has one.".to_string(),
            ProxyChoice::None => "No proxy.".to_string(),
            ProxyChoice::Own(own) => own.to_string(),
        },
    )
}

fn typed() -> Result<String> {
    let mut typed = String::new();
    std::io::stdin().read_to_string(&mut typed)?;
    Ok(typed.trim_end_matches(['\r', '\n']).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_proxy_is_kept_as_it_was_named() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Ctx::in_dir(dir.path());
        let set = |address: &str, user: Option<&str>| {
            let command = ProxyCommand::Set {
                address: address.to_string(),
                user: user.map(str::to_string),
                password_stdin: false,
            };
            run(command, &ctx)
        };
        let shown = || match ctx.host.setting(&settings::PROXY).unwrap() {
            ProxyChoice::Own(own) => own.to_string(),
            choice => format!("{choice:?}"),
        };
        set("127.0.0.1:8080", Some("alex")).unwrap();
        assert_eq!(shown(), "http://alex@127.0.0.1:8080");
        assert!(set("ftp://127.0.0.1", None).is_err());
        assert_eq!(shown(), "http://alex@127.0.0.1:8080");
        run(ProxyCommand::None, &ctx).unwrap();
        assert_eq!(shown(), "None");
        run(ProxyCommand::System, &ctx).unwrap();
        assert_eq!(shown(), "System");
    }
}
