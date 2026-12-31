//! Taking what says who plays, and where, out of a text before others get it.
//!
//! mclo.gs hides some of it too, but only what has arrived there already.

use std::{
    borrow::Cow,
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    ops::Range,
    path::{Component, Path},
    sync::LazyLock,
};

use regex::{Captures, Regex};
use uuid::Uuid;

use crate::launcher::logs::without_tokens;

const PLAYER: &str = "<player>";
const PLAYER_ID: &str = "<player id>";
const USER: &str = "<user>";
const HOME: &str = "<home>";
const ADDRESS: &str = "<address>";
const EMAIL: &str = "<email>";

/// Whom a text can tell of, besides those it names itself.
#[derive(Debug, Clone, Default)]
pub struct Private {
    players: Vec<(String, Uuid)>,
    home: Option<Regex>,
}

impl Private {
    /// `players` are the Minecraft accounts that are known on this computer.
    pub fn new(players: Vec<(String, Uuid)>) -> Self {
        Self::with_home(players, dirs::home_dir().as_deref())
    }

    pub(super) fn with_home(players: Vec<(String, Uuid)>, home: Option<&Path>) -> Self {
        Self {
            players,
            home: home.and_then(anywhere),
        }
    }

    /// Reads whom `lines` name, so that [`Hiding::hide`] knows them in every
    /// line.
    pub(super) fn look_through<'a>(&'a self, lines: impl Iterator<Item = &'a str>) -> Hiding<'a> {
        let mut names = BTreeSet::new();
        let mut ids: BTreeSet<String> = BTreeSet::new();
        for (_, id) in &self.players {
            ids.extend([id.hyphenated().to_string(), id.simple().to_string()]);
        }
        for line in lines {
            let of_report = Some(&*PLAYERS).filter(|_| lists_players(line));
            let patterns = NAMES.iter().chain(of_report);
            for named in patterns.flat_map(|names| names.captures_iter(line)) {
                names.extend(named.name("name").map(|name| name.as_str()));
                let id = named
                    .name("id")
                    .and_then(|id| Uuid::try_parse(id.as_str()).ok());
                if let Some(id) = id {
                    ids.extend([id.hyphenated().to_string(), id.simple().to_string()]);
                }
            }
        }
        // The game's own word for whoever plays the demo.
        names.remove("Player");
        names.extend(self.players.iter().map(|(name, _)| name.as_str()));
        names.remove("");
        Hiding {
            names: any_of(names.into_iter()),
            ids: any_of(ids.iter().map(String::as_str)),
            home: self.home.as_ref(),
        }
    }
}

/// What to hide in the lines of one text.
pub(super) struct Hiding<'a> {
    names: Option<Regex>,
    ids: Option<Regex>,
    home: Option<&'a Regex>,
}

impl Hiding<'_> {
    pub fn hide(&self, line: &str) -> String {
        let mut line = without_tokens(line).into_owned();
        let mut change = |pattern: &Regex, by: &dyn Fn(&Captures<'_>) -> String| {
            if let Cow::Owned(changed) =
                pattern.replace_all(&line, |found: &Captures<'_>| by(found))
            {
                line = changed;
            }
        };
        change(&EMAILS, &|found| match is_email(&found[1]) {
            true => EMAIL.to_string(),
            false => found[0].to_string(),
        });
        if let Some(home) = self.home {
            change(home, &|found| format!("{HOME}{}", &found[1]));
        }
        for paths in [&*WINDOWS_PATHS, &*UNIX_PATHS] {
            change(paths, &|found| format!("{}{USER}", &found[1]));
        }
        for (pattern, by) in [
            (&*VARIABLES, USER),
            (&*USER_NAMES, USER),
            (&*SERVERS, ADDRESS),
        ] {
            change(pattern, &|found| format!("{}{by}", &found[1]));
        }
        change(&OPTIONS, &|found| format!("{}{PLAYER}", &found[1]));
        for (pattern, by) in [(&self.ids, PLAYER_ID), (&self.names, PLAYER)] {
            if let Some(pattern) = pattern {
                change(pattern, &|_| by.to_string());
            }
        }
        without_addresses(line)
    }
}

/// How the game says who plays. Each finds a `name`, and some an `id`.
static NAMES: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    [
        r"Setting user: (?P<name>\w{2,16})\b",
        r"UUID of player (?P<name>\w{2,16}) is (?P<id>[0-9a-fA-F-]{32,36})\b",
        r"[\s:](?P<name>\w{2,16})\[/[^\]]*\] logged in with entity id",
        r"--username[\s,=]+(?P<name>\w{2,16})\b|--uuid[\s,=]+(?P<id>[0-9a-fA-F-]{32,36})\b",
    ]
    .map(pattern)
});
/// A player in the lists of a crash report. What it says before the bracket is
/// the name of a class, which each version and loader has its own for.
static PLAYERS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"\['(?P<name>\w{2,16})'/\d+(?:, uuid='(?P<id>[0-9a-fA-F-]{32,36})')?")
});
static EMAILS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"\b[\w.+-]+@([\w-]+(?:\.[\w-]+)*\.[A-Za-z]{2,})\b"));
/// Names with spaces are common here, so everything until the next `\` is one.
static WINDOWS_PATHS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?i)(\b[a-z]:[\\/]+(?:Users|Documents and Settings)[\\/]+)(?:[^\\/:*?"<>|\r\n]+\b|[^\\/:*?"<>|\s]+)"#,
    )
});
static UNIX_PATHS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"((?:^|[^\w])(?:(?:/var)?/home|/Users|(?:/run)?/media)/)[^/\s:"'<>,;)\]]+"#)
});
/// Java's own report lists these, each on its own line.
static VARIABLES: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^(\s*(?:USER|USERNAME|LOGNAME|HOSTNAME|COMPUTERNAME|USERDOMAIN\w*)=).+$")
});
/// One amid other text.
static USER_NAMES: LazyLock<Regex> = LazyLock::new(|| pattern(r"(\bUSERNAME=)\S+"));
/// The addresses of servers that have a name.
static SERVERS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(Connecting to |--(?:server|quickPlayMultiplayer)[\s,=]+)[^\s,\]]+")
});
static OPTIONS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(--(?:username|uuid|xuid|clientId)[\s,=]+)[^\s,\]]+"));
static ADDRESSES: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"\d{1,3}(?:\.\d{1,3}){3}|[0-9A-Fa-f]{0,4}:[0-9A-Fa-f:]*:[0-9A-Fa-f:.]*")
});

/// Whether this line of a crash report names the players of a world. Others name
/// creatures the same way.
fn lists_players(line: &str) -> bool {
    let line = line.trim_start();
    line.starts_with("All players:") || line.starts_with("Player Count:")
}

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a valid pattern")
}

/// Finds every one of `words` where it stands alone.
fn any_of<'a>(words: impl Iterator<Item = &'a str>) -> Option<Regex> {
    let words: Vec<_> = words.map(regex::escape).collect();
    if words.is_empty() {
        return None;
    }
    // With thousands of names it can get too long. Then nothing may go out.
    let pattern = format!(r"(?i)\b(?:{})\b", words.join("|"));
    Some(Regex::new(&pattern).unwrap_or_else(|_| Regex::new(r"\w+").expect("a valid pattern")))
}

/// Finds the folder with either slash, however often that is written.
fn anywhere(folder: &Path) -> Option<Regex> {
    let mut parts = Vec::new();
    for component in folder.components() {
        match component {
            Component::Prefix(prefix) => {
                parts.push(regex::escape(&prefix.as_os_str().to_string_lossy()))
            }
            Component::RootDir => parts.push(String::new()),
            Component::Normal(part) => parts.push(regex::escape(&part.to_string_lossy())),
            Component::CurDir | Component::ParentDir => return None,
        }
    }
    // A user without a home has `/`.
    if parts.iter().filter(|part| !part.is_empty()).count() == 0 {
        return None;
    }
    let path = parts
        .join(r"[\\/]+")
        .replacen(r"[\\/]+[\\/]+", r"[\\/]+", 1);
    let case = if cfg!(windows) { "(?i)" } else { "" };
    Regex::new(&format!(r"{case}{path}([^\w-]|$)")).ok()
}

/// `create@0.5.1.jar` is how Forge writes a mod.
fn is_email(domain: &str) -> bool {
    let is_file = [".jar", ".class", ".json"]
        .iter()
        .any(|end| domain.ends_with(end));
    !is_file && !domain.starts_with(|c: char| c.is_ascii_digit())
}

fn without_addresses(line: String) -> String {
    let mut hidden = String::new();
    let mut at = 0;
    for found in ADDRESSES.find_iter(&line) {
        let Some(range) = address_in(&line, found.range()) else {
            continue;
        };
        hidden.push_str(&line[at..range.start]);
        hidden.push_str(ADDRESS);
        at = range.end;
    }
    if at == 0 {
        return line;
    }
    hidden.push_str(&line[at..]);
    hidden
}

/// Where the address in `found` is, if it is one that says something. A version
/// can look the same.
fn address_in(line: &str, found: Range<usize>) -> Option<Range<usize>> {
    let text = &line[found.clone()];
    let trimmed = text.trim_end_matches('.');
    let trimmed = match trimmed.strip_suffix(':') {
        Some(before) if !before.ends_with(':') => before,
        _ => trimmed,
    };
    let range = found.start..found.start + trimmed.len();
    let (before, after) = (&line[..range.start], &line[range.end..]);
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    if before.ends_with(|c: char| is_part(c) || c == '-' || c == '.')
        || after.starts_with(|c: char| is_part(c) || c == '-' || c == '+')
        || before
            .trim_end_matches([' ', ':'])
            .to_ascii_lowercase()
            .ends_with("version")
    {
        return None;
    }
    let says_something = match trimmed.parse().ok()? {
        IpAddr::V4(address) => !address.is_loopback() && address != Ipv4Addr::UNSPECIFIED,
        IpAddr::V6(address) => {
            // `::add` is code.
            !address.is_loopback()
                && address != Ipv6Addr::UNSPECIFIED
                && trimmed.contains(|c: char| c.is_ascii_digit())
        }
    };
    says_something.then_some(range)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: Uuid = Uuid::from_u128(0x0123_4567_89ab_4def_8123_4567_89ab_cdef);

    fn hidden(lines: &[&str]) -> Vec<String> {
        let players = vec![("AlexBuilds".to_string(), ID)];
        let private = Private::with_home(players, Some(Path::new("/srv/people/alex")));
        let hiding = private.look_through(lines.iter().copied());
        lines.iter().map(|line| hiding.hide(line)).collect()
    }

    fn one(line: &str) -> String {
        hidden(&[line]).remove(0)
    }

    #[test]
    fn players_are_hidden_wherever_they_are_named() {
        let lines = [
            "[12:00:00] [main/INFO]: Setting user: Steve_99",
            "UUID of player Sam is 11111111-2222-4333-8444-555555555555",
            "Sam[/127.0.0.1:0] logged in with entity id 1",
            "<Steve_99> hi sam, not samuel",
            "saves/x/playerdata/11111111-2222-4333-8444-555555555555.dat",
            "alexbuilds 0123456789ab4def8123456789abcdef 01234567-89ab-4def-8123-456789abcdef",
            "--username Kim --uuid 99999999222243338444555555555555 --xuid 1 --version 1.21.1",
            "Kim left the game",
            "Setting user: Player",
        ];
        assert_eq!(
            hidden(&lines),
            [
                "[12:00:00] [main/INFO]: Setting user: <player>",
                "UUID of player <player> is <player id>",
                "<player>[/127.0.0.1:0] logged in with entity id 1",
                "<<player>> hi <player>, not samuel",
                "saves/x/playerdata/<player id>.dat",
                "<player> <player id> <player id>",
                "--username <player> --uuid <player> --xuid <player> --version 1.21.1",
                "<player> left the game",
                "Setting user: Player",
            ]
        );
    }

    #[test]
    fn a_crash_report_alone_hides_its_players() {
        let private = Private::with_home(Vec::new(), None);
        let lines = [
            "\tAll players: 2 total; [class_746['Alex'/123, l='ClientLevel', x=1.00], gkh['Kim_1'/7, l='ClientLevel', x=1.00]]",
            "\tPlayer Count: 1 / 8; [ServerPlayer['Sam'/9, uuid='11111111-2222-4333-8444-555555555555', l='ServerLevel[Home]']]",
            "\tEntity: Pig['Pig'/12, l='ServerLevel[Home]']",
            "alex, kim_1 and Sam of 11111111222243338444555555555555 rode a Pig",
        ];
        let hiding = private.look_through(lines.iter().copied());
        assert_eq!(
            lines.map(|line| hiding.hide(line)),
            [
                "\tAll players: 2 total; [class_746['<player>'/123, l='ClientLevel', x=1.00], gkh['<player>'/7, l='ClientLevel', x=1.00]]",
                "\tPlayer Count: 1 / 8; [ServerPlayer['<player>'/9, uuid='<player id>', l='ServerLevel[Home]']]",
                "\tEntity: Pig['Pig'/12, l='ServerLevel[Home]']",
                "<player>, <player> and <player> of <player id> rode a Pig",
            ]
        );
    }

    #[test]
    fn the_user_of_the_computer_is_hidden_in_paths() {
        for (line, expected) in [
            ("/home/ada/.minecraft/a", "/home/<user>/.minecraft/a"),
            ("in /home/ada", "in /home/<user>"),
            ("file:///var/home/ada/a", "file:///var/home/<user>/a"),
            ("/Users/ada/Library", "/Users/<user>/Library"),
            ("/run/media/ada/Disk/a", "/run/media/<user>/Disk/a"),
            (
                r"C:\Users\John Smith\AppData\a",
                r"C:\Users\<user>\AppData\a",
            ),
            (r"d:\\users\\John\\a", r"d:\\users\\<user>\\a"),
            ("C:/Users/John/a", "C:/Users/<user>/a"),
            ("/srv/people/alex/a", "<home>/a"),
            ("/srv/people/alexander/a", "/srv/people/alexander/a"),
            ("USERNAME=John Smith", "USERNAME=<user>"),
            ("a USERNAME=John b", "a USERNAME=<user> b"),
            ("COMPUTERNAME=JOHNS-PC", "COMPUTERNAME=<user>"),
            ("assets/minecraft/home/x", "assets/minecraft/home/x"),
        ] {
            assert_eq!(one(line), expected);
        }
        assert!(anywhere(Path::new("/")).is_none());
    }

    #[test]
    fn addresses_are_hidden_and_versions_stay() {
        for (line, expected) in [
            (
                "Connecting to play.example.org, 25565",
                "Connecting to <address>, 25565",
            ),
            ("from /203.0.113.7:51234.", "from /<address>:51234."),
            ("to [2001:db8::7]:25565", "to [<address>]:25565"),
            ("at fe80::1%eth0", "at <address>%eth0"),
            ("me@example.org wrote", "<email> wrote"),
            ("--accessToken a.b.c", "--accessToken ********"),
        ] {
            assert_eq!(one(line), expected);
        }
        for line in [
            "[12:01:07] [main/INFO]: Loading 3 mods",
            "bound to 127.0.0.1:25565 and 0.0.0.0 and ::1",
            "fabric-api-0.92.2.1.jar",
            "Forge version: 14.23.5.2860, then",
            "v1.2.3.4 1.2.3.4-beta",
            "TRANSFORMER/create@0.5.1.jar/a.B",
            "std::add ::add a::b",
        ] {
            assert_eq!(one(line), line);
        }
    }
}
