//! What can be played, as one list: every modpack, and every Minecraft that has
//! none. Which instance is in which entry is decided here and nowhere else.
//!
//! An instance that modpacks are bound to is in the entry of one of them, its
//! owner. Another is in the entry of the modpack that would be played with it,
//! and what is left has entries of its own. So each instance that can be read
//! is in exactly one entry. The user never hears of an owner: every modpack
//! that is played with an instance says whom it shares it with.

use std::cmp::Reverse;

use chrono::{DateTime, Utc};
use quadrant_core::launcher::places::{PackPlaces, Place};
use quadrant_host::launcher::{InstanceInfo, InstanceState, instance_name};

/// One thing that can be played.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Pack(PackEntry),
    /// A Minecraft without a modpack: the instance with this id.
    Own(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackEntry {
    pub pack: String,
    /// The instance it is played with, once it has one.
    pub plays: Option<String>,
    /// Whether this is the one entry that instance is in.
    pub owns: bool,
    /// The other modpacks that are played with it, by name.
    pub shared_with: Vec<String>,
}

/// `packs` in their order, then every instance that none of them owns.
pub fn entries<'a>(
    packs: impl IntoIterator<Item = &'a str>,
    instances: &[InstanceInfo],
) -> Vec<Entry> {
    let packs: Vec<_> = packs.into_iter().collect();
    let bound: Vec<_> = packs.iter().map(|pack| bound_to(pack, instances)).collect();
    let plays: Vec<_> = packs
        .iter()
        .zip(&bound)
        .map(|(pack, to)| to.or_else(|| running(pack, instances, &bound)))
        .collect();
    let players = |instance: usize| {
        let all = packs.iter().zip(&plays);
        let mut names: Vec<_> = all
            .filter(|(_, plays)| **plays == Some(instance))
            .map(|(pack, _)| *pack)
            .collect();
        names.sort_by_key(|name| (name.to_lowercase(), *name));
        names
    };
    let owner = |instance: usize| {
        let names = players(instance);
        let named = names
            .iter()
            .find(|pack| instance_name(pack) == instances[instance].instance.name);
        named.or(names.first()).copied()
    };
    let owners: Vec<_> = (0..instances.len()).map(owner).collect();

    let of_packs = packs.iter().zip(&plays).map(|(pack, plays)| {
        let others = |instance: usize| {
            let names = players(instance).into_iter();
            names.filter(|name| name != pack).map(str::to_string)
        };
        Entry::Pack(PackEntry {
            pack: pack.to_string(),
            plays: plays.map(|instance| instances[instance].instance.id().to_string()),
            owns: plays.is_some_and(|instance| owners[instance] == Some(*pack)),
            shared_with: plays
                .map(|instance| others(instance).collect())
                .unwrap_or_default(),
        })
    });
    let own = instances.iter().zip(&owners);
    let own = own
        .filter(|(_, owner)| owner.is_none())
        .map(|(info, _)| Entry::Own(info.instance.id().to_string()));
    of_packs.chain(own).collect()
}

/// The place in the list of the instance the modpack is always played with. A
/// file changed by hand can name it in a second one, which doesn't count.
fn bound_to(pack: &str, instances: &[InstanceInfo]) -> Option<usize> {
    let mut all = instances.iter();
    all.position(|info| info.instance.is_bound_to(pack))
}

/// The place in the list of the instance that has the modpack, and is best to
/// play it with. One that others are `bound` to is theirs.
fn running(pack: &str, instances: &[InstanceInfo], bound: &[Option<usize>]) -> Option<usize> {
    let with_it = instances.iter().enumerate().filter(|(place, info)| {
        info.modpack.as_deref() == Some(pack) && !bound.contains(&Some(*place))
    });
    with_it
        .max_by_key(|(_, info)| (info.suits_its_modpack(), info.instance.id()))
        .map(|(place, _)| place)
}

/// What the instance of an entry does now.
#[derive(Clone, Debug, PartialEq)]
pub enum Doing<'a> {
    Nothing,
    /// The entry's game runs or is installed.
    Here(&'a InstanceInfo),
    /// Another entry's, with the same instance.
    Elsewhere(&'a InstanceInfo),
}

/// An instance that does something does it for exactly one entry.
pub fn doing<'a>(entry: &Entry, instances: &'a [InstanceInfo]) -> Doing<'a> {
    let id = match entry {
        Entry::Pack(entry) => entry.plays.as_ref(),
        Entry::Own(id) => Some(id),
    };
    let info = id.and_then(|id| instances.iter().find(|info| info.instance.id() == id));
    let Some(info) = info.filter(|info| info.state != InstanceState::Idle) else {
        return Doing::Nothing;
    };
    let is_here = match entry {
        Entry::Own(_) => true,
        Entry::Pack(entry) => match &info.modpack {
            Some(runs) if *runs == entry.pack => true,
            Some(runs) if entry.shared_with.contains(runs) => false,
            // It runs something that isn't played with it any more.
            _ => entry.owns,
        },
    };
    match is_here {
        true => Doing::Here(info),
        false => Doing::Elsewhere(info),
    }
}

/// The instance whose last game was this entry's: another modpack that shares it
/// may have been played last.
pub fn its_game<'a>(entry: &Entry, instances: &'a [InstanceInfo]) -> Option<&'a InstanceInfo> {
    let (id, pack) = match entry {
        Entry::Own(id) => (id, None),
        Entry::Pack(entry) => (entry.plays.as_ref()?, Some(&entry.pack)),
    };
    let info = instances.iter().find(|info| info.instance.id() == id)?;
    (pack.is_none() || info.modpack.as_ref() == pack).then_some(info)
}

/// When the entry was last played or applied.
pub fn last_used(
    entry: &Entry,
    instances: &[InstanceInfo],
    used: &PackPlaces,
) -> Option<DateTime<Utc>> {
    match entry {
        Entry::Own(_) => its_game(entry, instances)?.instance.last_played,
        Entry::Pack(entry) => {
            let at = used.get(&entry.pack).and_then(|used| used.at);
            at.max(last_played(entry, instances, used))
        }
    }
}

/// When the modpack was last played with its instance. A modpack that has it now
/// needn't be the one that was played then: it can have been tried only.
pub fn last_played(
    entry: &PackEntry,
    instances: &[InstanceInfo],
    used: &PackPlaces,
) -> Option<DateTime<Utc>> {
    let known = used.get(&entry.pack).and_then(|used| used.played);
    let id = entry.plays.as_ref();
    let info = id.and_then(|id| instances.iter().find(|info| info.instance.id() == id));
    let has_it = info.filter(|info| info.modpack.as_ref() == Some(&entry.pack));
    let last = has_it.and_then(|info| info.instance.last_played);
    let is_anothers = |at: &DateTime<Utc>| {
        let mut others = used.iter().filter(|(pack, _)| **pack != entry.pack);
        others.any(|(_, used)| used.played == Some(*at))
    };
    known.max(last.filter(|at| !is_anothers(at)))
}

/// The modpacks whose games run, with when those started.
pub fn started(instances: &[InstanceInfo]) -> Vec<(String, DateTime<Utc>)> {
    let games = instances.iter().filter_map(|info| match &info.state {
        InstanceState::Running { game } => Some((info.modpack.clone()?, game.started)),
        _ => None,
    });
    games.collect()
}

/// The place in the list of the entry on top: what runs, else what is
/// installed, else what was used last, else what is `applied` in the Minecraft
/// folder. `None` when nothing was used yet.
pub fn on_top(
    entries: &[Entry],
    instances: &[InstanceInfo],
    used: &PackPlaces,
    applied: Option<&str>,
) -> Option<usize> {
    let greatest = |rank: &dyn Fn(&Entry) -> Option<DateTime<Utc>>| {
        let ranked = entries.iter().enumerate();
        ranked
            .filter_map(|(place, entry)| Some((rank(entry)?, Reverse(place))))
            .max()
            .map(|(_, Reverse(place))| place)
    };
    let started = |entry: &Entry| match doing(entry, instances) {
        Doing::Here(InstanceInfo {
            state: InstanceState::Running { game },
            ..
        }) => Some(game.started),
        _ => None,
    };
    let installs = |entry: &Entry| matches!(doing(entry, instances), Doing::Here(_));
    let is_applied = |entry: &Entry| match entry {
        Entry::Pack(entry) => Some(entry.pack.as_str()) == applied,
        Entry::Own(_) => false,
    };
    greatest(&started)
        .or_else(|| entries.iter().position(installs))
        .or_else(|| greatest(&|entry| last_used(entry, instances, used)))
        .or_else(|| entries.iter().position(is_applied))
}

/// What the main button of an entry does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Main {
    Play {
        /// The instance to play with, or `None` to make one.
        to: Option<String>,
    },
    Apply(Place),
    Applied(Place),
    /// Ends the install of this instance.
    Cancel(String),
    /// Ends the game of this instance.
    Stop(String),
    /// Play, but another modpack is played with that instance now.
    Taken,
    /// Play, but it isn't known whether there is an instance. Making one could
    /// hide the worlds of one that is there.
    Unknown,
}

/// `place` is where the modpack goes, which is Quadrant if the one that was
/// chosen is gone, and `applied` whether it is there. `known` is whether the
/// instances could be read and aren't being read again.
pub fn main_button(
    entry: &Entry,
    doing: &Doing,
    place: &Place,
    applied: bool,
    known: bool,
) -> Main {
    if let Doing::Here(info) = doing {
        let id = info.instance.id().to_string();
        return match info.state {
            InstanceState::Installing { .. } => Main::Cancel(id),
            _ => Main::Stop(id),
        };
    }
    let entry = match entry {
        Entry::Own(id) => {
            return Main::Play {
                to: Some(id.clone()),
            };
        }
        Entry::Pack(entry) => entry,
    };
    match (place, doing) {
        (Place::Minecraft | Place::Prism(_), _) if applied => Main::Applied(place.clone()),
        (Place::Minecraft | Place::Prism(_), _) => Main::Apply(place.clone()),
        (Place::Quadrant, Doing::Elsewhere(_)) => Main::Taken,
        (Place::Quadrant, _) if entry.plays.is_none() && !known => Main::Unknown,
        (Place::Quadrant, _) => Main::Play {
            to: entry.plays.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;
    use quadrant_core::{
        events::{PlayingAs, RunningGame},
        launcher::{instance::Instances, places::UsedPlace},
        models::ModLoader,
    };
    use quadrant_host::launcher::PackGame;
    use serde_json::json;

    fn at(minutes: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + TimeDelta::minutes(minutes)
    }

    /// An instance that is called by its id, as the host reads one.
    fn info(id: &str) -> InstanceInfo {
        bound(id, &[])
    }

    fn bound(id: &str, packs: &[&str]) -> InstanceInfo {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("instances").join(id);
        std::fs::create_dir_all(&folder).unwrap();
        let file = json!({
            "format": 1, "name": id, "minecraftVersion": "1.21.1",
            "boundModpacks": packs, "created": at(0),
        });
        std::fs::write(folder.join("instance.json"), file.to_string()).unwrap();
        InstanceInfo {
            instance: Instances::new(dir.path()).get(id).unwrap(),
            modpack: None,
            made_for: None,
            stray_mods: None,
            world_picture: None,
            state: InstanceState::Idle,
        }
    }

    trait With: Sized {
        fn runs(self, pack: &str) -> Self;
        fn named(self, name: &str) -> Self;
        fn played(self, minutes: i64) -> Self;
        /// Its modpack is for another game.
        fn unsuited(self) -> Self;
        fn installing(self) -> Self;
        fn running(self, since: i64) -> Self;
    }

    impl With for InstanceInfo {
        fn runs(mut self, pack: &str) -> Self {
            self.modpack = Some(pack.to_string());
            self
        }

        fn named(mut self, name: &str) -> Self {
            self.instance.name = name.to_string();
            self
        }

        fn played(mut self, minutes: i64) -> Self {
            self.instance.last_played = Some(at(minutes));
            self
        }

        fn unsuited(mut self) -> Self {
            self.made_for = Some(PackGame {
                minecraft_version: "1.20.1".to_string(),
                loader: Some(ModLoader::Fabric),
            });
            self
        }

        fn installing(mut self) -> Self {
            self.state = InstanceState::Installing { progress: None };
            self
        }

        fn running(mut self, since: i64) -> Self {
            let game = RunningGame {
                started: at(since),
                player: PlayingAs::Demo,
                minecraft_version: "1.21.1".to_string(),
                loader: None,
                java: 21,
            };
            self.state = InstanceState::Running { game };
            self
        }
    }

    /// A modpack that has `plays` for itself, or none.
    fn alone(pack: &str, plays: Option<&str>) -> Entry {
        shared(pack, plays, plays.is_some(), &[])
    }

    fn shared(pack: &str, plays: Option<&str>, owns: bool, with: &[&str]) -> Entry {
        Entry::Pack(PackEntry {
            pack: pack.to_string(),
            plays: plays.map(str::to_string),
            owns,
            shared_with: with.iter().map(ToString::to_string).collect(),
        })
    }

    fn own(id: &str) -> Entry {
        Entry::Own(id.to_string())
    }

    fn of(packs: &[&str], instances: &[InstanceInfo]) -> Vec<Entry> {
        entries(packs.iter().copied(), instances)
    }

    #[test]
    fn a_modpack_without_an_instance_has_none() {
        assert_eq!(of(&["X"], &[]), [alone("X", None)]);
        assert!(of(&[], &[]).is_empty());
    }

    #[test]
    fn a_bound_instance_is_the_modpacks_whatever_it_runs() {
        assert_eq!(of(&["X"], &[bound("a", &["X"])]), [alone("X", Some("a"))]);
        let elsewhere = bound("a", &["Y"]).runs("X");
        assert_eq!(
            of(&["X", "Y"], &[elsewhere]),
            [alone("X", None), alone("Y", Some("a"))]
        );
        // Another that runs it doesn't come first.
        let instances = [info("a").runs("X").played(9), bound("b", &["X"])];
        assert_eq!(of(&["X"], &instances), [alone("X", Some("b")), own("a")]);
    }

    #[test]
    fn of_several_that_run_a_modpack_the_best_one_is_taken() {
        let old = info("a").runs("X").played(1);
        let new = info("b").runs("X").played(2);
        let other_game = info("c").runs("X").played(3).unsuited();
        assert_eq!(
            of(&["X"], &[old, new, other_game]),
            [alone("X", Some("b")), own("a"), own("c")]
        );
        let [first, second] = [info("a").runs("X"), info("b").runs("X")];
        for instances in [[first.clone(), second.clone()], [second, first]] {
            assert_eq!(of(&["X"], &instances), [alone("X", Some("b")), own("a")]);
        }
    }

    #[test]
    fn an_instance_without_a_modpack_that_is_there_has_its_own_entry() {
        let instances = [
            info("z"),
            info("a"),
            bound("b", &["gone"]),
            info("c").runs("gone"),
            info("d").runs("free"),
        ];
        let expected = ["z", "a", "b", "c", "d"].map(own);
        assert_eq!(of(&[], &instances), expected);

        let bound_to_none = bound("a", &["gone"]).runs("X");
        assert_eq!(of(&["X"], &[bound_to_none]), [alone("X", Some("a"))]);
    }

    #[test]
    fn a_shared_instance_is_in_one_entry_and_every_modpack_names_the_others() {
        for runs in ["X", "Y", "Z"] {
            let instance = bound("a", &["X", "Y", "Z"]).runs(runs);
            let by_name = [
                shared("Z", Some("a"), false, &["X", "Y"]),
                shared("Y", Some("a"), false, &["X", "Z"]),
                shared("X", Some("a"), true, &["Y", "Z"]),
            ];
            assert_eq!(
                of(&["Z", "Y", "X"], std::slice::from_ref(&instance)),
                by_name
            );
            let named = [
                shared("X", Some("a"), false, &["Y"]),
                shared("Y", Some("a"), true, &["X"]),
            ];
            assert_eq!(of(&["X", "Y"], &[instance.named("Y")]), named);
        }
        // The name of an instance is cut off.
        let long = "Y".repeat(120);
        let instance = bound("a", &["X", &long]).named(&long[..100]);
        let owners = of(&["X", &long], &[instance]);
        assert!(matches!(&owners[1], Entry::Pack(entry) if entry.owns));
    }

    #[test]
    fn a_modpack_that_two_files_name_is_played_with_the_first() {
        let instances = [bound("a", &["X"]), bound("b", &["X"]).runs("X")];
        assert_eq!(of(&["X"], &instances), [alone("X", Some("a")), own("b")]);
    }

    #[test]
    fn an_instance_stays_when_its_modpack_is_renamed_or_deleted() {
        let renamed = bound("a", &["New"]).runs("New");
        assert_eq!(of(&["New"], &[renamed]), [alone("New", Some("a"))]);
        assert_eq!(of(&[], &[info("a")]), [own("a")]);
        let still_shared = bound("a", &["Y"]).named("X");
        assert_eq!(of(&["Y"], &[still_shared]), [alone("Y", Some("a"))]);
    }

    /// Every way in which up to three instances can be bound to and run three
    /// modpacks, of which some can be missing.
    #[test]
    fn every_instance_is_in_exactly_one_entry() {
        const PACKS: [&str; 3] = ["p", "q", "r"];
        let kinds = |id: &str, name: &str| -> Vec<_> {
            (0..8)
                .flat_map(|set| {
                    let packs = PACKS.iter().enumerate();
                    let packs: Vec<_> = packs
                        .filter(|(place, _)| set & (1 << place) != 0)
                        .map(|(_, pack)| *pack)
                        .collect();
                    let instance = bound(id, &packs).named(name).running(1);
                    let running = PACKS.map(|pack| instance.clone().runs(pack));
                    std::iter::once(instance).chain(running)
                })
                .collect()
        };
        let kinds = [kinds("a", "q"), kinds("b", "x"), kinds("c", "p")];
        let check = |packs: &[&str], instances: &[InstanceInfo]| {
            let entries = of(packs, instances);
            let case = || format!("{packs:?} {instances:?} {entries:?}");
            let of_packs: Vec<_> = entries
                .iter()
                .filter_map(|entry| match entry {
                    Entry::Pack(entry) => Some(entry),
                    Entry::Own(_) => None,
                })
                .collect();
            let names = of_packs.iter().map(|entry| entry.pack.as_str());
            assert!(names.eq(packs.iter().copied()), "{}", case());
            for info in instances {
                let id = info.instance.id();
                let owned = of_packs
                    .iter()
                    .filter(|entry| entry.owns && entry.plays.as_deref() == Some(id));
                let own = entries
                    .iter()
                    .filter(|entry| **entry == Entry::Own(id.into()));
                assert_eq!(owned.count() + own.count(), 1, "{}", case());
                let here = entries.iter().filter(
                    |entry| matches!(doing(entry, instances), Doing::Here(here) if here == info),
                );
                assert_eq!(here.count(), 1, "{}", case());
            }
            for entry in &of_packs {
                let is_there = |id: &String| instances.iter().any(|info| info.instance.id() == id);
                assert!(entry.plays.as_ref().is_none_or(is_there), "{}", case());
                assert!(!entry.owns || entry.plays.is_some(), "{}", case());
                let others = of_packs.iter().filter(|other| {
                    other.pack != entry.pack && other.plays.is_some() && other.plays == entry.plays
                });
                let others = others.map(|other| &other.pack);
                assert!(others.eq(&entry.shared_with), "{}", case());
            }
        };
        for count in 0..=PACKS.len() {
            let packs = &PACKS[..count];
            check(packs, &[]);
            for a in &kinds[0] {
                check(packs, std::slice::from_ref(a));
                for b in &kinds[1] {
                    let mut instances = vec![a.clone(), b.clone()];
                    check(packs, &instances);
                    if count == 2 {
                        for c in &kinds[2] {
                            instances.truncate(2);
                            instances.push(c.clone());
                            check(packs, &instances);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_game_runs_for_the_modpack_it_was_started_for() {
        let here = |packs: &[&str], instance: InstanceInfo| -> Vec<_> {
            let instances = [instance];
            let entries = of(packs, &instances);
            let doing = entries.iter().map(|entry| match doing(entry, &instances) {
                Doing::Nothing => "nothing",
                Doing::Here(_) => "here",
                Doing::Elsewhere(_) => "elsewhere",
            });
            doing.collect()
        };
        let shared = || bound("a", &["X", "Y"]);
        assert_eq!(here(&["X", "Y"], shared().runs("Y")), ["nothing"; 2]);
        for (runs, expected) in [
            ("X", ["here", "elsewhere"]),
            ("Y", ["elsewhere", "here"]),
            // Of a modpack that is gone. X owns it.
            ("gone", ["here", "elsewhere"]),
        ] {
            assert_eq!(here(&["X", "Y"], shared().runs(runs).running(1)), expected);
            assert_eq!(
                here(&["X", "Y"], shared().runs(runs).installing()),
                expected
            );
        }
        let taken = bound("a", &["Y"]).runs("X").running(1);
        assert_eq!(here(&["X", "Y"], taken), ["nothing", "here"]);
        assert_eq!(here(&["X"], info("a").installing()), ["nothing", "here"]);
    }

    #[test]
    fn the_entry_on_top_is_what_runs_then_what_was_used_last() {
        let used = |all: &[(&str, i64)]| -> PackPlaces {
            let used = all.iter().map(|(pack, minutes)| {
                let used = UsedPlace {
                    place: Place::Minecraft,
                    at: Some(at(*minutes)),
                    played: None,
                };
                (pack.to_string(), used)
            });
            used.collect()
        };
        let top = |instances: &[InstanceInfo], places: &PackPlaces, applied: Option<&str>| {
            let entries = of(&["X", "Y", "Z"], instances);
            on_top(&entries, instances, places, applied).map(|place| match &entries[place] {
                Entry::Pack(entry) => entry.pack.clone(),
                Entry::Own(id) => id.clone(),
            })
        };
        let is = |name: &str| Some(name.to_string());

        assert_eq!(top(&[], &used(&[]), None), None);
        assert_eq!(top(&[info("a")], &used(&[]), None), None, "never played");
        assert_eq!(top(&[], &used(&[]), Some("Y")), is("Y"));
        assert_eq!(top(&[], &used(&[]), Some("gone")), None);
        assert_eq!(top(&[], &used(&[("Z", 1)]), Some("Y")), is("Z"));
        assert_eq!(
            top(&[], &used(&[("Z", 1), ("Y", 1)]), None),
            is("Y"),
            "a tie"
        );

        let played = [info("a").played(5), info("b").runs("X").played(4)];
        assert_eq!(top(&played, &used(&[("Z", 3)]), None), is("a"));
        assert_eq!(top(&played[1..], &used(&[("Z", 3)]), None), is("X"));
        assert_eq!(top(&played, &used(&[("X", 6), ("Z", 3)]), None), is("X"));

        // Y was applied later than X played with what they share.
        let shared = [bound("a", &["X", "Y"]).runs("X").played(5)];
        assert_eq!(top(&shared, &used(&[("Y", 6)]), None), is("Y"));
        assert_eq!(top(&shared, &used(&[("Y", 4)]), None), is("X"));

        let installs = [info("a").played(9), info("b").runs("Z").installing()];
        assert_eq!(top(&installs, &used(&[("Y", 99)]), Some("X")), is("Z"));
        let runs = [
            info("a").installing(),
            info("b").running(1),
            info("c").runs("Z").running(2),
            info("d").running(1),
        ];
        assert_eq!(top(&runs, &used(&[("Y", 99)]), Some("X")), is("Z"));
    }

    #[test]
    fn what_modpacks_share_is_played_by_one_of_them() {
        let played = |all: &[(&str, i64)]| -> PackPlaces {
            let used = all.iter().map(|(pack, minutes)| {
                let used = UsedPlace {
                    played: Some(at(*minutes)),
                    ..UsedPlace::default()
                };
                (pack.to_string(), used)
            });
            used.collect()
        };
        let times = |instance: InstanceInfo, used: &PackPlaces| {
            let instances = [instance];
            let entries = of(&["X", "Y"], &instances);
            let times = entries.iter().map(|entry| match entry {
                Entry::Pack(entry) => last_played(entry, &instances, used),
                Entry::Own(_) => None,
            });
            times.collect::<Vec<_>>()
        };
        let shared = || bound("a", &["X", "Y"]).played(5);
        // Nothing was seen of the game that ran then.
        let none = played(&[]);
        assert_eq!(times(shared().runs("X"), &none), [Some(at(5)), None]);
        // Y was played, then X was tried.
        let y = played(&[("Y", 5)]);
        for runs in ["X", "Y"] {
            assert_eq!(times(shared().runs(runs), &y), [None, Some(at(5))]);
        }
        let both = played(&[("X", 3), ("Y", 5)]);
        assert_eq!(
            times(shared().runs("X"), &both),
            [Some(at(3)), Some(at(5))],
            "each has a time of its own"
        );
        // X was played since by something that didn't tell.
        let since = shared().runs("X").played(9);
        assert_eq!(times(since, &both), [Some(at(9)), Some(at(5))]);
    }

    #[test]
    fn the_main_button_follows_where_the_entry_goes() {
        let prism = Place::Prism("p".to_string());
        let play = |to: Option<&str>| Main::Play {
            to: to.map(str::to_string),
        };
        let (idle, none) = ([bound("a", &["X", "Y"]).runs("X")], []);
        let runs = [bound("a", &["X", "Y"]).runs("X").running(1)];
        let installs = [bound("a", &["X", "Y"]).runs("X").installing()];
        let both = |id: &str, main: fn(String) -> Main| main(id.to_string());

        // Whose entry, over which instances, what it is with the place Quadrant
        // and with others.
        let table: [(&str, &[InstanceInfo], Main, bool); 6] = [
            ("X", &none, play(None), false),
            ("X", &idle, play(Some("a")), false),
            ("X", &runs, both("a", Main::Stop), true),
            ("X", &installs, both("a", Main::Cancel), true),
            ("Y", &runs, Main::Taken, false),
            ("Y", &installs, Main::Taken, false),
        ];
        for (pack, instances, quadrant, everywhere) in table {
            let entries = of(&["X", "Y"], instances);
            let entry = &entries[usize::from(pack == "Y")];
            let doing = doing(entry, instances);
            let main =
                |place: &Place, applied, known| main_button(entry, &doing, place, applied, known);
            assert_eq!(main(&Place::Quadrant, false, true), quadrant);
            for place in [&Place::Minecraft, &prism] {
                let [apply, applied] = match everywhere {
                    true => [quadrant.clone(), quadrant.clone()],
                    false => [Main::Apply(place.clone()), Main::Applied(place.clone())],
                };
                for known in [true, false] {
                    assert_eq!(main(place, false, known), apply);
                    assert_eq!(main(place, true, known), applied);
                }
            }
            // Only making one needs to know that there is none.
            let unknown = match instances.is_empty() {
                true => Main::Unknown,
                false => quadrant,
            };
            assert_eq!(main(&Place::Quadrant, false, false), unknown);
        }

        let own = own("a");
        let instances = [info("a")];
        let main = main_button(
            &own,
            &doing(&own, &instances),
            &Place::default(),
            false,
            false,
        );
        assert_eq!(main, play(Some("a")));
    }
}
