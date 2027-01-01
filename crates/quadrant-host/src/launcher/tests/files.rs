//! What is in an instance's game folder, changed while nothing plays.

use quadrant_core::{
    content::ContentFile, launcher::servers::ServerRow, models::ModSource,
    recently_deleted::DeletedKind, rules::Rules,
};

use super::*;
use crate::QuadrantHost;

/// Two instances, `a` and `b`, of different Minecraft versions.
struct TwoInstances {
    folders: Folders,
    host: QuadrantHost,
}

impl TwoInstances {
    fn new() -> Self {
        let folders = Folders::new();
        let host = folders.host();
        for (name, version) in [("a", "1.20.1"), ("b", "1.21.1")] {
            let new = NewInstance {
                name: name.to_string(),
                minecraft_version: version.to_string(),
                loader: None,
                options: InstanceOptions::default(),
            };
            host.launcher().create(new).unwrap();
        }
        Self { folders, host }
    }

    fn game(&self, id: &str) -> PathBuf {
        self.host.launcher().game_folder(id).unwrap()
    }

    /// Writes the world `Home` of Minecraft 1.20.1.
    fn write_world(&self, id: &str) {
        let world = self.game(id).join("saves/Home");
        fs::create_dir_all(world.join("region")).unwrap();
        fs::write(world.join("region/r.0.0.mca"), "chunks").unwrap();
        fs::write(world.join("level.dat"), level()).unwrap();
    }

    async fn worlds(&self, id: &str) -> Vec<String> {
        let worlds = self.host.launcher().describe_worlds(id).await.unwrap();
        worlds.into_iter().map(|world| world.name).collect()
    }
}

/// A `level.dat` with a name and the version it is for.
fn level() -> Vec<u8> {
    level_played("1.20.1", DateTime::UNIX_EPOCH)
}

/// The same with when it was played.
pub(super) fn level_played(version: &str, played: DateTime<Utc>) -> Vec<u8> {
    let named = |kind: u8, name: &str| {
        let mut tag = vec![kind];
        tag.extend((name.len() as u16).to_be_bytes());
        tag.extend(name.as_bytes());
        tag
    };
    let text = |name: &str, value: &str| {
        let mut tag = named(8, name);
        tag.extend((value.len() as u16).to_be_bytes());
        tag.extend(value.as_bytes());
        tag
    };
    [
        named(10, ""),
        named(10, "Data"),
        text("LevelName", "Home"),
        named(4, "LastPlayed"),
        played.timestamp_millis().to_be_bytes().to_vec(),
        named(10, "Version"),
        text("Name", version),
        vec![0; 3],
    ]
    .concat()
}

fn data_pack() -> Vec<u8> {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for name in ["pack.mcmeta", "data/more/recipe/bed.json"] {
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file(name, options).unwrap();
        zip.write_all(b"{}").unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[tokio::test]
async fn a_world_is_renamed_copied_backed_up_and_put_back() {
    let both = TwoInstances::new();
    let launcher = both.host.launcher();
    both.write_world("a");
    fs::create_dir_all(both.game("a").join("mods")).unwrap();
    fs::write(both.game("a").join("mods/odd.jar"), "no zip").unwrap();

    let fit = launcher.world_fit("a", "Home", "b").await.unwrap();
    assert_eq!(fit.older_world.as_deref(), Some("1.20.1"));
    assert_eq!(fit.missing_mods, ["odd.jar"]);
    let copied = launcher.copy_world("a", "Home", "b", Some("Away")).await;
    assert_eq!(copied.unwrap(), "Away");
    let copied = launcher.copy_world("a", "Home", "a", None).await;
    assert_eq!(copied.unwrap(), "Home (2)");
    launcher.rename_world("a", "Home", "House").await.unwrap();
    assert_eq!(both.worlds("b").await, ["Away"]);
    let mut names = both.worlds("a").await;
    names.sort();
    assert_eq!(names, ["Home", "House"]);

    let backup = launcher.back_up_world("a", "Home").await.unwrap();
    let imported = launcher.import_worlds("b", backup).await.unwrap();
    assert_eq!(imported, ["Home"]);

    let deleted = launcher.delete_world("b", "Home").await.unwrap();
    assert_eq!(
        (&deleted.name[..], deleted.kind),
        ("House", DeletedKind::World)
    );
    assert_eq!(both.worlds("b").await, ["Away"]);
    let restored = both.host.restore_deleted(&deleted.id).await.unwrap();
    assert_eq!(restored.name, "Home");
    assert_eq!(both.worlds("b").await.len(), 2);
}

#[tokio::test]
async fn nothing_that_a_game_uses_changes_while_it_runs() {
    let both = TwoInstances::new();
    let launcher = both.host.launcher();
    both.write_world("a");
    both.write_world("b");
    let deleted = launcher.delete_world("a", "Home").await.unwrap();
    both.write_world("a");
    launcher.add_server("a", "", "one.example").await.unwrap();
    let row = || ServerRow {
        index: 0,
        address: "one.example".to_string(),
    };
    let zip = both.folders.path().join("pack.zip");
    fs::write(&zip, data_pack()).unwrap();

    let _game = launcher.claim("a").await.unwrap();
    let host = &both.host;
    let nothing = Vec::new;
    let kind = ModType::ShaderPack;
    let refused = [
        code(launcher.rename_world("a", "Home", "House").await),
        code(launcher.copy_world("a", "Home", "b", None).await),
        code(launcher.copy_world("b", "Home", "a", None).await),
        code(launcher.back_up_world("a", "Home").await),
        code(launcher.import_worlds("a", both.game("b")).await),
        code(launcher.delete_world("a", "Home").await),
        code(launcher.add_server("a", "", "two.example").await),
        code(launcher.edit_server("a", row(), "", "two.example").await),
        code(launcher.reorder_server("a", row(), 1).await),
        code(launcher.remove_server("a", row()).await),
        code(launcher.add_data_pack("a", "Home", zip).await),
        code(
            launcher
                .switch_data_packs("a", "Home", nothing(), true)
                .await,
        ),
        code(launcher.delete_data_packs("a", "Home", nothing()).await),
        code(
            host.copy_content("minecraft", "instance:a", kind, nothing())
                .await,
        ),
        code(host.delete_content("instance:a", kind, nothing()).await),
        code(host.switch_content("instance:a", kind, &[], true).await),
        code(host.restore_deleted(&deleted.id).await),
    ];
    assert_eq!(refused, ["errorInstanceRunning"; 17]);
    assert_eq!(both.worlds("a").await, ["Home"]);
}

#[tokio::test]
async fn servers_are_added_moved_and_removed() {
    let both = TwoInstances::new();
    let launcher = both.host.launcher();
    for address in ["one.example", "two.example"] {
        launcher.add_server("a", "", address).await.unwrap();
    }
    let row = |index, address: &str| ServerRow {
        index,
        address: address.to_string(),
    };
    let (one, two) = (row(0, "one.example"), row(1, "two.example"));
    launcher.reorder_server("a", two.clone(), 0).await.unwrap();
    assert_eq!(
        code(launcher.remove_server("a", two).await),
        "errorServerMissing"
    );
    launcher
        .edit_server("a", row(1, "one.example"), "One", "one.example:2")
        .await
        .unwrap();
    assert_eq!(
        code(launcher.remove_server("a", one).await),
        "errorServerMissing"
    );
    launcher
        .remove_server("a", row(0, "two.example"))
        .await
        .unwrap();
    let left = launcher.servers("a").await.unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(
        (&left[0].name[..], &left[0].address[..]),
        ("One", "one.example:2")
    );
}

#[tokio::test]
async fn data_packs_belong_to_one_world() {
    let both = TwoInstances::new();
    let launcher = both.host.launcher();
    both.write_world("a");
    let zip = both.folders.path().join("More.zip");
    fs::write(&zip, data_pack()).unwrap();
    let added = launcher.add_data_pack("a", "Home", zip).await.unwrap();
    let names = || vec![added.clone()];
    let packs = async || {
        let packs = launcher.data_packs("a", "Home").await.unwrap().into_iter();
        let states = packs.map(
            |ContentFile {
                 file_name, is_on, ..
             }| (file_name, is_on),
        );
        states.collect::<Vec<_>>()
    };
    assert_eq!(packs().await, [("More.zip".to_string(), true)]);
    launcher
        .switch_data_packs("a", "Home", names(), false)
        .await
        .unwrap();
    assert_eq!(packs().await, [("More.zip".to_string(), false)]);
    let locked = Rules {
        locked: true,
        ..Rules::default()
    };
    launcher
        .set_data_pack_rules("a", "Home", (&ModSource::Modrinth, "more"), locked)
        .unwrap();

    let deleted = launcher.delete_data_packs("a", "Home", names()).await;
    let deleted = deleted.unwrap().deleted.remove(0);
    assert!(packs().await.is_empty());
    both.host.restore_deleted(&deleted.id).await.unwrap();
    assert_eq!(packs().await, [("More.zip".to_string(), false)]);
}

#[tokio::test]
async fn what_was_deleted_long_ago_goes_while_nobody_sees_the_launcher_too() {
    let both = TwoInstances::new();
    both.write_world("a");
    let launcher = both.host.launcher();
    let world = launcher.delete_world("a", "Home").await.unwrap();
    let kept = both.host.deleted_anywhere().unwrap();
    assert!(kept.iter().any(|it| it.find_origin(&world.id).is_some()));
    let hidden = both.folders.host_with(&[]);
    hidden.empty_recently_deleted().await.unwrap();
    assert_eq!(both.host.recently_deleted().await.unwrap().len(), 1);

    let game = both.game("a");
    let mut above = game.ancestors();
    let folder = above.find_map(|folder| {
        let folder = folder.join(".quadrant-deleted");
        folder.is_dir().then_some(folder)
    });
    let record = folder.unwrap().join(format!("{}.json", world.id));
    let mut text: serde_json::Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    let long_ago = world.deleted - chrono::TimeDelta::days(31);
    text["deleted"] = serde_json::to_value(long_ago).unwrap();
    fs::write(&record, text.to_string()).unwrap();
    hidden.empty_recently_deleted().await.unwrap();
    assert!(!record.exists());
    assert!(both.host.recently_deleted().await.unwrap().is_empty());
}

#[tokio::test]
async fn what_was_in_a_deleted_instance_waits_for_it() {
    let both = TwoInstances::new();
    let (host, launcher) = (&both.host, both.host.launcher());
    let screenshots = both.game("a").join("screenshots");
    fs::create_dir_all(&screenshots).unwrap();
    fs::write(screenshots.join("2026-12-31_10.00.00.png"), "no PNG").unwrap();
    let name = || vec!["2026-12-31_10.00.00.png".to_string()];
    assert_eq!(launcher.screenshots("a").await.unwrap().len(), 1);
    assert_eq!(
        code(launcher.thumbnail("a", "other.png").await),
        "errorScreenshotMissing"
    );
    // The game never looks at them.
    let game = launcher.claim("a").await.unwrap();
    let deleted = launcher.delete_screenshots("a", name()).await.unwrap();
    let deleted = deleted.deleted;
    host.restore_deleted(&deleted[0].id).await.unwrap();
    drop(game);
    both.write_world("a");
    let shot = launcher.delete_screenshots("a", name()).await.unwrap();
    let shot = shot.deleted;
    let world = launcher.delete_world("a", "Home").await.unwrap();

    let instance = launcher.move_to_deleted("a").await.unwrap();
    assert_eq!(host.recently_deleted().await.unwrap().len(), 3);
    for id in [&shot[0].id, &world.id] {
        assert_eq!(
            code(host.restore_deleted(id).await),
            "errorDeletedFromMissing"
        );
    }
    assert_eq!(host.restore_deleted(&instance.id).await.unwrap().name, "a");
    host.restore_deleted(&world.id).await.unwrap();
    assert_eq!(both.worlds("a").await, ["Home"]);
    host.delete_for_good(&shot[0].id).await.unwrap();
    assert!(host.recently_deleted().await.unwrap().is_empty());

    // Hidden, there are no instances to put something back into.
    launcher.erase("b").await.unwrap();
    let hidden = both.folders.host_with(&[]);
    assert!(hidden.recently_deleted().await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_game_goes_straight_into_what_it_is_told_once() {
    let mut games = Games::new();
    let play = async |straight_into| {
        let options = PlayOptions {
            demo: true,
            straight_into,
            ..PlayOptions::default()
        };
        code(games.launcher.play("a", options).await)
    };
    let world = QuickPlay::World {
        folder: "Home".to_string(),
    };
    assert_eq!(play(Some(world)).await, "errorWorldMissing");
    let server = |address: &str| {
        Some(QuickPlay::Server {
            address: address.to_string(),
        })
    };
    assert_eq!(
        play(server("no address")).await,
        "errorInvalidServerAddress"
    );
    assert_eq!(play(server("play.example.org:25566")).await, "it worked");
    games.end().await;
    let text = printed(&games.launcher);
    let joins = "--server play.example.org --port 25566";
    assert!(text.contains(joins), "{text}");

    assert_eq!(
        games.launcher.get("a").unwrap().instance.options.quick_play,
        None
    );
    games.demo().await.unwrap();
    games.end().await;
    assert!(!printed(&games.launcher).contains("--server"));
}

#[tokio::test]
async fn an_instance_that_gets_no_modpack_is_not_there_at_all() {
    let both = TwoInstances::new();
    let new = NewInstance {
        name: "c".to_string(),
        minecraft_version: "1.21.1".to_string(),
        loader: None,
        options: InstanceOptions::default(),
    };
    let launcher = both.host.launcher();
    let made = launcher.create_with_modpack(new, "gone", false).await;
    assert!(made.is_err());
    assert_eq!(launcher.list().unwrap().instances.len(), 2);
    assert!(both.host.recently_deleted().await.unwrap().is_empty());
}
