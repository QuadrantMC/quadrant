//! What there is to choose for a game, on the page of its entry and in the
//! settings, for a computer with two graphics cards and two accounts.

use anyhow::{Context as _, Result};
use gpui::{Context, Pixels, Size, Window, px, size};
use quadrant_core::{
    launcher::{options::InstanceOptions, platform::Platform},
    models::{
        EnvVar, GameWindow, GraphicsCard, GraphicsChoice, JavaChoice, JavaVendor, WhilePlaying,
    },
    settings::JAVA_FOLDERS,
};
use quadrant_host::{QuadrantHost, launcher::Profiler};

use super::{Camera, NETWORK_SETTLE, Stage, WINDOW, samples::ALPHA_PACK, settings::apply};
use crate::{
    backend::Backend,
    color_theme,
    i18n::Locale,
    instances::{Instances, Players},
    pages::{EntryTab as Tab, ModpacksPage, preview_cards},
    prefs::Prefs,
    route::Route,
};

const SMALLEST: Size<Pixels> = size(px(800.), px(500.));

const CARDS: [&str; 2] = ["Intel Iris Xe Graphics", "NVIDIA GeForce RTX 4070 Laptop"];
/// Each with whether they have played on this computer.
const PLAYERS: [(&str, bool); 2] = [("Alex", true), ("SteveOnTheSchoolLaptop", false)];

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    let make = stage.update(|_, cx| {
        preview_cards(&CARDS, cx);
        Backend::global(cx).run(cx, |host| async move { make(&host) })
    })?;
    let id = make.await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let in_theme = |theme: &str| {
        let theme = color_theme::built_in()
            .iter()
            .find(|it| it.id.as_str() == theme);
        Prefs {
            color_theme: theme.expect("it is built in").id.clone(),
            ..base.clone()
        }
    };
    let speaking = |locale| Prefs {
        locale,
        ..base.clone()
    };
    for (suffix, window, prefs) in [
        ("", WINDOW, base.clone()),
        ("-light", WINDOW, in_theme("light")),
        ("-launcher", WINDOW, in_theme("launcher")),
        ("-small", SMALLEST, base.clone()),
        ("-uk", SMALLEST, speaking(Locale::named("uk"))),
        ("-tr", SMALLEST, speaking(Locale::named("tr"))),
    ] {
        apply(stage, prefs)?;
        looks(stage, camera, &id, window, suffix).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)?;
    let delete = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move { host.launcher().erase(&id).await })
    })?;
    delete.await?;
    stage.update(|_, cx| Instances::changed(cx))
}

async fn looks(
    stage: &Stage,
    camera: &Camera,
    id: &str,
    window: Size<Pixels>,
    suffix: &str,
) -> Result<()> {
    let picture = |part: &str| format!("options{part}{suffix}.png");
    let tall = size(window.width, px(4200.));
    stage.resize(window)?;
    for (part, own) in [("", InstanceOptions::default()), ("-own", own())] {
        let edit = stage.update(|_, cx| {
            let id = id.to_string();
            Backend::global(cx).run(cx, |host| async move {
                host.launcher().edit(&id, |instance| instance.options = own)
            })
        })?;
        edit.await?;
        stage.update(|_, cx| Instances::changed(cx))?;
        stage.settle_frames().await?;
        let id = id.to_string();
        stage.modpacks(|page, window, cx| page.open_instance(id, Tab::GameSettings, window, cx))?;
        stage.timer(NETWORK_SETTLE).await;
        camera.take(stage, &picture(part)).await?;
        if part.is_empty() {
            stage.wheel(-450.)?;
            camera.take(stage, &picture("-scrolled")).await?;
            stage.modpacks(|page, window, cx| find(page, "command", window, cx))?;
            camera.take(stage, &picture("-found")).await?;
            stage.modpacks(|page, window, cx| find(page, "", window, cx))?;
            stage.wheel(1_000_000.)?;
        }
        stage.modpacks(|page, _, cx| {
            if let Some(settings) = page.game_settings(cx) {
                Players::global(cx).update(cx, |it, cx| it.preview(&PLAYERS, cx));
                settings.update(cx, |settings, cx| settings.preview(cx));
            }
        })?;
        stage.resize(tall)?;
        camera.take(stage, &picture(&format!("{part}-all"))).await?;
        stage.resize(window)?;
        stage.modpacks(|page, _, cx| page.back(cx))?;
        stage.settle_frames().await?;
    }
    stage.settings(|page, _, cx| page.preview_launcher_defaults(cx))?;
    stage.resize(tall)?;
    camera.take(stage, &picture("-settings")).await?;
    stage.resize(window)?;
    stage.settings(|page, _, cx| page.preview_launcher_defaults(cx))?;
    stage.show(Route::Modpacks)
}

fn find(page: &ModpacksPage, text: &str, window: &mut Window, cx: &mut Context<ModpacksPage>) {
    if let Some(settings) = page.game_settings(cx) {
        settings.update(cx, |settings, cx| settings.find(text, window, cx));
    }
}

/// A game that has a recording, on a computer that has VisualVM and had
/// JProfiler.
fn make(host: &QuadrantHost) -> Result<String> {
    let launcher = host.launcher();
    let id = launcher.new_for_modpack(ALPHA_PACK)?.id().to_string();
    launcher.bind_modpack(ALPHA_PACK, Some(&id))?;
    let game = launcher.game_folder(&id)?;
    let folder = game.parent().context("it is in the instance's")?;
    let recordings = folder.join("run/recordings");
    std::fs::create_dir_all(&recordings)?;
    std::fs::write(recordings.join("sample.jfr"), vec![0; 18_400_000])?;
    let visualvm = folder.join("visualvm");
    std::fs::write(&visualvm, "")?;
    let visualvm = visualvm.to_string_lossy().into_owned();
    let javas = folder.join("javas");
    for (vendor, version) in [
        ("GraalVM Community", "21.0.2"),
        ("JetBrains s.r.o.", "17.0.14"),
    ] {
        let home = javas.join(version);
        std::fs::create_dir_all(home.join("bin"))?;
        let program = Platform::current().os.java_program();
        std::fs::write(home.join("bin").join(program), "")?;
        let release = format!("IMPLEMENTOR=\"{vendor}\"\nJAVA_VERSION=\"{version}\"\n");
        std::fs::write(home.join("release"), release)?;
    }
    let javas = javas.to_string_lossy().into_owned();
    host.change_settings(|values| {
        JAVA_FOLDERS.write(values, vec![javas]);
        let settings = Profiler::ALL.map(Profiler::setting);
        settings[0].write(values, Some(visualvm));
        settings[1].write(values, Some("/opt/jprofiler15".into()));
    })?;
    Ok(id)
}

/// Options that follow no setting.
fn own() -> InstanceOptions {
    InstanceOptions {
        java: Some(JavaChoice::Managed {
            vendor: JavaVendor::Temurin,
            major: 21,
            version: Some("21.0.8+9".into()),
        }),
        min_memory: Some(1024),
        max_memory: Some(6144),
        jvm_args: Some("-XX:+UseZGC -Dname='with space'".into()),
        env: Some(vec![EnvVar {
            name: "MESA_LOADER_DRIVER_OVERRIDE".into(),
            value: "radeonsi".into(),
        }]),
        window: Some(GameWindow::Size {
            width: 1920,
            height: 1080,
        }),
        wrapper: Some("gamemoderun".into()),
        graphics: Some(GraphicsChoice::Zink),
        graphics_card: Some(GraphicsCard::Fast),
        while_playing: Some(WhilePlaying::Quit),
        open_log: Some(true),
        back_up_worlds: Some(false),
        ..InstanceOptions::default()
    }
}
