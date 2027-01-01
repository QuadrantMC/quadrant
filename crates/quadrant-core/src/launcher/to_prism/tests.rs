use std::collections::BTreeMap;

use tempfile::TempDir;

use super::*;
use crate::{
    launcher::instance::{InstanceLoader, LoaderVersion, NewInstance, OtherGame},
    models::{GameWindow, ModLoader},
    test_support::ProviderServer,
};

struct Folders {
    dir: TempDir,
    instances: Instances,
    id: String,
}

impl Folders {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let instances = Instances::new(&dir.path().join("data"));
        let options = InstanceOptions {
            min_memory: Some(512),
            max_memory: Some(4096),
            window: Some(GameWindow::Size {
                width: 1280,
                height: 720,
            }),
            ..InstanceOptions::default()
        };
        let made = instances.create(NewInstance {
            name: "Наш світ".into(),
            minecraft_version: "1.21.1".into(),
            loader: Some(InstanceLoader {
                kind: ModLoader::Fabric,
                version: LoaderVersion::Latest,
            }),
            options,
        });
        let id = made.unwrap().id().to_string();
        Self { dir, instances, id }
    }

    fn game(&self) -> PathBuf {
        let folder = self.instances.game_dir(&self.id).unwrap();
        folder.root().to_path_buf()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.game().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn export(&self) -> PrismExport {
        let defaults = InstanceOptions::default();
        PrismExport::new(&self.instances, &self.id, &defaults).unwrap()
    }

    fn parts(&self) -> Vec<(ExportPart, u64)> {
        let choices = self.export().choices(&mut || Ok(())).unwrap();
        let parts = choices.parts.into_iter();
        parts.map(|choice| (choice.part, choice.bytes)).collect()
    }

    fn all(&self) -> BTreeSet<ExportPart> {
        self.parts().into_iter().map(|(part, _)| part).collect()
    }

    fn archive(&self) -> PathBuf {
        self.dir.path().join("out.zip")
    }

    /// What is in an archive with these parts, by the names there.
    fn written(&self, parts: &BTreeSet<ExportPart>) -> BTreeMap<String, String> {
        let to = self.archive();
        let mut told = (0, 0);
        let tell = &mut |done, all| {
            told = (done, all);
            Ok(())
        };
        let export = self.export();
        export.write(parts, Some(&fabric()), &to, tell).unwrap();
        assert_eq!(told.0, told.1, "it is told to be done");
        read(&to)
    }
}

fn fabric() -> ExportLoader {
    ExportLoader {
        pinned: PinnedLoader {
            kind: ModLoader::Fabric,
            version: "0.16.9".into(),
        },
        patch: None,
        is_missing: false,
    }
}

fn read(archive: &Path) -> BTreeMap<String, String> {
    let mut archive = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
    assert_eq!(archive.by_index(0).unwrap().name().unwrap(), "instance.cfg");
    let files = (0..archive.len()).map(|index| {
        let mut file = archive.by_index(index).unwrap();
        let mut text = String::new();
        file.read_to_string(&mut text).unwrap();
        (file.name().unwrap().to_string(), text)
    });
    files.collect()
}

fn names(files: &BTreeMap<String, String>) -> Vec<&str> {
    let names = files.keys().map(String::as_str);
    names
        .filter_map(|name| name.strip_prefix(".minecraft/"))
        .collect()
}

#[test]
fn an_export_is_an_instance_for_prism() {
    let folders = Folders::new();
    folders.write("saves/Дім/level.dat", "world");
    folders.write("mods/mod.jar", "a jar");
    let files = folders.written(&folders.all());

    let prism = folders.dir.path().join("prism/out");
    for (name, text) in &files {
        let path = prism.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let mc = folders.dir.path().join("mc");
    let game = OtherGame::prism(&prism, &mc).unwrap();
    assert_eq!(game.name, "Наш світ");
    assert_eq!(game.minecraft_version.as_deref(), Some("1.21.1"));
    let version = "0.16.9".to_string();
    assert_eq!(
        game.loader,
        Some(InstanceLoader {
            kind: ModLoader::Fabric,
            version: LoaderVersion::Exact { version },
        })
    );
    assert!(!game.loses_parts);

    let copy = folders.instances.import(&game, &mut |_| Ok(())).unwrap();
    let original = folders.instances.get(&folders.id).unwrap();
    assert_eq!(copy.options, original.options);
    let folder = folders.instances.game_dir(copy.id()).unwrap();
    let world = folder.root().join("saves/Дім/level.dat");
    assert_eq!(std::fs::read_to_string(world).unwrap(), "world");
}

#[test]
fn only_what_is_chosen_is_in_it() {
    let folders = Folders::new();
    folders.write("saves/Home/level.dat", "12345");
    folders.write("config/mod.toml", "123");
    let home = ExportPart::World("Home".into());
    let parts = [
        (ExportPart::Settings, 0),
        (home, 5),
        (ExportPart::Config, 3),
    ];
    assert_eq!(folders.parts(), parts);
    let files = folders.written(&BTreeSet::from([ExportPart::Config]));
    assert_eq!(names(&files), ["config/mod.toml"]);
    assert!(!files["instance.cfg"].contains("Override"));
    let files = folders.written(&BTreeSet::new());
    assert!(names(&files).is_empty());
    assert!(files["mmc-pack.json"].contains("1.21.1"));
}

#[test]
fn it_says_which_settings_prism_does_not_have() {
    let folders = Folders::new();
    let loses = || folders.export().choices(&mut || Ok(())).unwrap().loses;
    assert!(loses().is_empty());
    let change = |instance: &mut Instance| {
        instance.options.game_args = Some("--demo".into());
        let vendor = Default::default();
        instance.options.java = Some(JavaChoice::Managed {
            vendor,
            major: 21,
            version: None,
        });
    };
    folders.instances.edit(&folders.id, change).unwrap();
    assert_eq!(loses(), [LostSetting::GameArguments, LostSetting::Java]);
}

#[test]
fn an_export_that_is_given_up_leaves_the_file_that_was_there() {
    let folders = Folders::new();
    folders.write("mods/mod.jar", "a jar");
    let to = folders.archive();
    std::fs::write(&to, "before").unwrap();
    let result = folders
        .export()
        .write(&folders.all(), None, &to, &mut |done, _| {
            anyhow::ensure!(done == 0, "it was given up");
            Ok(())
        });
    assert_eq!(result.unwrap_err().to_string(), "it was given up");
    assert_eq!(std::fs::read_to_string(&to).unwrap(), "before");
    let files = std::fs::read_dir(folders.dir.path()).unwrap();
    let files = files.map(|file| file.unwrap().file_name());
    assert_eq!(files.filter(|name| name != "data").count(), 1);
}

#[test]
fn an_earlier_export_is_not_in_the_one_that_replaces_it() {
    let folders = Folders::new();
    folders.write("out.zip", "before");
    let to = folders.game().join("out.zip");
    let parts = folders.all();
    let export = folders.export();
    export.write(&parts, None, &to, &mut |_, _| Ok(())).unwrap();
    assert!(names(&read(&to)).is_empty());
}

#[tokio::test]
async fn a_version_that_prism_cannot_download_yet_is_another_one() {
    let server = ProviderServer::start().await;
    let build = |version: &str, recommended: bool, day: u8| {
        json!({
            "version": version,
            "recommended": recommended,
            "releaseTime": format!("2026-01-{day:02}T00:00:00+00:00"),
            "requires": [{"uid": "net.minecraft", "equals": "1.20.1"}],
        })
    };
    let mut beta = build("47.5.0-beta", false, 3);
    beta["type"] = json!("beta");
    let builds = [build("47.2.0", true, 1), build("47.4.0", false, 2), beta];
    server.mock(|when, then| {
        when.path("/v1/net.minecraftforge/index.json");
        then.status(200).json_body(json!({"versions": builds}));
    });
    let exact = |version: &str| LoaderVersion::Exact {
        version: version.into(),
    };
    for (pinned, wanted, expected, is_missing) in [
        ("47.2.0", LoaderVersion::Latest, "47.2.0", false),
        ("47.4.9", LoaderVersion::Latest, "47.4.0", false),
        ("47.4.9", LoaderVersion::Recommended, "47.2.0", false),
        ("47.4.9", exact("47.4.9"), "47.4.9", true),
    ] {
        let forge = PinnedLoader {
            kind: ModLoader::Forge,
            version: pinned.into(),
        };
        let loader = ExportLoader::of_prism(forge, &wanted, "1.20.1").await;
        assert_eq!(loader.pinned.version, expected, "{wanted:?}");
        let missing = is_missing.then(|| format!("Forge {expected}"));
        assert_eq!(loader.missing(), missing);
    }
    ProviderServer::answer_from("http://127.0.0.1:1");
    let fabric = fabric().pinned;
    let offline = ExportLoader::of_prism(fabric.clone(), &LoaderVersion::Latest, "1.20.1");
    let offline = offline.await;
    assert_eq!((&offline.pinned, offline.missing()), (&fabric, None));
}

#[test]
fn prism_is_told_how_to_install_a_loader_it_does_not_know() {
    let file = json!({
        "id": "x",
        "mainClass": "Knot",
        "libraries": [{"name": "a:b:1", "url": "https://example.com/"}],
        "arguments": {
            "game": ["${auth_player_name}", {"rules": [], "value": "x"}, "--gameDir"],
            "jvm": [
                "-Djava.library.path=${natives_directory}",
                "-cp",
                "${classpath}",
                {"rules": [], "value": "-Dx"},
                "-Dfabric.gameVersion=1.7.3",
            ],
        },
    });
    let pinned = PinnedLoader {
        kind: ModLoader::Babric,
        version: "0.16.7".into(),
    };
    let patch = Some(patch(&pinned, "b1.7.3", &file));
    let folders = Folders::new();
    let to = folders.archive();
    let loader = ExportLoader {
        pinned,
        patch,
        is_missing: false,
    };
    let none = BTreeSet::new();
    let export = folders.export();
    let written = export.write(&none, Some(&loader), &to, &mut |_, _| Ok(()));
    written.unwrap();

    let files = read(&to);
    let json = |name: &str| -> Value { serde_json::from_str(&files[name]).unwrap() };
    let component = &json("mmc-pack.json")["components"][1];
    assert_eq!(component, &json!({"uid": FABRIC, "version": "0.16.7"}));
    let patch = json("patches/net.fabricmc.fabric-loader.json");
    assert_eq!(patch["uid"], FABRIC);
    assert_eq!(patch["name"], "Babric");
    assert_eq!(patch["libraries"], file["libraries"]);
    assert_eq!(patch["mainClass"], "Knot");
    assert_eq!(patch["+jvmArgs"], json!(["-Dfabric.gameVersion=1.7.3"]));
    assert_eq!(patch["compatibleJavaMajors"], json!([8, 17, 21, 25]));
    assert_eq!(patch["minecraftArguments"], "${auth_player_name} --gameDir");
}

#[test]
fn the_server_of_the_modpack_goes_along_only_if_it_is_wanted() {
    let folders = Folders::new();
    folders.write("mods/mod.jar", "a jar");
    assert_eq!(
        folders.export().choices(&mut || Ok(())).unwrap().server,
        None
    );
    let manifest = json!({
        "modConfigVersion": "2", "quadrantVersion": "1", "name": "a", "version": "1.21.1",
        "modLoader": "Fabric", "mods": [],
        "server": {"name": "Ours", "address": "play.example.net"}, "later": 1,
    });
    folders.write("mods/modConfigV2.json", &manifest.to_string());
    let server = folders.export().choices(&mut || Ok(())).unwrap().server;
    assert_eq!(server.unwrap().address(), "play.example.net");

    let all = folders.all();
    assert!(all.contains(&ExportPart::ModpackServer));
    let usual = all.iter().filter(|part| part.is_usual()).cloned().collect();
    for (parts, has_it) in [(usual, false), (all, true)] {
        let written = folders.written(&parts);
        let text = &written[".minecraft/mods/modConfigV2.json"];
        let text: Value = serde_json::from_str(text).unwrap();
        assert_eq!(text.get("server").is_some(), has_it);
        assert_eq!(text["later"], 1);
    }
}
