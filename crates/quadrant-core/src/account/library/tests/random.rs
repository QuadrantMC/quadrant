//! Three computers that do anything in any order.

use std::collections::BTreeSet;

use super::{
    expired::{files, pass},
    *,
};
use crate::modpacks::items::{PackItem, delete_mods};

/// The same numbers again for the same seed.
struct Random(u64);

impl Random {
    fn below(&mut self, end: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % end
    }
}

const TAGS: [&str; 3] = ["x", "y", "z"];
const SLOTS: [Option<&str>; 3] = [None, Some("a"), Some("b")];

/// Every word ever written is one of its own, so that none can hide.
#[derive(Default)]
struct Expected {
    words: BTreeSet<String>,
    /// Or nobody had their mod for a while.
    deleted_words: BTreeSet<String>,
    liked: BTreeSet<String>,
    unliked: BTreeSet<String>,
}

fn words_of(computer: &Computer) -> BTreeSet<String> {
    let texts = SLOTS.map(|slot| computer.text(slot));
    let words = texts.iter().flat_map(|text| text.split_whitespace());
    words.map(str::to_string).collect()
}

fn has_a(computer: &Computer) -> bool {
    let manifest = computer.open().manifest().unwrap().unwrap();
    manifest.mods.iter().any(|it| it.id == "a")
}

async fn sync_all_before_time_passes(
    computers: &[Computer],
    cloud: &Cloud,
    expected: &mut Expected,
) {
    for computer in computers {
        computer.sync().await;
    }
    // Without the mod on any of them, it leaves the account too.
    let stays = computers.iter().any(has_a).then_some(cloud);
    what_is_out_of_sight_may_go(computers, stays, expected);
}

/// The notes about a mod that these computers don't have, unless the account has
/// them.
fn what_is_out_of_sight_may_go(
    computers: &[Computer],
    account: Option<&Cloud>,
    expected: &mut Expected,
) {
    let kept: Vec<_> = computers.iter().map(files).collect();
    let mut seen: BTreeSet<_> = computers.iter().flat_map(words_of).collect();
    if let Some(note) = account.and_then(|it| it.note(&mod_key("a"))) {
        let words = note["text"].as_str().unwrap_or_default();
        seen.extend(words.split_whitespace().map(str::to_string));
    }
    let words = expected.words.iter().filter(|word| !seen.contains(*word));
    let may_go = words.filter(|word| kept.iter().any(|it| it.contains(*word)));
    expected.deleted_words.extend(may_go.cloned());
}

async fn step(
    at: usize,
    random: &mut Random,
    cloud: &Cloud,
    computers: &[Computer],
    expected: &mut Expected,
) {
    let it = &computers[random.below(3) as usize];
    let slot = SLOTS[random.below(3) as usize];
    let memory = it.dir.path().join("library.json");
    match random.below(26) {
        0..=2 => drop(it.try_sync().await),
        3..=5 if slot == Some("a") && !has_a(it) => {}
        3 | 4 => {
            let before = it.text(slot);
            if before.len() < 1500 {
                let word = format!("w{at}");
                let tags = TAGS.map(|tag| (random.below(2) == 0).then_some(tag));
                let tags: Vec<_> = tags.into_iter().flatten().collect();
                it.write(slot, format!("{before}\n{word}").trim(), &tags);
                expected.words.insert(word);
            }
        }
        5 => {
            let text = it.text(slot);
            let gone = text.split_whitespace().map(str::to_string);
            expected.deleted_words.extend(gone);
            it.write(slot, "", &[]);
        }
        6 => {
            let id = format!("f{}", random.below(12));
            if !it.favorites().contains(&id) {
                it.like(&id, at as i64);
                expected.unliked.remove(&id);
                expected.liked.insert(id);
            }
        }
        7 => {
            if let Some(id) = it.favorites().first() {
                it.unlike(id);
                expected.unliked.insert(id.clone());
            }
        }
        8 => {
            cloud.with(|kept| kept.cut_answers = 1);
            drop(it.try_sync().await);
            cloud.with(|kept| kept.cut_answers = 0);
        }
        // It ends after the notes are written and before the memory is.
        9 => {
            let before = std::fs::read(&memory).ok();
            drop(it.try_sync().await);
            match before {
                Some(before) => std::fs::write(&memory, before).unwrap(),
                None => drop(std::fs::remove_file(&memory)),
            }
        }
        10 => drop(std::fs::remove_file(&memory)),
        11 => {
            it.sync().await;
            what_is_out_of_sight_may_go(std::slice::from_ref(it), Some(cloud), expected);
            std::fs::remove_dir_all(it.pack()).unwrap();
            if random.below(2) == 0 {
                it.sync().await;
            }
            it.install();
        }
        12 => {
            for computer in computers {
                computer.sync().await;
            }
            cloud.with(|kept| kept.leave(PACK));
            if random.below(2) == 0 {
                it.sync().await;
            }
            cloud.with(|kept| kept.joined.insert(PACK.into()));
        }
        13 => {
            it.have_mods(&["b"]);
            it.sync().await;
            it.have_mods(&["a", "b"]);
        }
        14 if !has_a(it) => {}
        14 => {
            delete_mods(&it.open(), &[PackItem::of(&named_mod("a"))]).unwrap();
            if random.below(2) == 0 {
                it.sync().await;
            }
            it.have_mods(&["a", "b"]);
        }
        15 => {
            let other = Library::new(it.dir.path());
            let sync = other.sync(&it.account, it.sync_for(true));
            drop(tokio::join!(it.try_sync(), sync));
        }
        16 => {
            it.sync().await;
            let (saved, notes) = (it.dir.path().join("saved.json"), it.pack().join(NOTES));
            if saved.exists() && random.below(2) == 0 {
                std::fs::copy(&saved, &notes).unwrap();
            } else if notes.exists() {
                std::fs::copy(&notes, &saved).unwrap();
            }
        }
        18 => it.have_mods(&["b"]),
        19 => it.have_mods(&["a", "b"]),
        20 | 21 => {
            sync_all_before_time_passes(computers, cloud, expected).await;
            let all = [&computers[0], &computers[1], &computers[2]];
            pass(cloud, 1 + random.below(12) as usize, &all, &all).await;
        }
        // Back and gone again before anybody hears of it.
        22 if !has_a(it) => {
            it.have_mods(&["a", "b"]);
            it.tidy(cloud.with(|kept| kept.now));
            it.have_mods(&["b"]);
            it.tidy(cloud.with(|kept| kept.now));
        }
        22 => {}
        25 => {
            sync_all_before_time_passes(computers, cloud, expected).await;
            let now = cloud.with(|kept| kept.now);
            let years = TimeDelta::days(3650);
            it.tidy(if random.below(2) == 0 {
                now + years
            } else {
                now - years
            });
            if random.below(2) == 0 {
                it.try_sync().await.unwrap();
            }
            it.tidy(now);
        }
        #[cfg(unix)]
        23 | 24 => {
            use std::{fs::Permissions, os::unix::fs::PermissionsExt as _};
            sync_all_before_time_passes(computers, cloud, expected).await;
            let may_write = |mode| {
                std::fs::set_permissions(it.pack(), Permissions::from_mode(mode)).unwrap();
            };
            it.have_mods(if random.below(2) == 0 {
                &["b"]
            } else {
                &["a", "b"]
            });
            may_write(0o555);
            let all = [&computers[0], &computers[1], &computers[2]];
            pass(cloud, 1 + random.below(5) as usize, &all, &all).await;
            for it in all.iter().chain(&all) {
                it.sync().await;
            }
            let posts = cloud.with(|kept| kept.posts);
            for it in all {
                it.sync().await;
            }
            assert_eq!(
                cloud.with(|kept| kept.posts),
                posts,
                "nobody goes on asking"
            );
            may_write(0o755);
        }
        _ => {
            // Or what the backup lacks may be nowhere else.
            for computer in computers {
                computer.sync().await;
            }
            cloud.with(|kept| {
                kept.epoch = Some(format!("{at}"));
                kept.revision += 7;
                let lost = kept.items.keys().next().cloned();
                lost.map(|key| kept.items.remove(&key));
            });
        }
    }
}

#[tokio::test]
async fn nothing_is_lost_whatever_three_computers_do() {
    for seed in 1000..1030u64 {
        let cloud = Cloud::start();
        let computers = [Computer::new(), Computer::new(), Computer::new()];
        let mut random = Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut expected = Expected::default();
        for at in 0..30 {
            step(at, &mut random, &cloud, &computers, &mut expected).await;
        }
        for computer in &computers {
            computer.have_mods(&["a", "b"]);
        }
        for _ in 0..3 {
            for computer in &computers {
                computer.sync().await;
            }
        }
        for computer in &computers {
            let (words, favorites) = (words_of(computer), computer.favorites());
            let mut lost = expected.words.difference(&expected.deleted_words);
            assert!(lost.all(|word| words.contains(word)), "seed {seed}");
            let mut lost = expected.liked.difference(&expected.unliked);
            assert!(lost.all(|id| favorites.contains(id)), "seed {seed}");
            assert_eq!(words, words_of(&computers[0]), "seed {seed}");
            assert_eq!(favorites, computers[0].favorites(), "seed {seed}");
        }
        let posts = cloud.with(|kept| kept.posts);
        for computer in [&computers, &computers].into_iter().flatten() {
            computer.sync().await;
        }
        let asked = cloud.with(|kept| kept.posts) - posts;
        assert_eq!(asked, 0, "seed {seed}: nobody has more to say");
        // They know what the others know, so now a deletion is one.
        for slot in SLOTS {
            computers[0].write(slot, "", &[]);
        }
        for computer in &computers {
            computer.sync().await;
            let left = words_of(computer);
            assert!(left.is_empty(), "seed {seed}: {left:?}");
        }
        // And a note goes for good after its mod.
        let all = [&computers[0], &computers[1], &computers[2]];
        computers[0].write(Some("a"), "last", &[]);
        pass(&cloud, 1, &all, &all).await;
        all.iter().for_each(|it| it.have_mods(&["b"]));
        pass(&cloud, 32, &all, &all).await;
        assert!(cloud.note(&mod_key("a")).is_none(), "seed {seed}");
        for computer in all {
            assert!(!files(computer).contains("last"), "seed {seed}");
        }
    }
}
