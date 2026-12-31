//! The Instances page, over instances made in the sandbox. Their versions come
//! from the real servers. No game is installed or started: what one would tell
//! of itself is made up.

use std::time::Duration;

use anyhow::{Context as _, Result};
use chrono::Utc;
use gpui::{AppContext as _, Context, px, size};
use quadrant_core::{
    account::minecraft::MinecraftError,
    events::{
        HostEvent, ImportProgress, InstanceChange, InstanceEvent, PlayingAs, RunningGame,
        RunningLoader,
    },
    launcher::{
        instance::{Instance, InstanceLoader, LoaderVersion, NewInstance},
        options::InstanceOptions,
    },
    models::{
        EnvVar, GameWindow, GraphicsChoice, InstallProgress, JavaChoice, JavaVendor, LogLevel,
        LogLine, ModLoader, Step, Transfer,
    },
};
use quadrant_host::{
    QuadrantHost,
    launcher::{InstanceInfo, InstanceInfos, InstanceState, PackGame},
};

use super::{Camera, NETWORK_SETTLE, Stage, WINDOW, samples, settings::apply};
use crate::{
    backend::Backend,
    color_theme,
    events::HostEvents,
    i18n::Locale,
    instances::{Instances, play},
    pages::{ChooseFor, InstanceTab as Tab, PrismImport, choose_instance},
    prefs::Prefs,
    route::Route,
};

const TABS: [(Tab, &str); 6] = [
    (Tab::Overview, "overview"),
    (Tab::Version, "version"),
    (Tab::Java, "java"),
    (Tab::LaunchOptions, "launch-options"),
    (Tab::Graphics, "graphics"),
    (Tab::Log, "log"),
];

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::Instances)?;
    camera.take(stage, "instances-empty.png").await?;
    stage.instances(|page, window, cx| page.preview_create(window, cx))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "instances-create.png").await?;
    stage.close_dialogs().await?;

    let made = on_host(stage, |host| async move { make(&host).await }).await?;
    show_states(stage, &made)?;
    let id = made.instances[0].instance.id().to_string();
    print_log(stage, &id)?;
    camera.take(stage, "instances.png").await?;
    stage.modpacks(|page, _, cx| page.revalidate(cx))?;
    camera.take(stage, "instances-modpacks.png").await?;
    stage.show(Route::Instances)?;
    details(stage, camera, &made, "").await?;
    looks(stage, camera, &made).await?;

    let ids = made.instances.iter().map(|info| info.instance.id());
    let ids: Vec<_> = ids.map(str::to_string).collect();
    on_host(stage, |host| async move {
        for id in ids {
            host.launcher().delete(&id).await?;
        }
        Ok(())
    })
    .await?;
    stage.update(|_, cx| Instances::changed(cx))
}

/// Everything the page has, in a light theme, in one with edges of its own and
/// in Ukrainian, in the smallest window.
async fn looks(stage: &Stage, camera: &Camera, made: &InstanceInfos) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let ukrainian = Prefs {
        locale: Locale::Ukrainian,
        ..base.clone()
    };
    let themes = color_theme::built_in()
        .iter()
        .filter(|theme| ["light", "launcher"].contains(&theme.id.as_str()))
        .map(|theme| {
            let prefs = Prefs {
                color_theme: theme.id.clone(),
                ..base.clone()
            };
            (theme.id.as_str(), prefs)
        });
    let themes: Vec<_> = themes.collect();
    stage.resize(size(px(800.), px(600.)))?;
    for (name, prefs) in themes.into_iter().chain([("uk", ukrainian)]) {
        apply(stage, prefs)?;
        stage.instances(|page, _, cx| page.back(cx))?;
        show_states(stage, made)?;
        camera.take(stage, &format!("instances-{name}.png")).await?;
        stage.instances(|page, window, cx| page.preview_create(window, cx))?;
        stage.timer(NETWORK_SETTLE).await;
        camera
            .take(stage, &format!("instances-create-{name}.png"))
            .await?;
        stage.close_dialogs().await?;
        details(stage, camera, made, &format!("-{name}")).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)
}

/// The tabs of the first instance and the dialogs about it.
async fn details(stage: &Stage, camera: &Camera, made: &InstanceInfos, suffix: &str) -> Result<()> {
    let first = made.instances[0].instance.clone();
    let id = first.id().to_string();
    stage.instances(|page, window, cx| page.open(id.clone(), window, cx))?;
    stage.timer(NETWORK_SETTLE).await;
    for (tab, name) in TABS {
        stage.instances(|page, _, cx| page.preview_tab(tab, cx))?;
        if matches!(tab, Tab::Log) {
            print_log(stage, &id)?;
        }
        let picture = |part| format!("instance-{name}{suffix}{part}.png");
        camera.take(stage, &picture("")).await?;
        if matches!(tab, Tab::Java | Tab::LaunchOptions) {
            let small = stage.update(|window, _| window.viewport_size())?;
            stage.resize(size(small.width, px(1500.)))?;
            camera.take(stage, &picture("-all")).await?;
            stage.resize(small)?;
        }
    }
    let forge = made.instances[1].instance.id().to_string();
    stage.instances(|page, window, cx| {
        page.open(forge, window, cx);
        page.preview_tab(Tab::Version, cx);
    })?;
    stage.timer(NETWORK_SETTLE).await;
    camera
        .take(stage, &format!("instance-forge{suffix}.png"))
        .await?;
    stage.instances(|page, window, cx| page.open(id.clone(), window, cx))?;
    stage.instances(|page, window, cx| page.preview_delete(&first, window, cx))?;
    camera
        .take(stage, &format!("instance-delete{suffix}.png"))
        .await?;
    stage.close_dialogs().await?;
    let first = &made.instances[0].instance;
    stage.instances(|page, window, cx| page.preview_export(first, window, cx))?;
    stage.timer(Duration::from_secs(1)).await;
    camera
        .take(stage, &format!("instance-export{suffix}.png"))
        .await?;
    stage.close_dialogs().await?;
    stage.update(|window, cx| {
        choose_instance(
            crate::harness::stage::BETA_PACK.into(),
            ChooseFor::Play,
            window,
            cx,
        )
    })?;
    camera
        .take(stage, &format!("instance-choose{suffix}.png"))
        .await?;
    stage.close_dialogs().await?;
    let other = made.instances[3].instance.id().to_string();
    stage.update(|window, cx| {
        play::no_player(
            &MinecraftError::NotConnected.into(),
            other,
            Default::default(),
            window,
            cx,
        )
    })?;
    camera
        .take(stage, &format!("instance-play{suffix}.png"))
        .await?;
    stage.close_dialogs().await?;
    // The same instance, had its modpack moved on.
    let mut moved = made.clone();
    moved.instances[0].made_for = Some(PackGame {
        minecraft_version: "1.20.1".into(),
        loader: Some(ModLoader::Fabric),
    });
    preview(stage, moved)?;
    stage.instances(|page, _, cx| page.preview_tab(Tab::Overview, cx))?;
    camera
        .take(stage, &format!("instance-moved{suffix}.png"))
        .await?;
    show_states(stage, made)?;
    stage.settings(|page, window, cx| page.preview_launcher_defaults(window, cx))?;
    let small = stage.update(|window, _| window.viewport_size())?;
    stage.resize(size(small.width, px(4400.)))?;
    camera
        .take(stage, &format!("settings-launcher{suffix}.png"))
        .await?;
    stage.resize(small)?;
    stage.settings(|page, window, cx| page.preview_launcher_defaults(window, cx))?;
    prism_import(stage, camera, suffix).await?;
    stage.show(Route::Instances)
}

/// The list of Prism Launcher's instances in the settings, and its import.
async fn prism_import(stage: &Stage, camera: &Camera, suffix: &str) -> Result<()> {
    stage.show(Route::Settings)?;
    let import = |change: fn(&mut PrismImport, &mut Context<PrismImport>)| {
        stage.settings(move |page, _, cx| page.prism_import_view().update(cx, change))
    };
    import(PrismImport::toggle)?;
    stage.timer(Duration::from_secs(1)).await;
    let small = stage.update(|window, _| window.viewport_size())?;
    stage.resize(size(small.width, px(3000.)))?;
    import(|import, cx| import.preview(None, cx))?;
    camera
        .take(stage, &format!("settings-prism-import{suffix}.png"))
        .await?;
    import(|import, cx| {
        let progress = ImportProgress {
            name: "Survival".into(),
            bytes_done: 1_290_000_000,
            bytes: 3_400_000_000,
        };
        import.preview(Some(progress), cx)
    })?;
    camera
        .take(stage, &format!("settings-prism-importing{suffix}.png"))
        .await?;
    import(|import, cx| {
        import.preview(None, cx);
        import.toggle(cx);
    })?;
    stage.resize(small)
}

pub(super) async fn on_host<T: Send + 'static, Fut>(
    stage: &Stage,
    f: impl FnOnce(QuadrantHost) -> Fut + Send + 'static,
) -> Result<T>
where
    Fut: Future<Output = Result<T>> + Send + 'static,
{
    let task = stage.update(|_, cx| Backend::global(cx).run(cx, f))?;
    task.await
}

async fn make(host: &QuadrantHost) -> Result<InstanceInfos> {
    let launcher = host.launcher();
    let latest = |kind| {
        Some(InstanceLoader {
            kind,
            version: LoaderVersion::Latest,
        })
    };
    for (name, version, loader, days, hours) in [
        ("Cozy survival", "1.21.1", latest(ModLoader::Fabric), 0, 61),
        (
            "Create: Above and Beyond",
            "1.20.1",
            latest(ModLoader::Forge),
            1,
            12,
        ),
        ("Newest snapshot", "26.1", None, 12, 0),
        ("Vanilla", "1.21.1", None, 400, 3),
        (
            "Skyblock with friends, the second season",
            "1.21.1",
            latest(ModLoader::NeoForge),
            0,
            0,
        ),
    ] {
        let new = NewInstance {
            name: name.into(),
            minecraft_version: version.into(),
            loader,
            options: InstanceOptions::default(),
        };
        let id = launcher.create(new)?.id().to_string();
        if hours > 0 {
            launcher.edit(&id, |instance: &mut Instance| {
                let at = Utc::now() - chrono::TimeDelta::days(days);
                instance.played(at, hours * 3600 + 780);
            })?;
        }
    }
    let infos = launcher.list()?;
    let first = infos.instances.first().context("none was made")?;
    let id = first.instance.id().to_string();
    let saves = launcher.game_folder(&id)?.join("saves");
    for world in ["New World", "Creative test", "Hardcore, day 812"] {
        std::fs::create_dir_all(saves.join(world))?;
        std::fs::write(saves.join(world).join("level.dat"), "world")?;
    }
    launcher.edit(&id, |instance| {
        instance.options = InstanceOptions {
            java: Some(JavaChoice::Managed {
                vendor: JavaVendor::Temurin,
                major: 21,
            }),
            min_memory: Some(1024),
            max_memory: Some(6144),
            jvm_args: Some("-XX:+UseZGC -Dname='with space'".into()),
            game_args: Some("--username 'nobody'".into()),
            env: Some(vec![EnvVar {
                name: "MESA_LOADER_DRIVER_OVERRIDE".into(),
                value: "radeonsi".into(),
            }]),
            window: Some(GameWindow::Size {
                width: 1920,
                height: 1080,
            }),
            graphics: Some(GraphicsChoice::Zink),
            ..InstanceOptions::default()
        };
    })?;
    launcher
        .apply_modpack(&id, samples::ALPHA_PACK, false)
        .await?;
    launcher.bind_modpack(samples::ALPHA_PACK, Some(&id))?;
    launcher.list()
}

/// The instances with something to show on every card.
fn show_states(stage: &Stage, made: &InstanceInfos) -> Result<()> {
    let states = [
        InstanceState::Idle,
        InstanceState::Installing {
            progress: Some(InstallProgress {
                step: Step::Assets,
                transfer: Transfer {
                    files_done: 1800,
                    files: 4100,
                    bytes_done: 190_000_000,
                    bytes: 412_000_000,
                },
            }),
        },
        InstanceState::Running {
            game: RunningGame {
                started: Utc::now(),
                player: PlayingAs::Player {
                    name: "Alex".into(),
                },
                minecraft_version: "26.1".into(),
                loader: Some(RunningLoader {
                    kind: ModLoader::Fabric,
                    version: "0.17.0".into(),
                    is_fallback: false,
                }),
                java: 25,
            },
        },
    ];
    let mut infos = made.clone();
    infos.instances[1].modpack = Some(crate::harness::stage::BETA_PACK.to_string());
    for (info, state) in infos.instances.iter_mut().zip(states) {
        *info = InstanceInfo {
            state,
            ..info.clone()
        };
    }
    preview(stage, infos)
}

fn preview(stage: &Stage, infos: InstanceInfos) -> Result<()> {
    stage.update(|_, cx| {
        Instances::global(cx).update(cx, |instances, cx| instances.preview(infos, cx))
    })
}

fn print_log(stage: &Stage, id: &str) -> Result<()> {
    let line = |level, text: &str| LogLine {
        level,
        text: text.into(),
    };
    let info = Some(LogLevel::Info);
    let mut lines = vec![
        line(
            info,
            "[12:01:07] [main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.17.0",
        ),
        line(
            info,
            "[12:01:07] [main/INFO]: Loading 3 mods: iris, lithium, sodium",
        ),
        line(
            Some(LogLevel::Warning),
            "[12:01:08] [main/WARN]: Mod 'sodium' asks for a resource pack that isn't there, so the one the game has is used in its place",
        ),
        line(
            Some(LogLevel::Debug),
            "[12:01:09] [Render thread/DEBUG]: Created: 1024x512x4 minecraft:textures/atlas/blocks.png-atlas",
        ),
        line(
            Some(LogLevel::Error),
            "[12:01:10] [Render thread/ERROR]: Failed to load a sound: java.io.FileNotFoundException",
        ),
        line(
            Some(LogLevel::Error),
            "    at net.minecraft.client.sounds.SoundBufferLibrary.load(SoundBufferLibrary.java:42)",
        ),
    ];
    let troubles = lines.split_off(2);
    lines.extend((0..30).map(|n| {
        let text = format!(
            "[12:02:{n:02}] [Server thread/INFO]: Alex has made the advancement [Stone Age {n}]"
        );
        line(info, &text)
    }));
    lines.extend(troubles);
    let event = HostEvent::Instance(InstanceEvent {
        instance: id.to_string(),
        change: InstanceChange::Printed(lines.into()),
    });
    stage.update(|_, cx| {
        let events = HostEvents::global(cx);
        cx.update_entity(&events, |_, cx| cx.emit(event));
    })
}
