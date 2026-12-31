use std::{
    fs::{File, FileTimes},
    sync::{Arc, Mutex},
};

use tempfile::{TempDir, tempdir};

use super::*;
use crate::{
    error::user_facing,
    launcher::instance::{NewInstance, folders::is_same, journal::Journal},
};

/// Instances whose folder is what `chosen` has, as a setting would.
struct Fixture {
    dir: TempDir,
    chosen: Arc<Mutex<Option<PathBuf>>>,
    instances: Instances,
}

fn fixture() -> Fixture {
    let dir = tempdir().unwrap();
    let chosen: Arc<Mutex<Option<PathBuf>>> = Arc::default();
    let asked = chosen.clone();
    let instances = Instances::in_chosen(
        &dir.path().join("data"),
        Arc::new(move || Ok(asked.lock().unwrap().clone())),
    );
    for name in ["a", "b"] {
        let new = NewInstance {
            name: name.into(),
            minecraft_version: "1.21.1".into(),
            loader: None,
            options: Default::default(),
        };
        let id = instances.create(new).unwrap().id().to_string();
        let world = instances.game_dir(&id).unwrap().root().join("saves/World");
        std::fs::create_dir_all(&world).unwrap();
        std::fs::write(world.join("level.dat"), format!("world of {name}")).unwrap();
    }
    Fixture {
        dir,
        chosen,
        instances,
    }
}

impl Fixture {
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn move_to(&self, to: &Path) -> Result<Option<Moved>> {
        let switch = |folder: &Path| {
            *self.chosen.lock().unwrap() = Some(folder.to_path_buf());
            Ok(())
        };
        self.instances.move_to(to, &switch, &|_| true)
    }

    fn worlds(&self) -> Vec<String> {
        let list = self.instances.list().unwrap().instances;
        let world = |id: &str| {
            let game = self.instances.game_dir(id).unwrap();
            std::fs::read_to_string(game.root().join("saves/World/level.dat")).unwrap()
        };
        list.iter().map(|instance| world(instance.id())).collect()
    }
}

fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
    user_facing(result.unwrap_err()).to_string()
}

const WORLDS: [&str; 2] = ["world of a", "world of b"];

#[test]
fn the_instances_go_where_they_are_wanted_and_back() {
    let fixture = fixture();
    let games = fixture.path("games");
    std::fs::create_dir(&games).unwrap();
    std::fs::write(games.join("other.txt"), "mine").unwrap();

    let plan = fixture.instances.plan_move(&games).unwrap();
    // The chosen folder has something else in it already.
    assert_eq!(plan.to, games.join("instances"));
    assert!(plan.is_same_drive && plan.fits() && plan.bytes > 0);
    let moved = fixture.move_to(&games).unwrap().unwrap();
    assert_eq!((moved.to.clone(), moved.old), (plan.to, None));
    assert_eq!(fixture.worlds(), WORLDS);
    assert_eq!(fixture.instances.place().unwrap(), moved.to);
    assert!(names_in(&plan.from).unwrap().is_empty());

    let default = fixture.instances.default_place().to_path_buf();
    fixture.move_to(&default).unwrap().unwrap();
    assert_eq!(fixture.worlds(), WORLDS);
    assert!(
        !moved.to.exists(),
        "nothing is left of the folder made for them"
    );
    assert!(games.join("other.txt").is_file());
}

#[test]
fn what_was_deleted_comes_along_and_can_still_be_put_back() {
    let fixture = fixture();
    let deleted = fixture.instances.delete("b").unwrap();
    fixture.move_to(&fixture.path("games")).unwrap().unwrap();
    assert_eq!(fixture.worlds(), WORLDS[..1]);
    assert_eq!(fixture.instances.restore(&deleted.id).unwrap(), "b");
    assert_eq!(fixture.worlds(), WORLDS);
}

#[test]
fn a_folder_that_can_not_have_them_is_refused() {
    let fixture = fixture();
    let default = fixture.instances.default_place().to_path_buf();
    let full = fixture.path("full");
    std::fs::create_dir_all(full.join("instances/something")).unwrap();
    for wrong in [
        PathBuf::from("games"),
        full.clone(),
        default.clone(),
        default.join("a"),
        // Would be the one they are in.
        fixture.path("data"),
        fixture.path("data/../games"),
        "/run/user/1000/doc/1234/games".into(),
    ] {
        let refused = code(fixture.instances.plan_move(&wrong));
        assert_eq!(refused, "errorInstancesFolderUnusable", "{wrong:?}");
        assert_eq!(code(fixture.move_to(&wrong)), refused, "{wrong:?}");
    }
    assert_eq!(fixture.worlds(), WORLDS);
}

#[test]
fn a_folder_on_a_drive_that_is_away_is_not_made_again() {
    let fixture = fixture();
    let away = fixture.path("drive/instances");
    *fixture.chosen.lock().unwrap() = Some(away.clone());
    // As the place where a drive isn't mounted.
    std::fs::create_dir_all(&away).unwrap();
    let missing = "errorInstancesFolderMissing";
    assert_eq!(code(fixture.instances.list()), missing);
    assert_eq!(code(fixture.instances.delete_leftovers()), missing);
    let new = NewInstance {
        name: "c".into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: Default::default(),
    };
    assert_eq!(code(fixture.instances.create(new)), missing);
    assert!(names_in(&away).unwrap().is_empty());
    // Modpacks work all the same.
    let running = fixture.instances.running_pack(fixture.dir.path(), "alpha");
    assert!(running.unwrap().is_empty());
}

#[test]
fn a_move_that_was_cut_short_is_undone() {
    let fixture = fixture();
    let from = fixture.instances.default_place().to_path_buf();
    let to = fixture.path("games");
    std::fs::create_dir(&to).unwrap();
    let journal = Journal {
        to: to.clone(),
        names: ["a", "b"].map(OsString::from).into(),
    };
    std::fs::write(from.join(JOURNAL), serde_json::to_vec(&journal).unwrap()).unwrap();
    std::fs::rename(from.join("a"), to.join("a")).unwrap();

    assert_eq!(fixture.worlds(), WORLDS);
    assert!(!from.join(JOURNAL).exists() && !to.join("a").exists());
}

#[test]
fn a_move_whose_setting_is_not_saved_changes_nothing() {
    let fixture = fixture();
    let to = fixture.path("games");
    let failing = |_: &Path| Err(anyhow!("the disk is full"));
    let moved = fixture.instances.move_to(&to, &failing, &|_| true);
    assert!(moved.is_err());
    assert_eq!(fixture.worlds(), WORLDS);
    assert!(names_in(&to).unwrap().is_empty());
}

#[test]
fn something_that_still_goes_on_is_waited_for() {
    let fixture = fixture();
    let copying = fixture.instances.lock().unwrap().hidden_folder().unwrap();
    assert_eq!(
        code(fixture.move_to(&fixture.path("games"))),
        "errorInstanceRunning"
    );
    drop(copying);
    fixture.move_to(&fixture.path("games")).unwrap().unwrap();
}

/// What a move to another drive is made of, since a test has only one.
#[test]
fn a_copy_is_whole_or_not_there() {
    let fixture = fixture();
    let from = fixture.instances.default_place();
    let level = from.join("a/minecraft/saves/World/level.dat");
    let long_ago = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
    let times = FileTimes::new().set_modified(long_ago);
    let file = File::options().write(true).open(&level).unwrap();
    file.set_times(times).unwrap();
    // Windows renames no folder with an open file in it.
    drop(file);
    #[cfg(unix)]
    std::os::unix::fs::symlink("/somewhere/mods", from.join("b/minecraft/mods")).unwrap();
    let names = names_in(from).unwrap();
    let to = fixture.path("games");
    std::fs::create_dir_all(to.join(PARTIAL).join("left over")).unwrap();

    let gave_up = copy_all(from, &to, &names, &|transfer| transfer.bytes_done == 0).unwrap();
    assert!(!gave_up && names_in(&to).unwrap().is_empty());

    let last = std::cell::Cell::new(Transfer::default());
    let report = |transfer: Transfer| {
        last.set(transfer);
        true
    };
    assert!(copy_all(from, &to, &names, &report).unwrap());
    assert_eq!(names_in(&to).unwrap(), names);
    assert_eq!(last.get().bytes_done, last.get().bytes);
    let copy = to.join("a/minecraft/saves/World/level.dat");
    assert!(is_same(&level, &copy).unwrap());
    assert_eq!(copy.metadata().unwrap().modified().unwrap(), long_ago);
    #[cfg(unix)]
    assert_eq!(
        to.join("b/minecraft/mods").read_link().unwrap(),
        Path::new("/somewhere/mods")
    );
    std::fs::write(&copy, "world of x").unwrap();
    assert!(!is_same(&level, &copy).unwrap());

    let old = put_aside(from).unwrap();
    assert_eq!(names_in(&old).unwrap(), names);
    assert!(names_in(from).unwrap().is_empty());
}

#[test]
fn the_size_is_known_while_a_game_writes() {
    let fixture = fixture();
    let game = fixture.instances.default_place().join("a/minecraft");
    let before = fixture.instances.usage().unwrap().bytes;
    let is_done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !is_done.load(std::sync::atomic::Ordering::Relaxed) {
                std::fs::create_dir(game.join("new")).unwrap();
                std::fs::write(game.join("new/a.tmp"), "").unwrap();
                std::fs::remove_dir_all(game.join("new")).unwrap();
            }
        });
        let sizes: Vec<_> = (0..500).map(|_| fixture.instances.usage()).collect();
        is_done.store(true, std::sync::atomic::Ordering::Relaxed);
        for size in sizes {
            assert_eq!(size.unwrap().bytes, before);
        }
    });
}
