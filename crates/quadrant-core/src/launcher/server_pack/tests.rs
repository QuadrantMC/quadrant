use std::{io::Read as _, path::Path};

use serde_json::json;
use tempfile::tempdir;

use super::*;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
use crate::launcher::loaders::test_support::old_installer;
use crate::{
    error::user_facing,
    events::{HostEvent, Progress},
    launcher::loaders::test_support::Servers,
    models::InstalledMod,
    test_support::{
        CollectingEvents, ProviderServer, online_mod, read_manifest, seed_pack, setup_mc_folder,
        write_manifest, zip_of,
    },
};

const LOADER: &str = "0.20.1";

/// As Mojang has it, since its hash is known.
const LOG_CONFIG: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<Configuration status="WARN">
    <Appenders>
        <Console name="SysOut" target="SYSTEM_OUT">
            <PatternLayout pattern="[%d{HH:mm:ss}] [%t/%level]: %msg{nolookups}%n" />
        </Console>
        <Queue name="ServerGuiConsole">
            <PatternLayout pattern="[%d{HH:mm:ss} %level]: %msg{nolookups}%n" />
        </Queue>
        <RollingRandomAccessFile name="File" fileName="logs/latest.log" filePattern="logs/%d{yyyy-MM-dd}-%i.log.gz">
            <PatternLayout pattern="[%d{HH:mm:ss}] [%t/%level]: %msg{nolookups}%n" />
            <Policies>
                <TimeBasedTriggeringPolicy />
                <OnStartupTriggeringPolicy />
            </Policies>
        </RollingRandomAccessFile>
    </Appenders>
    <Loggers>
        <Root level="info">
            <filters>
                <MarkerFilter marker="NETWORK_PACKETS" onMatch="DENY" onMismatch="NEUTRAL" />
            </filters>
            <AppenderRef ref="SysOut"/>
            <AppenderRef ref="File"/>
            <AppenderRef ref="ServerGuiConsole"/>
        </Root>
    </Loggers>
</Configuration>
"#;

struct Bench {
    servers: Servers,
    _dir: tempfile::TempDir,
    mc_folder: PathBuf,
    pack: PackDir,
    game: GameDir,
}

/// Lithium doesn't say where it runs, Sodium is for who plays, Extra needs it,
/// and Chat says it runs everywhere.
fn bench() -> Bench {
    let servers = Servers::new();
    servers.has_fabric(&[LOADER]);
    servers.has_fabric_server(LOADER);
    let log_config = "02937d122c86ce73319ef9975b58896fc1b491d1/log4j2_112-116.xml";
    servers.has(&format!("/objects/{log_config}"), LOG_CONFIG);
    let (dir, mc_folder) = setup_mc_folder();
    let ids = ["lithium", "sodium", "extra", "chat", "gone"];
    let entries = ids.map(|id| InstalledMod {
        name: String::new(),
        ..online_mod(id, format!("https://example.invalid/{id}.jar"))
    });
    seed_pack(&mc_folder, entries.to_vec(), &[]);
    let mut manifest = read_manifest(&mc_folder, "alpha");
    manifest.version = "1.12.2".into();
    manifest.mods[4].name = "Gone".into();
    write_manifest(&mc_folder, &manifest);
    for (file, about) in [
        ("lithium.jar", r#"{"id":"lithium","name":"Lithium"}"#),
        (
            "sodium.jar",
            r#"{"id":"sodium","name":"Sodium","environment":"client"}"#,
        ),
        (
            "extra.jar",
            r#"{"id":"extra","name":"Extra","depends":{"sodium":"*","absent":"*"}}"#,
        ),
        (
            "chat.jar",
            r#"{"id":"chat","name":"Chat","environment":"*","depends":{"lithium":"*"}}"#,
        ),
        ("off.jar.disabled", r#"{"id":"off","name":"Off"}"#),
    ] {
        let jar = zip_of(&[("fabric.mod.json", about.as_bytes())]);
        std::fs::write(mc_folder.join("modpacks/alpha").join(file), jar).unwrap();
    }
    let game = mc_folder.join("game");
    for file in [
        "config/lithium.properties",
        "kubejs/server_scripts/a.js",
        "eula.txt",
        "options.txt",
        "schematics/house.nbt",
        "saves/Home/level.dat",
    ] {
        let path = game.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "eula=true").unwrap();
    }
    Bench {
        servers,
        pack: PackDir::open(&mc_folder, "alpha").unwrap(),
        game: GameDir::minecraft(&game),
        mc_folder,
        _dir: dir,
    }
}

impl Bench {
    async fn plan(&self, providers: &[Provider]) -> Result<ServerPlan> {
        let shared = self.servers.shared();
        plan(&shared, &self.pack, Some(&self.game), None, providers).await
    }

    async fn write(&self, options: &ServerOptions, to: &Destination) -> Result<Vec<HostEvent>> {
        let plan = self.plan(&[]).await?;
        let events = CollectingEvents::default();
        write(&self.servers.shared(), &plan, options, to, &events).await?;
        Ok(events.all())
    }
}

fn verdicts(plan: &ServerPlan) -> Vec<(&str, Verdict)> {
    let mods = plan.mods.iter();
    mods.map(|it| (it.name.as_str(), it.verdict.clone()))
        .collect()
}

fn files_in(folder: &Path) -> Vec<String> {
    let mut files = Vec::new();
    write::names_in(folder, "", &mut files).unwrap();
    files.sort();
    files
}

#[tokio::test]
async fn the_plan_says_which_mods_a_server_has_and_why() {
    let plan = bench().plan(&[]).await.unwrap();
    assert_eq!(
        verdicts(&plan),
        [
            ("Chat", Verdict::Runs(Reason::Jar)),
            ("Extra", Verdict::ClientOnly(Reason::Mod("Sodium".into()))),
            ("Lithium", Verdict::NobodySays),
            ("Sodium", Verdict::ClientOnly(Reason::Jar)),
        ]
    );
    assert_eq!(plan.loader_version, LOADER);
    assert_eq!(plan.java, 8);
    assert_eq!(plan.missing, ["Gone"]);
    assert!(plan.silent.is_empty());
    let parts: Vec<_> = plan.parts.iter().map(|it| it.part.clone()).collect();
    let other = |name: &str| ExportPart::Other(name.into());
    // Not the consent to the EULA that was given for another server.
    let expected = [ExportPart::Config, other("kubejs"), other("schematics")];
    assert_eq!(parts, expected);

    let mut options = plan.usual();
    assert_eq!(
        options.mods,
        ["chat.jar", "lithium.jar"].map(Into::into).into()
    );
    assert_eq!(options.parts, [ExportPart::Config, other("kubejs")].into());
    assert!(MEMORY.contains(&options.memory));
    assert!(plan.unmet(&options).is_empty());

    options.mods.remove("lithium.jar");
    options.mods.insert("extra.jar".into());
    let unmet = |name: &str, needs: &[&str]| Unmet {
        name: name.into(),
        needs: needs.iter().map(|it| it.to_string()).collect(),
    };
    let expected = [
        unmet("Chat", &["Lithium"]),
        unmet("Extra", &["Sodium", "absent"]),
    ];
    assert_eq!(plan.unmet(&options), expected);
}

#[tokio::test]
async fn a_website_says_it_where_the_jar_does_not() {
    let bench = bench();
    let server = ProviderServer::start().await;
    let sha1 = |file: &str| {
        let path = bench.pack.path().join(file);
        UnknownJar::read(&path, String::new()).unwrap().sha1
    };
    let file = |file: &str, project: &str| {
        let sha1 = sha1(file);
        let version = json!({
            "id": "v", "project_id": project, "name": "1", "version_number": "1",
            "date_published": "2026-01-01T00:00:00Z", "game_versions": [], "loaders": [],
            "version_type": "release", "downloads": 1, "dependencies": [],
            "files": [{
                "hashes": {"sha1": sha1, "sha512": ""}, "url": "https://example.invalid/a.jar",
                "filename": file, "primary": true, "size": 1,
            }],
        });
        (sha1, version)
    };
    let found = [file("lithium.jar", "L"), file("chat.jar", "C")];
    let found: serde_json::Map<_, _> = found.into_iter().collect();
    server.mock(|when, then| {
        when.path("/v2/version_files");
        then.status(200).json_body(serde_json::Value::from(found));
    });
    server.mock(|when, then| {
        when.path("/v2/projects");
        then.status(200).json_body(json!([
            {"id": "L", "status": "approved", "client_side": "optional", "server_side": "required"},
            {"id": "C", "status": "approved", "client_side": "required", "server_side": "unsupported"},
        ]));
    });
    let plan = bench.plan(&[Provider::Modrinth]).await.unwrap();
    let by = Reason::Site(Provider::Modrinth);
    assert_eq!(
        verdicts(&plan),
        [
            ("Chat", Verdict::ClientOnly(by.clone())),
            ("Extra", Verdict::ClientOnly(Reason::Mod("Sodium".into()))),
            ("Lithium", Verdict::Runs(by)),
            ("Sodium", Verdict::ClientOnly(Reason::Jar)),
        ]
    );
    drop(server);

    let server = ProviderServer::start().await;
    server.mock(|_, then| {
        then.status(500);
    });
    let plan = bench.plan(&[Provider::Modrinth]).await.unwrap();
    assert_eq!(plan.silent, [Provider::Modrinth]);
    assert!(plan.mods[2].verdict.is_in(), "nobody says");
}

#[tokio::test]
async fn a_folder_gets_all_that_a_server_needs_but_no_consent() {
    let bench = bench();
    let options = bench.plan(&[]).await.unwrap().usual();
    let options = ServerOptions {
        memory: 3072,
        ..options
    };
    let out = tempdir().unwrap();
    let folder = out.path().join("Server");
    std::fs::create_dir(&folder).unwrap();
    let to = Destination::Folder(folder.clone());
    let told = bench.write(&options, &to).await.unwrap();
    assert_eq!(
        files_in(&folder),
        [
            "README.txt",
            "config/lithium.properties",
            "fabric-server-launch.jar",
            "kubejs/server_scripts/a.js",
            "libraries/net/fabricmc/fabric-loader/0.20.1/fabric-loader-0.20.1.jar",
            "log4j2_112-116.xml",
            "mods/chat.jar",
            "mods/lithium.jar",
            "server.jar",
            "start.bat",
            "start.sh",
        ]
    );
    let text = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    assert!(text("start.sh").contains("\nMEMORY=3072\n"));
    assert!(text("start.sh").contains("-jar \"fabric-server-launch.jar\" nogui"));
    assert!(text("start.bat").contains("set MEMORY=3072\r\n"));
    let readme = text("README.txt");
    for said in ["Install Java 8.", "https://aka.ms/MinecraftEULA", "1.12.2"] {
        assert!(readme.contains(said), "{said}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = folder.join("start.sh").metadata().unwrap().permissions();
        assert_eq!(mode.mode() & 0o111, 0o111);
    }
    let fractions = told.iter().map(|event| match event {
        HostEvent::ExportProgress(progress) => progress.fraction(),
        other => panic!("{other:?}"),
    });
    let fractions: Vec<_> = fractions.collect();
    assert!(fractions.is_sorted(), "{fractions:?}");
    assert_eq!(
        told.last(),
        Some(&HostEvent::ExportProgress(Progress::DONE))
    );

    // It isn't written over.
    let error = bench.write(&options, &to).await.unwrap_err();
    assert_eq!(user_facing(error).to_string(), "errorFolderNotEmpty");
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 1);
}

/// Forge's own configuration logs messages as they are, and a Log4j from before
/// 2.10 does what they say.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[tokio::test]
async fn forges_server_logs_as_mojang_says_too() {
    let bench = bench();
    let version = "14.23.5.2847";
    let installer = old_installer(json!([]));
    bench.servers.has_forge("1.12.2", version, &installer);
    let made = format!("forge-1.12.2-{version}.jar");
    bench.servers.has_java(&format!("#!/bin/sh\ntouch {made}"));
    let mut manifest = read_manifest(&bench.mc_folder, "alpha");
    manifest.mod_loader = ModLoader::Forge;
    write_manifest(&bench.mc_folder, &manifest);
    let out = tempdir().unwrap();
    let to = Destination::Folder(out.path().join("server"));
    let options = bench.plan(&[]).await.unwrap().usual();
    bench.write(&options, &to).await.unwrap();
    let name = "log4j2_112-116.xml";
    let text = |file: &str| std::fs::read_to_string(to.path().join(file)).unwrap();
    assert_eq!(text(name), LOG_CONFIG);
    for script in ["start.sh", "start.bat"] {
        let passed = format!(" -Dlog4j.configurationFile={name} -jar \"{made}\"");
        assert!(text(script).contains(&passed), "{script}");
    }
}

#[tokio::test]
async fn an_archive_has_the_same_and_keeps_what_can_be_started() {
    let bench = bench();
    let mut options = bench.plan(&[]).await.unwrap().usual();
    options.mods = ["sodium.jar".to_string()].into();
    options.parts.clear();
    let out = tempdir().unwrap();
    let path = out.path().join("server.zip");
    std::fs::write(&path, "an older one").unwrap();
    let to = Destination::Zip(path.clone());
    bench.write(&options, &to).await.unwrap();
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&path).unwrap()).unwrap();
    let mode = archive.by_name("start.sh").unwrap().unix_mode().unwrap();
    assert_eq!(mode & 0o777, 0o755);
    let mut server = Vec::new();
    let mut entry = archive.by_name("server.jar").unwrap();
    entry.read_to_end(&mut server).unwrap();
    drop(entry);
    assert_eq!(server, b"server");
    assert!(archive.by_name("mods/sodium.jar").is_ok());
    assert!(archive.by_name("mods/lithium.jar").is_err());
    assert!(archive.by_name("config/lithium.properties").is_err());
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 1);
}

#[tokio::test]
async fn what_fails_leaves_nothing() {
    let bench = bench();
    let plan = bench.plan(&[]).await.unwrap();
    let out = tempdir().unwrap();
    let to = Destination::Folder(out.path().join("Server"));
    let events = CollectingEvents::default();
    let changed = bench.pack.path().join("lithium.jar");
    std::fs::write(changed, "another one").unwrap();
    let shared = bench.servers.shared();
    let written = write(&shared, &plan, &plan.usual(), &to, &events).await;
    let error = user_facing(written.unwrap_err()).to_string();
    assert_eq!(error, "errorLocalFileChanged");
    assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_modpack_for_another_loader_gets_no_server() {
    let bench = bench();
    let mut manifest = read_manifest(&bench.mc_folder, "alpha");
    manifest.mod_loader = ModLoader::Babric;
    write_manifest(&bench.mc_folder, &manifest);
    let error = bench.plan(&[]).await.unwrap_err();
    let error = user_facing(error).to_string();
    assert_eq!(error, "errorServerLoaderUnsupported");
}
