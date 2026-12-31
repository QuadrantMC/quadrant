use std::{
    cell::Cell,
    fs,
    panic::{AssertUnwindSafe, catch_unwind},
};

use tempfile::{TempDir, tempdir};

use super::*;
use crate::{
    models::{InstalledMod, ModType},
    pack_dir::lock_packs,
    test_support::{content, seed_pack_named},
};

/// When something is in the way.
mod hindered;

thread_local! {
    static STEPS_LEFT: Cell<Option<usize>> = const { Cell::new(None) };
}

/// Ends the thread's work like a crash when a test wants it to end here.
pub(in crate::game_dir) fn step() {
    if let Some(left) = STEPS_LEFT.get() {
        assert!(left > 0, "cut short");
        STEPS_LEFT.set(Some(left - 1));
    }
}

/// Whether `work` was cut short after this many steps.
pub(in crate::game_dir) fn is_cut_short(steps: usize, work: impl FnOnce()) -> bool {
    STEPS_LEFT.set(Some(steps));
    let done = catch_unwind(AssertUnwindSafe(work));
    STEPS_LEFT.set(None);
    done.is_err()
}

pub(in crate::game_dir) struct Game {
    dir: TempDir,
}

impl Game {
    pub(in crate::game_dir) fn new() -> Self {
        let dir = tempdir().unwrap();
        fs::create_dir_all(dir.path().join("modpacks")).unwrap();
        Self { dir }
    }

    pub(in crate::game_dir) fn root(&self) -> &Path {
        self.dir.path()
    }

    pub(in crate::game_dir) fn game_dir(&self) -> GameDir {
        GameDir::minecraft(self.root())
    }

    /// A modpack that lists `files`, with what is in them.
    pub(in crate::game_dir) fn pack(
        &self,
        name: &str,
        listed: Vec<InstalledMod>,
        files: &[(&str, &str)],
    ) {
        let _ = fs::remove_dir_all(self.root().join("modpacks").join(name));
        seed_pack_named(self.root(), name, listed, files);
    }

    pub(in crate::game_dir) fn write(&self, path: &str, contents: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        // Another file, not other contents of a file that may have two names.
        let _ = fs::remove_file(&path);
        fs::write(path, contents).unwrap();
    }

    pub(in crate::game_dir) fn apply(&self, pack: &str) {
        let pack = PackDir::at(self.root(), pack);
        self.game_dir().link(&pack.lock().unwrap(), &pack).unwrap();
    }

    pub(in crate::game_dir) fn unapply(&self) {
        let lock = lock_packs(self.root()).unwrap();
        self.game_dir().unlink(&lock).unwrap();
    }

    fn absent(&self) -> AbsentContent {
        self.game_dir().absent_content(self.root()).unwrap()
    }

    pub(in crate::game_dir) fn refresh(&self) {
        self.game_dir().refresh_content(self.root()).unwrap();
    }

    /// The files in the game's own two folders, hidden ones too, and what is in
    /// them.
    fn files(&self) -> Vec<(String, String)> {
        let mut files = Vec::new();
        for kind in ContentKind::ALL {
            let Ok(entries) = fs::read_dir(self.root().join(kind.folder())) else {
                continue;
            };
            for path in entries.map(|entry| entry.unwrap().path()) {
                let name = path.strip_prefix(self.root()).unwrap().to_string_lossy();
                files.push((name.replace('\\', "/"), fs::read_to_string(&path).unwrap()));
            }
        }
        files.sort();
        files
    }

    fn has(&self, files: &[(&str, &str)]) {
        let owned = |(name, text): &(&str, &str)| (name.to_string(), text.to_string());
        assert_eq!(self.files(), files.iter().map(owned).collect::<Vec<_>>());
    }
}

/// The entry of a project, whose file is called `file` now.
pub(in crate::game_dir) fn entry(mod_type: ModType, id: &str, file: &str) -> InstalledMod {
    InstalledMod {
        id: id.to_string(),
        ..content(mod_type, file)
    }
}

/// A modpack with a file of each kind, one that is off and one nobody lists.
fn seed_first(game: &Game) {
    game.pack(
        "first",
        vec![
            entry(ModType::ResourcePack, "look", "Look.zip"),
            entry(ModType::ShaderPack, "glow", "Glow.zip"),
            entry(ModType::ResourcePack, "off", "Off.zip"),
            entry(ModType::ResourcePack, "both", "Both.zip"),
        ],
        &[
            // As an older version left it.
            ("Look.zip", "look 1"),
            ("shaderpacks/Glow.zip", "glow 1"),
            ("resourcepacks/Off.zip.disabled", "off"),
            ("resourcepacks/Both.zip", "the modpack's"),
            ("resourcepacks/Own.zip", "nobody lists it"),
        ],
    );
}

const PLACED: [(&str, &str); 5] = [
    ("resourcepacks/Both.zip", "the player's"),
    ("resourcepacks/Look.zip", "look 1"),
    ("resourcepacks/Mine.zip", "mine"),
    ("resourcepacks/Own.zip", "nobody lists it"),
    ("shaderpacks/Glow.zip", "glow 1"),
];

fn game_with_own_files() -> Game {
    let game = Game::new();
    seed_first(&game);
    game.write("resourcepacks/Mine.zip", "mine");
    game.write("resourcepacks/Both.zip", "the player's");
    game
}

const OWN: [(&str, &str); 2] = [
    ("resourcepacks/Both.zip", "the player's"),
    ("resourcepacks/Mine.zip", "mine"),
];

#[test]
fn a_modpacks_files_come_and_go_and_the_players_stay() {
    let game = game_with_own_files();
    for _ in 0..2 {
        game.apply("first");
        game.refresh();
        game.has(&PLACED);
        let absent = game.absent();
        assert_eq!(
            absent.kept_out,
            [FileInPack::read("resourcepacks/Both.zip").unwrap()]
        );
        assert_eq!(absent.missing, []);
        let of_pack = game
            .game_dir()
            .content_of_modpack(ContentKind::ResourcePack);
        let names = ["Both.zip", "Look.zip", "Mine.zip", "Own.zip"];
        assert_eq!(names.map(of_pack), [false, true, false, true]);
        for _ in 0..2 {
            game.unapply();
            game.has(&OWN);
            assert!(!game.root().join(FILE).exists());
        }
        let look = game.root().join("modpacks/first/resourcepacks/Look.zip");
        assert_eq!(fs::read_to_string(look).unwrap(), "look 1");
    }
}

#[test]
fn what_the_player_changed_is_not_taken_back() {
    let game = game_with_own_files();
    game.apply("first");
    game.write("resourcepacks/Look.zip", "changed");
    // Turned off, which it stays as long as the modpack has it.
    let glow = |name: &str| game.root().join("shaderpacks").join(name);
    fs::rename(glow("Glow.zip"), glow("Glow.zip.disabled")).unwrap();
    for _ in 0..2 {
        game.refresh();
        assert!(glow("Glow.zip.disabled").exists() && !glow("Glow.zip").exists());
    }
    assert_eq!(game.absent().kept_out.len(), 2);
    game.unapply();
    game.has(&[
        ("resourcepacks/Both.zip", "the player's"),
        ("resourcepacks/Look.zip", "changed"),
        ("resourcepacks/Mine.zip", "mine"),
    ]);
}

/// The same modpack after an update of all: one file has another name, one the
/// same name and other contents, one is gone, and the one that was off is on.
fn update_first(game: &Game) {
    game.pack(
        "first",
        vec![
            entry(ModType::ResourcePack, "look", "Look 2.zip"),
            entry(ModType::ShaderPack, "glow", "Glow.zip"),
            entry(ModType::ResourcePack, "off", "Off.zip"),
            entry(ModType::ResourcePack, "both", "Both.zip"),
        ],
        &[
            ("resourcepacks/Look 2.zip", "look 2"),
            ("shaderpacks/Glow.zip", "glow 2"),
            ("resourcepacks/Off.zip", "off"),
            ("resourcepacks/Both.zip", "the modpack's"),
        ],
    );
}

const UPDATED: [(&str, &str); 5] = [
    ("resourcepacks/Both.zip", "the player's"),
    ("resourcepacks/Look 2.zip", "look 2"),
    ("resourcepacks/Mine.zip", "mine"),
    ("resourcepacks/Off.zip", "off"),
    ("shaderpacks/Glow.zip", "glow 2"),
];

#[test]
fn an_update_takes_the_place_of_what_was_there_and_stays_chosen() {
    let game = game_with_own_files();
    game.apply("first");
    game.write(
        "options.txt",
        "resourcePacks:[\"vanilla\",\"file/Look.zip\",\"file/Mine.zip\"]\n",
    );
    update_first(&game);
    for _ in 0..2 {
        game.refresh();
        game.has(&UPDATED);
    }
    assert_eq!(
        fs::read_to_string(game.root().join("options.txt")).unwrap(),
        "resourcePacks:[\"vanilla\",\"file/Look 2.zip\",\"file/Mine.zip\"]\n"
    );
}

#[test]
fn an_update_of_what_the_player_turned_off_stays_off() {
    let game = Game::new();
    seed_first(&game);
    game.apply("first");
    for name in ["resourcepacks/Look.zip", "shaderpacks/Glow.zip"] {
        let path = game.root().join(name);
        fs::rename(&path, game.root().join(off_name(name))).unwrap();
    }
    update_first(&game);
    game.refresh();
    game.has(&[
        ("resourcepacks/Both.zip", "the modpack's"),
        ("resourcepacks/Look 2.zip.disabled", "look 2"),
        ("resourcepacks/Off.zip", "off"),
        ("shaderpacks/Glow.zip.disabled", "glow 2"),
    ]);
}

/// Cuts `change` short at every step there is, and goes on after it as the next
/// run would.
fn survives_every_cut(before: impl Fn(&Game), change: impl Fn(&Game), after: &[(&str, &str)]) {
    let mut steps = 0;
    loop {
        let game = game_with_own_files();
        before(&game);
        let was_cut_short = is_cut_short(steps, || change(&game));
        // Whatever happened, the player's files are there.
        let files = game.files();
        for (name, text) in OWN {
            assert!(
                files.contains(&(name.into(), text.into())),
                "{steps}: {files:?}"
            );
        }
        change(&game);
        game.has(after);
        // And nothing is forgotten that is Quadrant's.
        game.unapply();
        game.has(&OWN);
        if !was_cut_short {
            assert!(steps > 3, "nothing was cut short");
            return;
        }
        steps += 1;
    }
}

#[test]
fn putting_files_there_can_be_cut_short() {
    survives_every_cut(|_| {}, |game| game.apply("first"), &PLACED);
}

#[test]
fn taking_files_back_can_be_cut_short() {
    survives_every_cut(|game| game.apply("first"), Game::unapply, &OWN);
}

#[test]
fn an_update_can_be_cut_short() {
    let before = |game: &Game| {
        game.apply("first");
        update_first(game);
    };
    survives_every_cut(before, Game::refresh, &UPDATED);
}

#[test]
fn another_modpack_takes_only_the_place_of_the_first() {
    let before = |game: &Game| {
        game.apply("first");
        game.pack(
            "second",
            vec![entry(ModType::ShaderPack, "glow", "Glow.zip")],
            &[("shaderpacks/Glow.zip", "glow 3")],
        );
    };
    let after = [
        ("resourcepacks/Both.zip", "the player's"),
        ("resourcepacks/Mine.zip", "mine"),
        ("shaderpacks/Glow.zip", "glow 3"),
    ];
    survives_every_cut(before, |game| game.apply("second"), &after);
}

#[test]
fn a_modpack_that_is_gone_leaves_nothing_behind() {
    let game = game_with_own_files();
    game.apply("first");
    fs::remove_dir_all(game.root().join("modpacks/first")).unwrap();
    game.refresh();
    game.has(&OWN);
}

#[test]
fn a_record_that_lies_or_is_broken_costs_nobody_a_file() {
    let game = Game::new();
    game.write("resourcepacks/Mine.zip", "mine");
    game.write("saves/World/level.dat", "world");
    let sha512 = crate::fs::sha512_hex(b"world");
    let paths = [
        "../saves/World/level.dat",
        "saves/World/level.dat",
        "level.dat",
    ];
    let placed = paths
        .map(|file| serde_json::json!({"file": file, "sha512": sha512, "origin": {"file": file}}));
    let lie = serde_json::json!({ "placed": placed }).to_string();
    for record in [lie.as_str(), "{\"placed\": 1}", "", "\u{0}\u{0}"] {
        fs::write(game.root().join(FILE), record).unwrap();
        game.refresh();
        game.unapply();
        game.has(&[("resourcepacks/Mine.zip", "mine")]);
        assert!(game.root().join("saves/World/level.dat").exists());
    }

    // Without its record a file is the player's.
    seed_first(&game);
    game.apply("first");
    fs::write(game.root().join(FILE), "broken").unwrap();
    let there = game.files();
    game.unapply();
    assert_eq!(game.files(), there);
}

/// A file that is the player's own is never the modpack's, even with the same in
/// it.
#[test]
fn the_same_file_of_the_player_stays_after_the_modpack() {
    let game = Game::new();
    seed_first(&game);
    game.write("resourcepacks/Look.zip", "look 1");
    game.apply("first");
    assert!(game.absent().is_empty());
    game.unapply();
    game.has(&[("resourcepacks/Look.zip", "look 1")]);
}
