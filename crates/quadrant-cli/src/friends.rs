//! `friends`, which is hidden until the account has them.

use anyhow::{Result, anyhow};
use clap::Subcommand;
use quadrant_core::{
    account::social::{Acquaintance, Asked, Friends, ToBlock},
    models::Person,
};

use crate::{
    Ctx,
    look::table,
    output::{Report, date},
};

#[derive(Debug, Subcommand)]
pub enum FriendsCommand {
    /// List your friends, the requests and the people you blocked.
    List,
    /// Ask somebody to be your friend, or accept their request.
    Add { username: String },
    /// Accept somebody's request.
    Accept { username: String },
    /// Remove a friend, decline a request or take yours back.
    Remove { username: String },
    /// Block somebody, who isn't told. It ends a friendship and a request too.
    Block { username: String },
    /// Let somebody you blocked ask you again.
    Unblock { username: String },
}

pub async fn run(command: FriendsCommand, ctx: &Ctx) -> Result<Report> {
    ctx.require_account_build()?;
    let host = &ctx.host;
    Ok(Report::message(match command {
        FriendsCommand::List => return Report::new(&host.friends().await?, describe),
        FriendsCommand::Add { username } => match host.add_friend(&username).await? {
            Asked::Requested => format!("Asked {username}, who has to accept it."),
            Asked::Friends => format!("You and {username} are friends now."),
        },
        FriendsCommand::Accept { username } => {
            let friends = host.friends().await?;
            let request = id_of(friends.incoming.iter().map(known), &username);
            let request = request.ok_or_else(|| anyhow!("no request from {username}"))?;
            host.accept_friend(request).await?;
            format!("You and {username} are friends now.")
        }
        FriendsCommand::Remove { username } => {
            let friends = host.friends().await?;
            let id = friendship(&friends, &username);
            let id = id.ok_or_else(|| anyhow!("no friend and no request named {username}"))?;
            host.remove_friend(id).await?;
            format!("Removed {username}.")
        }
        FriendsCommand::Block { username } => {
            let friends = host.friends().await?;
            let who = match friendship(&friends, &username) {
                Some(id) => ToBlock::FriendId(id.to_string()),
                None => ToBlock::Username(username.clone()),
            };
            host.block(&who).await?;
            format!("Blocked {username}.")
        }
        FriendsCommand::Unblock { username } => {
            let friends = host.friends().await?;
            let block = id_of(friends.blocked.iter().map(known), &username);
            let block = block.ok_or_else(|| anyhow!("{username} isn't blocked"))?;
            host.unblock(block).await?;
            format!("Unblocked {username}.")
        }
    }))
}

fn known(who: &Acquaintance) -> (&str, &Person) {
    (&who.id, &who.person)
}

/// The friendship or request with somebody.
fn friendship<'a>(friends: &'a Friends, username: &str) -> Option<&'a str> {
    let friend = friends
        .friends
        .iter()
        .map(|it| (it.id.as_str(), &it.person));
    let requests = friends.incoming.iter().chain(&friends.outgoing);
    id_of(friend.chain(requests.map(known)), username)
}

fn id_of<'a>(
    mut people: impl Iterator<Item = (&'a str, &'a Person)>,
    username: &str,
) -> Option<&'a str> {
    let username = username.trim();
    let named = people.find(|(_, person)| person.username.eq_ignore_ascii_case(username));
    named.map(|(id, _)| id)
}

fn describe(friends: &Friends) -> String {
    let row = |person: &Person, more: String| {
        [person.username.clone(), person.display_name.clone(), more]
    };
    let mut rows: Vec<_> = friends
        .friends
        .iter()
        .map(|friend| {
            let playing = friend.playing.as_ref();
            let state = match playing {
                Some(world) => format!("friend, plays {}", world.world_name),
                None => format!("friend since {}", date(friend.since)),
            };
            row(&friend.person, state)
        })
        .collect();
    for (people, state) in [
        (&friends.incoming, "asks you"),
        (&friends.outgoing, "asked by you"),
        (&friends.blocked, "blocked"),
    ] {
        let people = people.iter();
        rows.extend(people.map(|who| row(&who.person, state.to_string())));
    }
    match rows.is_empty() {
        true => "No friends yet. Ask somebody with `quadrantmc friends add USERNAME`.".to_string(),
        false => table(["Username", "Name", "State"], &rows),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{from_value, json};

    use super::*;

    #[test]
    fn people_are_found_and_listed_by_what_they_are() {
        let someone = |id: &str, name: &str| {
            json!({
                "id": id,
                "person": { "username": name, "display_name": name.to_uppercase() },
                "since": "2026-12-01T00:00:00Z",
                "created_at": "2026-12-01T00:00:00Z",
            })
        };
        let friends: Friends = from_value(json!({
            "limit": 200,
            "friends": [someone("f1", "sam")],
            "incoming": [someone("f2", "kim")],
            "outgoing": [someone("f3", "alex")],
            "blocked": [someone("b1", "max")],
        }))
        .unwrap();
        assert_eq!(friendship(&friends, " Sam "), Some("f1"));
        assert_eq!(friendship(&friends, "kim"), Some("f2"));
        assert_eq!(friendship(&friends, "alex"), Some("f3"));
        assert_eq!(friendship(&friends, "max"), None);
        assert_eq!(
            describe(&friends),
            "sam\tSAM\tfriend since 2026-12-01 00:00 UTC\n\
             kim\tKIM\tasks you\n\
             alex\tALEX\tasked by you\n\
             max\tMAX\tblocked"
        );
    }
}
