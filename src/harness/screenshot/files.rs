//! Files dropped on the window, and the export dialog, over made-up files and a
//! few real mods, which come from Modrinth. Nothing is added or exported.

use std::{
    fs::File,
    io::Write as _,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Result;
use gpui::{Entity, px, size};
use quadrant_core::{
    http::client_builder,
    pack_export::{ExportFormat, ExportPlan},
};

use super::{Camera, NETWORK_SETTLE, Stage, WINDOW, samples::ALPHA_PACK, settings::apply};
use crate::{
    backend::Backend,
    color_theme,
    harness::stage::BETA_PACK,
    i18n::{Locale, t},
    loadable::Loadable,
    local_packs::LocalPacks,
    pages::{
        Target, add_files,
        export::{self, ExportForm, Format},
    },
    prefs::Prefs,
};

/// Where Modrinth has them.
const MODS: [&str; 3] = [
    "AANobbMI/versions/P6SEPTir/sodium-fabric-0.8.15%2Bmc1.21.1.jar",
    "mOgUt4GM/versions/xhN1IvHi/modmenu-11.0.1.jar",
    "u6dRKJwZ/versions/8v3RFqan/jei-1.20.1-forge-15.75.0.244.jar",
];

struct Samples {
    dir: PathBuf,
    /// One of every kind.
    mixed: Vec<PathBuf>,
    /// Too many to look at.
    many: Vec<PathBuf>,
    mrpack: PathBuf,
    prism: PathBuf,
}

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    let samples = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            let samples = Samples::write().await?;
            let game = play(&host).await?;
            for file in 0..42 {
                write(&game.join(format!("config/mod-{file}.toml")), "a = 1")?;
            }
            zip(
                &game.join("resourcepacks/Fresh Animations.zip"),
                &[("pack.mcmeta", "{}"), ("assets/a.png", "")],
            )?;
            for world in ["New World", "Hardcore, day 812"] {
                write(&game.join("saves").join(world).join("level.dat"), "world")?;
            }
            Ok(samples)
        })
    })?;
    let samples = samples.await?;
    stage.update(|_, cx| {
        LocalPacks::changed(cx);
        #[cfg(feature = "launcher")]
        crate::instances::Instances::changed(cx);
    })?;
    stage.open_details(ALPHA_PACK)?;
    stage.timer(Duration::from_secs(1)).await;

    let done = pictures(stage, camera, &samples).await;
    std::fs::remove_dir_all(&samples.dir)?;
    done
}

async fn pictures(stage: &Stage, camera: &Camera, samples: &Samples) -> Result<()> {
    veil(stage, camera, samples, "").await?;
    dialogs(stage, camera, samples, "").await?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let in_theme = |id: &str| {
        let theme = color_theme::built_in()
            .iter()
            .find(|it| it.id.as_str() == id);
        Prefs {
            color_theme: theme.map_or_else(|| base.color_theme.clone(), |it| it.id.clone()),
            ..base.clone()
        }
    };
    let in_locale = |locale| Prefs {
        locale,
        ..base.clone()
    };
    for (name, prefs) in [
        ("-light", in_theme("light")),
        ("-launcher", in_theme("launcher")),
        ("-uk", in_locale(Locale::named("uk"))),
        ("-tr", in_locale(Locale::named("tr"))),
    ] {
        apply(stage, prefs)?;
        stage.resize(size(px(800.), px(500.)))?;
        veil(stage, camera, samples, name).await?;
        dialogs(stage, camera, samples, name).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)
}

/// What is over the window while files are dragged over it and looked at.
async fn veil(stage: &Stage, camera: &Camera, samples: &Samples, look: &str) -> Result<()> {
    let hover = |target: bool| {
        stage.update(|_, cx| {
            let target = target.then(|| Target::of_modpack(ALPHA_PACK, cx));
            let paths = &samples.mixed;
            add_files::view(cx).update(cx, |view, cx| view.dragged_over(paths, target, cx));
        })
    };
    for (name, target) in [("drop", true), ("drop-anywhere", false)] {
        hover(target)?;
        stage.settle_frames().await?;
        // The pointer that moves without files takes it away again.
        hover(target)?;
        stage.settle_frames().await?;
        camera.take_now(stage, &format!("files/{name}{look}.png"))?;
    }
    stage.update(|_, cx| add_files::view(cx).update(cx, |view, cx| view.left(cx)))
}

async fn dialogs(stage: &Stage, camera: &Camera, samples: &Samples, look: &str) -> Result<()> {
    let name = |picture: &str| format!("files/{picture}{look}.png");
    let add = |paths: &[PathBuf], target: bool| {
        let paths = paths.to_vec();
        stage.update(|window, cx| {
            let target = target.then(|| Target::of_modpack(ALPHA_PACK, cx));
            add_files::add(paths, target, window, cx);
        })
    };
    add(&samples.mixed, true)?;
    stage.settle_frames().await?;
    camera.take_now(stage, &name("looking"))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &name("found")).await?;
    stage.close_dialogs().await?;
    add(&samples.mixed[..4], false)?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &name("found-anywhere")).await?;
    stage.close_dialogs().await?;
    for (picture, paths) in [
        ("found-many", &samples.many[..]),
        ("import", std::slice::from_ref(&samples.mrpack)),
        ("import-games", std::slice::from_ref(&samples.prism)),
    ] {
        add(paths, true)?;
        camera.take(stage, &name(picture)).await?;
        stage.close_dialogs().await?;
    }

    let form = ask_export(stage, ALPHA_PACK)?;
    for (picture, format) in [
        #[cfg(feature = "launcher")]
        ("export-prism", Format::Prism),
        ("export-quadrant", Format::Quadrant),
    ] {
        stage.update(|_, cx| form.update(cx, |form, cx| form.pick(format, cx)))?;
        camera.take(stage, &name(picture)).await?;
    }
    let show = |found| {
        stage.update(|_, cx| {
            form.update(cx, |form, cx| {
                form.preview_plan(ExportFormat::Modrinth, found, cx)
            })
        })
    };
    show(Loadable::Loading)?;
    camera.take(stage, &name("export-asks")).await?;
    show(Loadable::Ready(plan(false)?))?;
    camera.take(stage, &name("export-modrinth")).await?;
    show(Loadable::Ready(plan(true)?))?;
    camera.take(stage, &name("export-blocked")).await?;
    stage.update(|_, cx| export::preview_running(true, cx))?;
    camera.take(stage, &name("export-running")).await?;
    stage.update(|_, cx| export::preview_running(false, cx))?;
    show(Loadable::Failed(t("errorNetwork")))?;
    camera.take(stage, &name("export-failed")).await?;
    stage.close_dialogs().await?;

    ask_export(stage, BETA_PACK)?;
    camera.take(stage, &name("export-pack-only")).await?;
    stage.close_dialogs().await
}

fn ask_export(stage: &Stage, modpack: &'static str) -> Result<Entity<ExportForm>> {
    let form = stage.update(|window, cx| {
        let target = Target::of_modpack(modpack, cx);
        export::open(target, window, cx)
    })?;
    stage.draw()?;
    Ok(form)
}

/// What is found out about [`ALPHA_PACK`]. CurseForge isn't asked, which needs
/// a key.
fn plan(has_blocked: bool) -> Result<ExportPlan> {
    let file = |name: &str, is_on: bool, is_mod: bool, way: &str| {
        serde_json::json!({
            "name": name, "fileName": name, "size": 1, "isOn": is_on, "isMod": is_mod,
            "way": way,
        })
    };
    let mut files = vec![
        file("Sodium", true, true, "link"),
        file("Home-made", true, true, "inside"),
        file("Dynamic Lights", false, true, "link"),
        file("Fresh Animations", true, false, "link"),
        file("Complementary", true, false, "link"),
    ];
    if has_blocked {
        files.push(file("Xaero's Minimap", true, true, "blocked"));
        files.push(file("Just Enough Items", true, true, "blocked"));
    }
    Ok(serde_json::from_value(serde_json::json!({
        "format": "modrinth", "modpack": ALPHA_PACK, "minecraftVersion": "1.21.1",
        "modLoader": "Fabric", "loaderVersion": "0.16.5", "files": files, "settings": 214,
    }))?)
}

/// The game that plays [`ALPHA_PACK`], which has two mods more, one of them off.
async fn play(host: &quadrant_host::QuadrantHost) -> Result<PathBuf> {
    let folder = host.get_minecraft_folder()?;
    let pack = folder.join("modpacks").join(ALPHA_PACK);
    let about = r#"{"id":"dynamic-lights","name":"Dynamic Lights","version":"4.1"}"#;
    zip(
        &pack.join("dynamic-lights.jar.disabled"),
        &[("fabric.mod.json", about)],
    )?;
    #[cfg(feature = "launcher")]
    {
        let launcher = host.launcher();
        let made = launcher.new_for_modpack(ALPHA_PACK)?;
        launcher.bind_modpack(ALPHA_PACK, Some(made.id()))?;
        launcher.game_folder(made.id())
    }
    #[cfg(not(feature = "launcher"))]
    Ok(folder)
}

impl Samples {
    async fn write() -> Result<Self> {
        let dir = std::env::temp_dir().join("quadrant-sample-files");
        std::fs::create_dir_all(&dir)?;
        let client = client_builder().build()?;
        let mut mixed = Vec::new();
        for link in MODS {
            let name = link.rsplit('/').next().unwrap_or(link).replace("%2B", "+");
            let link = format!("https://cdn.modrinth.com/data/{link}");
            let bytes = client.get(link).send().await?.error_for_status()?;
            let path = dir.join(name);
            std::fs::write(&path, bytes.bytes().await?)?;
            mixed.push(path);
        }
        let own = r#"{"id":"home-made","name":"A mod somebody made at home that has quite a long name","version":"1"}"#;
        for (name, files) in [
            ("home-made.jar", &[("fabric.mod.json", own)][..]),
            (
                "Faithful 32x.zip",
                &[("pack.mcmeta", "{}"), ("assets/a.png", "")],
            ),
            ("Complementary.zip", &[("shaders/final.fsh", "")]),
            (
                "Terralith.zip",
                &[("pack.mcmeta", "{}"), ("data/a.json", "")],
            ),
            ("Skyblock.zip", &[("Skyblock/level.dat", "world")]),
            ("notes.zip", &[("notes.txt", "Buy milk")]),
        ] {
            let path = dir.join(name);
            zip(&path, files)?;
            mixed.push(path);
        }
        let mut many = Vec::new();
        for ix in 0..500 {
            let path = dir.join(format!("Pack number {ix:03}.zip"));
            zip(&path, &[("pack.mcmeta", "{}"), ("assets/a.png", "")])?;
            many.push(path);
        }
        let file = |name: &str, link: &str, env: &str| {
            serde_json::json!({
                "path": format!("mods/{name}"), "fileSize": 1,
                "hashes": {"sha1": "0".repeat(40), "sha512": "0".repeat(128)},
                "downloads": [link], "env": {"client": env, "server": "optional"},
            })
        };
        let index = serde_json::json!({
            "formatVersion": 1, "game": "minecraft", "versionId": "3.2",
            "name": "Better Minecraft with friends, the second season",
            "dependencies": {"minecraft": "1.21.1", "fabric-loader": "0.16.5"},
            "files": [
                file("a.jar", "https://cdn.modrinth.com/data/AANobbMI/versions/a/a.jar", "required"),
                file("b.jar", "https://cdn.modrinth.com/data/AANobbMI/versions/b/b.jar", "optional"),
                file("c.jar", "https://github.com/a/b/releases/download/1/c.jar", "required"),
            ],
        });
        let mrpack = dir.join("better.mrpack");
        zip(
            &mrpack,
            &[("modrinth.index.json", index.to_string().as_str())],
        )?;
        let prism = dir.join("Survival with friends.zip");
        let pack =
            r#"{"formatVersion":1,"components":[{"uid":"net.minecraft","version":"1.21.1"}]}"#;
        let named = "[General]\nname=Survival with friends\n";
        zip(&prism, &[("instance.cfg", named), ("mmc-pack.json", pack)])?;
        Ok(Self {
            dir,
            mixed,
            many,
            mrpack,
            prism,
        })
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    Ok(std::fs::write(path, text)?)
}

fn zip(path: &Path, files: &[(&str, &str)]) -> Result<()> {
    write(path, "")?;
    let mut archive = zip::ZipWriter::new(File::create(path)?);
    for (name, text) in files {
        archive.start_file(*name, zip::write::SimpleFileOptions::default())?;
        archive.write_all(text.as_bytes())?;
    }
    archive.finish()?;
    Ok(())
}
