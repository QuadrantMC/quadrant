//! `servers.dat`, the list of servers of a game folder.
//!
//! Every change starts from the file as it is and writes back what it doesn't
//! know. Whoever makes one keeps Quadrant from starting the game meanwhile, and
//! none is made while the game runs: it would write its own list over it.
//! [`ping`] asks a server how it is.

mod dns;
pub mod ping;

use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};

use anyhow::Context as _;
use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde::Serialize;

use super::{
    nbt::{Compound, List, Nbt, Tag},
    png,
};
use crate::{
    Result,
    error::ErrorCode,
    models::{Address, PackServer},
};

const SERVERS: &str = "servers";
const NAME: &str = "name";
const ADDRESS: &str = "ip";
const ICON: &str = "icon";
/// Marks one that the game remembers and doesn't show.
const HIDDEN: &str = "hidden";
/// Whether the player takes the resource packs of the server.
const TAKES_PACKS: &str = "acceptTextures";
const MAX_NAME: usize = 200;

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    pub name: String,
    pub address: String,
    /// A PNG, as the game last got it from the server.
    #[serde(skip)]
    pub icon: Option<Vec<u8>>,
}

/// One row of the list as somebody saw it. A change fails with
/// [`ErrorCode::ServerMissing`] when another server has its place by now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerRow {
    pub index: usize,
    pub address: String,
}

/// The servers in the order of the game's list.
pub fn list(game_folder: &Path) -> Result<Vec<Server>> {
    let list = ServerList::open(game_folder)?;
    let shown = list.shown().into_iter();
    Ok(shown
        .map(|(_, server)| Server {
            name: server.text(NAME).unwrap_or_default(),
            address: server.text(ADDRESS).unwrap_or_default(),
            icon: server.text(ICON).and_then(|icon| read_icon(&icon)),
        })
        .collect())
}

/// Adds a server at the end of the list.
pub fn add(game_folder: &Path, name: &str, address: &str) -> Result<()> {
    let mut server = Compound::default();
    describe(&mut server, name, address)?;
    let mut list = ServerList::open(game_folder)?;
    let end = list.values().len();
    list.list_mut()?.insert(end, server)?;
    list.save()
}

/// Adds `server`, and answers whether it did: one whose address the player has
/// already stays the player's. One with the address `before`, which this added,
/// becomes the new one instead.
pub fn give(game_folder: &Path, server: &PackServer, before: Option<&str>) -> Result<bool> {
    let listed = list(game_folder)?;
    let at = |address: &str| {
        let wanted = Address::parse(address).ok()?;
        listed.iter().position(|it| {
            let there = Address::parse(it.address.trim());
            there.is_ok_and(|there| there.is_same(&wanted))
        })
    };
    if at(server.address()).is_some() {
        return Ok(false);
    }
    let Some(index) = before.and_then(at) else {
        add(game_folder, server.name(), server.address())?;
        return Ok(true);
    };
    let address = listed[index].address.clone();
    let mut list = ServerList::open(game_folder)?;
    let at = list.find(&ServerRow { index, address })?;
    if let Some(Tag::Compound(there)) = list.list_mut()?.values.get_mut(at) {
        describe(there, server.name(), server.address())?;
        // The player said that of another server.
        there.remove(TAKES_PACKS);
        there.remove(ICON);
    }
    list.save()?;
    Ok(true)
}

/// Changes the name and address of a server. What the player chose for its
/// resource packs stays.
pub fn edit(game_folder: &Path, row: &ServerRow, name: &str, address: &str) -> Result<()> {
    let mut list = ServerList::open(game_folder)?;
    let at = list.find(row)?;
    if let Some(Tag::Compound(server)) = list.list_mut()?.values.get_mut(at) {
        describe(server, name, address)?;
        if server.text(ADDRESS).as_deref() != Some(&row.address) {
            server.remove(ICON);
        }
    }
    list.save()
}

pub fn remove(game_folder: &Path, row: &ServerRow) -> Result<()> {
    let mut list = ServerList::open(game_folder)?;
    let at = list.find(row)?;
    list.list_mut()?.values.remove(at);
    list.save()
}

/// Moves a server to where the one at `to` is, or to the end.
pub fn reorder(game_folder: &Path, row: &ServerRow, to: usize) -> Result<()> {
    let mut list = ServerList::open(game_folder)?;
    let from = list.find(row)?;
    let shown: Vec<_> = list.shown().into_iter().map(|(at, _)| at).collect();
    let to = shown[to.min(shown.len() - 1)];
    let values = &mut list.list_mut()?.values;
    let server = values.remove(from);
    values.insert(to, server);
    list.save()
}

/// `address` as the game connects to it, or [`ErrorCode::InvalidServerAddress`]
/// where no server can be.
pub fn check_address(address: &str) -> Result<String> {
    Ok(Address::parse(address.trim())?.to_string())
}

fn describe(server: &mut Compound, name: &str, address: &str) -> Result<()> {
    let address = &*check_address(address)?;
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    let name = if name.is_empty() { address } else { &name };
    server.set(NAME, Tag::string(name));
    server.set(ADDRESS, Tag::string(address));
    Ok(())
}

/// A PNG small enough to be an icon, in base64. Old versions broke it into
/// lines.
fn read_icon(text: &str) -> Option<Vec<u8>> {
    let text: String = text.split_ascii_whitespace().collect();
    let icon = BASE64_STANDARD.decode(text).ok()?;
    let (width, height) = png::size_of(&icon)?;
    (width <= 256 && height <= 256).then_some(icon)
}

struct ServerList {
    path: PathBuf,
    file: Nbt,
}

impl ServerList {
    fn open(game_folder: &Path) -> Result<Self> {
        let path = game_folder.join("servers.dat");
        let file = match Nbt::open(&path) {
            Ok(file) => file,
            Err(error) => match error.downcast_ref::<std::io::Error>() {
                Some(error) if error.kind() == ErrorKind::NotFound => Nbt::new(),
                _ => return Err(error.context(ErrorCode::ServersUnreadable)),
            },
        };
        let is_list = matches!(file.root.get(SERVERS), None | Some(Tag::List(_)));
        if !is_list {
            return Err(ErrorCode::ServersUnreadable.into());
        }
        Ok(Self { path, file })
    }

    fn values(&self) -> &[Tag] {
        self.file.root.list(SERVERS)
    }

    fn list_mut(&mut self) -> Result<&mut List> {
        let root = &mut self.file.root;
        if root.get(SERVERS).is_none() {
            root.set(SERVERS, Tag::List(List::of_compounds()));
        }
        root.list_mut(SERVERS).context(ErrorCode::ServersUnreadable)
    }

    /// Those that the game shows, with their places in the file.
    fn shown(&self) -> Vec<(usize, &Compound)> {
        let values = self.values().iter().enumerate();
        values
            .filter_map(|(at, value)| match value {
                Tag::Compound(server) if !server.is_on(HIDDEN) => Some((at, server)),
                _ => None,
            })
            .collect()
    }

    /// The place in the file of what `row` was.
    fn find(&self, row: &ServerRow) -> Result<usize> {
        let shown = self.shown();
        let found = shown
            .get(row.index)
            .filter(|(_, server)| server.text(ADDRESS).as_deref() == Some(&row.address));
        Ok(found.ok_or(ErrorCode::ServerMissing)?.0)
    }

    fn save(&self) -> Result<()> {
        if let Some(folder) = self.path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        self.file.save(&self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::user_facing;

    fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
        user_facing(result.unwrap_err()).to_string()
    }

    fn row(index: usize, address: &str) -> ServerRow {
        ServerRow {
            index,
            address: address.into(),
        }
    }

    fn addresses(game: &Path) -> Vec<String> {
        let list = list(game).unwrap().into_iter();
        list.map(|server| server.address).collect()
    }

    #[test]
    fn servers_are_added_changed_moved_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let game = &dir.path().join("minecraft");
        assert!(list(game).unwrap().is_empty());
        for (name, address) in [("One", "one.example"), ("", " two.example:25566 ")] {
            add(game, name, address).unwrap();
        }
        add(game, "Three\n", "[::1]:3").unwrap();
        let three = &list(game).unwrap()[2];
        assert_eq!((&three.name[..], &three.address[..]), ("Three", "[::1]:3"));
        assert_eq!(list(game).unwrap()[1].name, "two.example:25566");

        reorder(game, &row(0, "one.example"), 9).unwrap();
        assert_eq!(
            addresses(game),
            ["two.example:25566", "[::1]:3", "one.example"]
        );
        reorder(game, &row(2, "one.example"), 1).unwrap();
        assert_eq!(
            addresses(game),
            ["two.example:25566", "one.example", "[::1]:3"]
        );
        edit(game, &row(1, "one.example"), "New", "new.example").unwrap();
        assert_eq!(list(game).unwrap()[1].name, "New");

        let stale = remove(game, &row(1, "one.example"));
        assert_eq!(code(stale), "errorServerMissing");
        assert_eq!(code(add(game, "a", "a b")), "errorInvalidServerAddress");
        remove(game, &row(0, "two.example:25566")).unwrap();
        assert_eq!(addresses(game), ["new.example", "[::1]:3"]);
        remove(game, &row(0, "new.example")).unwrap();
        remove(game, &row(0, "[::1]:3")).unwrap();
        assert!(list(game).unwrap().is_empty());
        add(game, "Again", "again.example").unwrap();
        assert_eq!(addresses(game), ["again.example"]);
    }

    #[test]
    fn what_the_game_knows_besides_stays() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path();
        let server = |address: &str, more: &[(&str, Tag)]| {
            let mut server = Compound::default();
            server.set(ADDRESS, Tag::string(address));
            for (name, tag) in more {
                server.set(name, tag.clone());
            }
            Tag::Compound(server)
        };
        let mut servers = List::of_compounds();
        let accepts = ("acceptTextures", Tag::Byte(1));
        let icon = (ICON, Tag::string("bm8gcG5n"));
        servers.values = vec![
            server("hidden.example", &[(HIDDEN, Tag::Byte(1))]),
            server("a.example", &[accepts.clone(), icon.clone()]),
            server("b.example", &[]),
        ];
        let mut file = Nbt::new();
        file.root.set("version", Tag::Int(3));
        file.root.set(SERVERS, Tag::List(servers));
        let path = game.join("servers.dat");
        file.save(&path).unwrap();

        assert_eq!(addresses(game), ["a.example", "b.example"]);
        assert_eq!(list(game).unwrap()[0].icon, None, "it is no picture");
        edit(game, &row(0, "a.example"), "A", "a.example").unwrap();
        reorder(game, &row(0, "a.example"), 1).unwrap();
        let saved = Nbt::open(&path).unwrap();
        assert_eq!(saved.root.number("version"), Some(3));
        let name = (NAME, Tag::string("A"));
        let mut a = server("a.example", &[accepts, icon, name]);
        assert_eq!(saved.root.list(SERVERS)[2], a);
        assert_eq!(saved.root.list(SERVERS).len(), 3);

        edit(game, &row(1, "a.example"), "A", "c.example").unwrap();
        if let Tag::Compound(a) = &mut a {
            a.set(ADDRESS, Tag::string("c.example"));
            a.remove(ICON);
        }
        assert_eq!(Nbt::open(&path).unwrap().root.list(SERVERS)[2], a);
    }

    #[test]
    fn a_given_server_that_moves_asks_about_its_packs_again() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path();
        let server = |address| PackServer::new("Ours", address).unwrap();
        assert!(give(game, &server("a.example"), None).unwrap());
        let path = game.join("servers.dat");
        let mut file = Nbt::open(&path).unwrap();
        if let Tag::Compound(ours) = &mut file.root.list_mut(SERVERS).unwrap().values[0] {
            ours.set(TAKES_PACKS, Tag::Byte(1));
        }
        file.save(&path).unwrap();

        let same = give(game, &server("A.example:25565"), None).unwrap();
        assert!(!same, "the player has it");
        assert!(give(game, &server("b.example"), Some("a.example")).unwrap());
        assert_eq!(addresses(game), ["b.example"]);
        let saved = Nbt::open(&path).unwrap();
        let Tag::Compound(ours) = &saved.root.list(SERVERS)[0] else {
            panic!("no server");
        };
        assert!(ours.get(TAKES_PACKS).is_none());
    }

    #[test]
    fn a_damaged_list_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("servers.dat");
        let mut other = Nbt::new();
        other.root.set(SERVERS, Tag::Int(1));
        for raw in [vec![], b"damaged".to_vec(), other.write().unwrap()] {
            std::fs::write(&path, &raw).unwrap();
            assert_eq!(code(list(dir.path())), "errorServersUnreadable");
            let added = add(dir.path(), "a", "a.example");
            assert_eq!(code(added), "errorServersUnreadable");
            assert_eq!(std::fs::read(&path).unwrap(), raw);
        }
    }
}
