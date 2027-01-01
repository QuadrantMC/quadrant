use std::{fs, path::PathBuf};

use super::*;
use crate::{
    launcher::{
        broken_mod::{Answer, RoundKind, Verdict},
        instance::{InstanceLoader, NewInstance},
        options::InstanceOptions,
        worlds::tests::make_world,
    },
    models::{ModLoader, WhilePlaying},
    test_support::zip_of,
};

struct Player {
    dir: tempfile::TempDir,
    instances: Instances,
}

impl Player {
    /// With the instance `a`, where `looks` needs `iris`, `off` is off, and there
    /// is the world `Home`.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let instances = Instances::new(dir.path());
        let new = NewInstance {
            name: "a".into(),
            minecraft_version: "1.21.1".into(),
            loader: Some(InstanceLoader {
                kind: ModLoader::Fabric,
                version: Default::default(),
            }),
            options: InstanceOptions {
                pre_launch: Some("backup".into()),
                while_playing: Some(WhilePlaying::Quit),
                ..Default::default()
            },
        };
        instances.create(new).unwrap();
        let player = Self { dir, instances };
        put_mods(&player.game("a").join("mods"));
        player.write("a", "config/looks.json", "{}");
        player.write("a", "options.txt", "fov:1");
        player.write("a", "logs/latest.log", "log");
        for world in ["Home", "Away"] {
            make_world(&player.game("a"), world, world, "1.21.1");
        }
        player
    }

    fn game(&self, id: &str) -> PathBuf {
        self.instances.game_dir(id).unwrap().root().to_path_buf()
    }

    fn write(&self, id: &str, path: &str, text: &str) {
        let path = self.game(id).join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn mc_folder(&self) -> PathBuf {
        self.dir.path().join(".minecraft")
    }

    fn search(&self, world: Option<&str>) -> Result<Instance> {
        self.instances.start_search("a", &self.mc_folder(), world)
    }

    /// The mods that are on in the game of `id`.
    fn on(&self, id: &str) -> Vec<String> {
        let files = fs::read_dir(self.game(id).join("mods")).unwrap().flatten();
        let names = files.map(|file| file.file_name().into_string().unwrap());
        let mut names: Vec<_> = names.filter(|name| name.ends_with(".jar")).collect();
        names.sort();
        names
    }
}

fn put_mods(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    for (file, about) in [
        ("iris.jar", r#"{"id":"iris","name":"Iris"}"#),
        (
            "looks.jar",
            r#"{"id":"looks","name":"Looks","depends":{"iris":"*"}}"#,
        ),
        ("maps.jar", r#"{"id":"maps","name":"Maps"}"#),
        ("off.jar.disabled", r#"{"id":"off","name":"Off"}"#),
    ] {
        let jar = zip_of(&[("fabric.mod.json", about.as_bytes())]);
        fs::write(folder.join(file), jar).unwrap();
    }
}

#[test]
fn it_has_copies_of_all_but_the_worlds_and_is_no_instance() {
    let player = Player::new();
    let stand_in = player.search(None).unwrap();
    assert_eq!(stand_in.id(), "mod-search");
    assert_eq!(stand_in.stands_in_for(), Some("a"));
    assert_eq!(stand_in.options.pre_launch.as_deref(), Some(""));
    // Which the app takes for the tray, and needs to know for that.
    assert_eq!(stand_in.options.while_playing, Some(WhilePlaying::Quit));
    let game = player.game("mod-search");
    assert!(game.join("config/looks.json").is_file() && game.join("options.txt").is_file());
    assert!(!game.join("saves").exists() && !game.join("logs").exists());
    assert_eq!(
        player.on("mod-search"),
        ["iris.jar", "looks.jar", "maps.jar"]
    );
    assert!(!game.join("mods/off.jar.disabled").exists());

    let list = player.instances.list().unwrap();
    assert_eq!(list.instances.len(), 1);
    assert_eq!(list.ids().collect::<Vec<_>>(), ["a", "mod-search"]);
    let played = player.instances.edit("mod-search", |instance| {
        instance.played(chrono::Utc::now(), 90);
    });
    let played = played.unwrap();
    assert_eq!((played.seconds_played, played.last_played), (0, None));
}

#[test]
fn a_round_has_its_mods_with_what_they_need_and_the_world_as_it_was() {
    let player = Player::new();
    let stand_in = player.search(Some("Home")).unwrap();
    let (instances, id) = (&player.instances, stand_in.id());
    let world = QuickPlay::World {
        folder: "Home".into(),
    };
    assert_eq!(stand_in.options.quick_play, Some(world));
    let blocks = player.game(id).join("saves/Home/region/r.0.0.mca");
    let mut played = Vec::new();
    loop {
        let search = instances.search_in(id).unwrap();
        let Some(round) = search.rounds.search().round() else {
            break;
        };
        instances.prepare_round(id).unwrap();
        assert_eq!(fs::read(&blocks).unwrap(), b"chunks");
        assert!(!player.game(id).join("saves/Away").exists());
        fs::write(&blocks, "lost").unwrap();
        let on = player.on(id);
        assert!(!on.contains(&"looks.jar".into()) || on.contains(&"iris.jar".into()));
        let is_there = on.contains(&"looks.jar".into());
        played.push((round.kind, on.len()));
        let went = instances.go_on_searching(id, |rounds| {
            rounds.ended(None);
            rounds.answer(match is_there {
                true => Answer::StillThere,
                false => Answer::Gone,
            })
        });
        went.unwrap();
    }
    assert_eq!(
        played[..2],
        [(RoundKind::WithAll, 3), (RoundKind::WithNone, 0)]
    );
    let search = instances.search_in(id).unwrap();
    let search = search.rounds.search();
    let Some(Verdict::Found { mods, with, .. }) = search.verdict() else {
        panic!("{search:?}");
    };
    let name = |place: &usize| search.suspects()[*place].name.as_str();
    assert_eq!(mods.iter().map(name).collect::<Vec<_>>(), ["Looks"]);
    assert_eq!(with.iter().map(name).collect::<Vec<_>>(), ["Iris"]);
    assert!(instances.prepare_round(id).is_err(), "it is over");

    let original = player.game("a").join("saves/Home/region/r.0.0.mca");
    assert_eq!(fs::read(original).unwrap(), b"chunks");
    assert_eq!(player.on("a").len(), 3);
}

#[cfg(unix)]
#[test]
fn nothing_in_it_leads_to_the_modpack_or_out_of_the_folder() {
    let player = Player::new();
    let pack = crate::models::modpack_path(&player.mc_folder(), "alpha");
    put_mods(&pack);
    fs::create_dir_all(pack.join("resourcepacks")).unwrap();
    fs::write(pack.join("resourcepacks/faithful.zip"), "pack").unwrap();
    (player.instances)
        .apply_modpack("a", &player.mc_folder(), "alpha")
        .unwrap();
    let shared = player.dir.path().join("shared");
    fs::create_dir_all(&shared).unwrap();
    fs::write(shared.join("shared.json"), "mine").unwrap();
    let link = std::os::unix::fs::symlink::<&Path, PathBuf>;
    link(&shared, player.game("a").join("config/shared")).unwrap();
    let world = player.game("a").join("saves/Home");
    link(&shared, world.join("DIM-1")).unwrap();
    link(&world, world.join("itself")).unwrap();

    let stand_in = player.search(Some("Home")).unwrap();
    let (instances, id) = (&player.instances, stand_in.id());
    let search = instances.search_in(id).unwrap();
    assert_eq!(search.modpack.as_deref(), Some("alpha"));
    let game = player.game(id);
    assert!(!game.join("mods").is_symlink() && !game.join("config/shared").is_symlink());
    fs::write(game.join("config/shared/shared.json"), "theirs").unwrap();
    assert_eq!(fs::read(shared.join("shared.json")).unwrap(), b"mine");

    instances
        .go_on_searching(id, |rounds| {
            rounds.ended(None);
            rounds.answer(Answer::StillThere)
        })
        .unwrap();
    instances.prepare_round(id).unwrap();
    assert!(player.on(id).is_empty());
    assert!(pack.join("looks.jar").is_file());

    let (world, of_round) = (world.join("DIM-1"), game.join("saves/Home"));
    assert!(!of_round.join("DIM-1").is_symlink() && !of_round.join("itself").exists());
    for text in ["theirs", "theirs again"] {
        let chunks = of_round.join("DIM-1/shared.json");
        assert_eq!(fs::read(&chunks).unwrap(), b"mine");
        fs::write(chunks, text).unwrap();
        assert_eq!(fs::read(world.join("shared.json")).unwrap(), b"mine");
        instances.prepare_round(id).unwrap();
    }
    instances.erase(id).unwrap();
    assert!(pack.join("looks.jar").is_file());
    assert!(world.join("shared.json").is_file());
}

#[test]
fn there_has_to_be_a_mod_that_is_on() {
    let player = Player::new();
    for file in ["iris", "looks", "maps"] {
        switch_file(
            &player.game("a").join("mods"),
            &format!("{file}.jar"),
            false,
        )
        .unwrap();
    }
    for world in [None, Some("Home")] {
        let error = player.search(world).unwrap_err();
        assert_eq!(ErrorCode::classify(&error), Some(ErrorCode::NoModsOn));
    }
    let left = fs::read_dir(player.dir.path().join("instances")).unwrap();
    assert_eq!(left.count(), 2, "the instance and the lock");
}

#[test]
fn own_mods_are_turned_off_with_what_needs_them() {
    let player = Player::new();
    let item = PackItem::File("iris.jar".into());
    let off = (player.instances).turn_off_own_mods("a", &player.mc_folder(), &[item]);
    assert_eq!(off.unwrap(), ["Iris", "Looks"]);
    assert_eq!(player.on("a"), ["maps.jar"]);
}

#[test]
fn mods_in_subfolders_and_what_quadrant_keeps_stay_out_of_it() {
    let player = Player::new();
    player.write("a", "mods/1.21.1/deep.jar", "jar");
    player.write("a", "mods/1.21.1/deep.json", "{}");
    player.write("a", "mods/.quadrantHistory/iris.jar", "jar");
    let stand_in = player.search(None).unwrap();
    let mods = player.game(stand_in.id()).join("mods");
    assert!(mods.join("1.21.1/deep.json").is_file());
    assert!(!mods.join("1.21.1/deep.jar").exists());
    assert!(!mods.join(".quadrantHistory").exists());
    let search = player.instances.search_in(stand_in.id()).unwrap();
    let deep = Path::new("1.21.1").join("deep.jar");
    assert_eq!(search.left_out, [deep.to_str().unwrap()]);
}

#[test]
fn a_world_that_a_round_made_is_gone_in_the_next() {
    let player = Player::new();
    let stand_in = player.search(None).unwrap();
    player.instances.prepare_round(stand_in.id()).unwrap();
    make_world(&player.game(stand_in.id()), "New", "New", "1.21.1");
    player.instances.prepare_round(stand_in.id()).unwrap();
    assert!(!player.game(stand_in.id()).join("saves/New").exists());
}

#[test]
fn the_end_of_a_game_counts_once() {
    let player = Player::new();
    let stand_in = player.search(None).unwrap();
    let (instances, id) = (&player.instances, stand_in.id());
    let crash = Some(Crash {
        error: Some("a.Problem".into()),
    });
    let told = || {
        let search = instances.search_in(id).unwrap();
        search.rounds.search().told().len()
    };
    let started = Utc::now();
    for _ in 0..2 {
        instances.end_round(id, started, crash.clone()).unwrap();
        assert_eq!(told(), 1);
    }
    let later = started + chrono::Duration::seconds(1);
    instances.end_round(id, later, crash).unwrap();
    assert_eq!(told(), 2);
}

#[test]
fn it_takes_the_mods_the_game_and_the_world_twice() {
    let player = Player::new();
    let size = |world| {
        let size = player
            .instances
            .search_size("a", &player.mc_folder(), world);
        size.unwrap().bytes
    };
    let without = size(None);
    player.write("a", "mods/more.json", "12345");
    player.write("a", "config/more.json", "12345");
    player.write("a", "logs/more.log", "12345");
    assert_eq!(size(None), without + 10);
    let with_world = size(Some("Home"));
    player.write("a", "saves/Home/region/r.1.0.mca", "12345");
    assert_eq!(size(Some("Home")), with_world + 10);

    let fits = |free| SearchSize { bytes: 10, free }.fits();
    assert!(fits(None) && fits(Some(10 + SPARE)) && !fits(Some(9 + SPARE)));
}
