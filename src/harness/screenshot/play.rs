//! The Play page and what it opens, over instances made in the sandbox. Their
//! versions come from the real servers. No game is installed or started: what one
//! would tell of itself is made up.

use std::time::Duration;

use anyhow::{Context as _, Result};
use chrono::Utc;
use gpui::{AppContext as _, Context, Pixels, Point, Size, point, px, size};
use quadrant_core::{
    account::minecraft::MinecraftError,
    events::{
        HostEvent, ImportProgress, InstanceChange, InstanceEvent, PlayingAs, RunningGame,
        RunningLoader,
    },
    launcher::{
        instance::{Instance, InstanceLoader, LoaderVersion, NewInstance},
        options::InstanceOptions,
        places::Place,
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

use super::{
    Camera, NETWORK_SETTLE, Stage, WINDOW, motion::slowed_down, samples::ALPHA_PACK,
    settings::apply,
};
use crate::{
    backend::Backend,
    color_theme,
    events::HostEvents,
    harness::stage::BETA_PACK,
    i18n::Locale,
    instances::{Instances, play},
    pages::{EntryTab as Tab, GamesImport},
    prefs::Prefs,
    route::Route,
};

const TABS: [(Tab, &str); 5] = [
    (Tab::Mods, "mods"),
    (Tab::Worlds, "worlds"),
    (Tab::Screenshots, "screenshots"),
    (Tab::GameSettings, "game-settings"),
    (Tab::Log, "log"),
];

/// The smallest window there can be.
pub const SMALLEST: Size<Pixels> = size(px(800.), px(500.));

/// The button in the list's toolbar that makes something new, from the right.
const NEW: Point<Pixels> = point(px(151.), px(129.));

/// Between the rail and the list, where a press only closes a menu.
const BESIDE: Point<Pixels> = point(px(93.), px(250.));

/// The menu of the entry on top, from the left.
const MORE_ON_TOP: Point<Pixels> = point(px(557.), px(375.));

/// The menu of the entry after it, from the right.
const MORE: Point<Pixels> = point(px(102.), px(485.));

/// How far the list is scrolled for the menus of the entries, which the
/// smallest window doesn't show otherwise.
const SCROLLED: f32 = 100.;

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    camera.take(stage, "play-new.png").await?;
    stage.modpacks(|page, window, cx| page.preview_minecraft_dialog(window, cx))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "play-minecraft.png").await?;
    stage.close_dialogs().await?;

    let made = on_host(stage, |host| async move { make(&host).await }).await?;
    show_states(stage, &made)?;
    print_log(stage, made.instances[0].instance.id())?;
    for (window, suffix) in [(WINDOW, ""), (SMALLEST, "-small")] {
        stage.resize(window)?;
        list(stage, camera, &made, suffix).await?;
        entries(stage, camera, &made, suffix).await?;
        backup(stage, camera, &made, suffix).await?;
    }
    stage.resize(WINDOW)?;
    details(stage, camera, &made, "").await?;
    looks(stage, camera, &made).await?;

    let ids = made.instances.iter().map(|info| info.instance.id());
    let ids: Vec<_> = ids.map(str::to_string).collect();
    on_host(stage, |host| async move {
        for id in ids {
            host.launcher().erase(&id).await?;
        }
        Ok(())
    })
    .await?;
    stage.update(|_, cx| Instances::changed(cx))
}

/// In the default theme and in one with a bevel, slowed down: the tile of the
/// open tab on its way to another one as their pages slide past each other, the
/// same back, and turned around midway.
pub async fn tabs(stage: &Stage, camera: &Camera) -> Result<()> {
    let made = on_host(stage, |host| async move { make(&host).await }).await?;
    show_states(stage, &made)?;
    print_log(stage, made.instances[0].instance.id())?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let id = made.instances[0].instance.id().to_string();
    let open = |tab| {
        let id = id.clone();
        move |stage: &Stage| {
            stage.modpacks(|page, window, cx| page.open_instance(id, tab, window, cx))
        }
    };
    for theme in ["quadrant", "launcher"] {
        open(Tab::Mods)(stage)?;
        slowed_down(stage, theme, &base)?;
        let name = |what: &str| format!("tabs/{theme}-{what}");
        camera.take(stage, &name("rest.png")).await?;
        let whole = [300, 700, 1200, 1800, 2600, 7000];
        for (tab, what) in [(Tab::GameSettings, "right"), (Tab::Mods, "left")] {
            camera
                .timeline(stage, &name(what), open(tab), &whole)
                .await?;
        }
        camera
            .timeline(stage, &name("log"), open(Tab::Log), &[900])
            .await?;
        camera
            .timeline(
                stage,
                &name("turned"),
                open(Tab::Worlds),
                &[300, 1200, 7000],
            )
            .await?;
    }
    stage.update(|_, cx| base.apply(cx))?;
    let ids = made.instances.iter().map(|info| info.instance.id());
    let ids: Vec<_> = ids.map(str::to_string).collect();
    on_host(stage, |host| async move {
        for id in ids {
            host.launcher().erase(&id).await?;
        }
        Ok(())
    })
    .await?;
    stage.update(|_, cx| Instances::changed(cx))
}

/// The list with its menus and dialogs.
async fn list(stage: &Stage, camera: &Camera, made: &InstanceInfos, suffix: &str) -> Result<()> {
    let picture = |name| format!("play{name}{suffix}.png");
    camera.take(stage, &picture("")).await?;
    let width = stage.update(|window, _| window.viewport_size().width)?;
    let new = point(width - NEW.x, NEW.y);
    stage.press(new, 1)?;
    stage.draw()?;
    camera.take(stage, &picture("-new-menu")).await?;
    stage.press(new, 1)?;
    stage.press(MORE_ON_TOP, 1)?;
    stage.draw()?;
    camera.take(stage, &picture("-more-top")).await?;
    stage.press(BESIDE, 1)?;
    stage.settle_frames().await?;
    stage.wheel(-SCROLLED)?;
    stage.settle_frames().await?;
    let more = point(width - MORE.x, MORE.y - px(SCROLLED));
    stage.press(more, 1)?;
    stage.draw()?;
    camera.take(stage, &picture("-more")).await?;
    stage.press(BESIDE, 1)?;
    for (pack, name) in [(ALPHA_PACK, "-where-applied"), (BETA_PACK, "-where")] {
        stage.modpacks(|page, _, cx| page.preview_prism_menu(Some(pack), cx))?;
        stage.draw()?;
        camera.take(stage, &picture(name)).await?;
    }
    stage.modpacks(|page, _, cx| page.preview_prism_menu(None, cx))?;
    stage.settle_frames().await?;
    stage.wheel(SCROLLED)?;
    for (search, name) in [("co", "-found"), ("nothing like it", "-no-match")] {
        stage.modpacks(|page, window, cx| page.preview_search(search, window, cx))?;
        camera.take(stage, &picture(name)).await?;
    }
    stage.modpacks(|page, window, cx| page.preview_search("", window, cx))?;
    stage.modpacks(|page, window, cx| page.preview_change(BETA_PACK, window, cx))?;
    camera.take(stage, &picture("-change")).await?;
    stage.close_dialogs().await?;
    stage.modpacks(|page, window, cx| page.preview_delete_pack(ALPHA_PACK, window, cx))?;
    camera.take(stage, &picture("-delete-pack")).await?;
    stage.close_dialogs().await?;
    let worlds = &made.instances[0];
    stage.modpacks(|page, window, cx| page.preview_delete(worlds, Some(ALPHA_PACK), window, cx))?;
    camera.take(stage, &picture("-delete-worlds")).await?;
    stage.close_dialogs().await
}

/// A game that waits for the backups of its worlds, in the list and on a page
/// of its own.
async fn backup(stage: &Stage, camera: &Camera, made: &InstanceInfos, suffix: &str) -> Result<()> {
    show_step(stage, made, Step::Backup)?;
    stage.modpacks(|page, _, cx| page.back(cx))?;
    camera
        .take(stage, &format!("play-backup{suffix}.png"))
        .await?;
    let second = made.instances[1].instance.id().to_string();
    stage.modpacks(|page, window, cx| page.open_instance(second, Tab::Worlds, window, cx))?;
    camera
        .take(stage, &format!("play-backup-entry{suffix}.png"))
        .await?;
    stage.modpacks(|page, _, cx| page.back(cx))?;
    show_states(stage, made)
}

/// Everything the page has, in a light theme, in one with edges of its own and
/// in Ukrainian, in the smallest window.
async fn looks(stage: &Stage, camera: &Camera, made: &InstanceInfos) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let ukrainian = Prefs {
        locale: Locale::named("uk"),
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
        stage.modpacks(|page, _, cx| page.back(cx))?;
        show_states(stage, made)?;
        camera.take(stage, &format!("play-{name}.png")).await?;
        backup(stage, camera, made, &format!("-{name}")).await?;
        stage.modpacks(|page, window, cx| page.preview_minecraft_dialog(window, cx))?;
        stage.timer(NETWORK_SETTLE).await;
        camera
            .take(stage, &format!("play-minecraft-{name}.png"))
            .await?;
        stage.close_dialogs().await?;
        entries(stage, camera, made, &format!("-{name}")).await?;
        details(stage, camera, made, &format!("-{name}")).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)
}

/// The pages of entries: a modpack with each of its tabs, and a Minecraft
/// without mods.
async fn entries(stage: &Stage, camera: &Camera, made: &InstanceInfos, suffix: &str) -> Result<()> {
    let id = |place: usize| made.instances[place].instance.id().to_string();
    let open = |id: String, tab| {
        stage.modpacks(move |page, window, cx| page.open_instance(id, tab, window, cx))
    };
    for (tab, name) in TABS {
        open(id(0), tab)?;
        if tab == Tab::GameSettings {
            stage.timer(NETWORK_SETTLE).await;
        }
        if tab == Tab::Log {
            print_log(stage, &id(0))?;
        }
        let picture = |part| format!("entry-{name}{suffix}{part}.png");
        camera.take(stage, &picture("")).await?;
        if tab == Tab::GameSettings {
            let small = stage.update(|window, _| window.viewport_size())?;
            stage.modpacks(|page, _, cx| page.toggle_launch_options(cx))?;
            stage.resize(size(small.width, px(3200.)))?;
            camera.take(stage, &picture("-all")).await?;
            stage.modpacks(|page, _, cx| page.toggle_launch_options(cx))?;
            stage.resize(small)?;
        }
    }
    let go = |place| {
        stage.update(|_, cx| {
            let instances = Instances::global(cx);
            instances.update(cx, |instances, cx| {
                instances.choose_place(ALPHA_PACK, place, cx)
            })
        })
    };
    go(Place::Minecraft)?;
    open(id(0), Tab::Mods)?;
    let picture = format!("entry-applied{suffix}.png");
    camera.take(stage, &picture).await?;
    go(Place::Quadrant)?;
    open(id(3), Tab::Worlds)?;
    let picture = format!("entry-own{suffix}.png");
    camera.take(stage, &picture).await?;
    // The first one, had its modpack moved on.
    let mut moved = made.clone();
    moved.instances[0].made_for = Some(PackGame {
        minecraft_version: "1.20.1".into(),
        loader: Some(ModLoader::Fabric),
    });
    preview(stage, moved)?;
    open(id(0), Tab::Mods)?;
    let picture = |part| format!("entry-moved{suffix}{part}.png");
    camera.take(stage, &picture("")).await?;
    stage.wheel(-SCROLLED)?;
    camera.take(stage, &picture("-scrolled")).await?;
    show_states(stage, made)?;
    stage.modpacks(|page, _, cx| page.back(cx))?;
    stage.settle_frames().await
}

/// The dialogs about an instance, and the settings.
async fn details(stage: &Stage, camera: &Camera, made: &InstanceInfos, suffix: &str) -> Result<()> {
    let first = &made.instances[0];
    stage.modpacks(|page, window, cx| page.preview_delete(first, None, window, cx))?;
    camera
        .take(stage, &format!("instance-delete{suffix}.png"))
        .await?;
    stage.close_dialogs().await?;
    stage.modpacks(|page, window, cx| page.preview_export(first, window, cx))?;
    stage.timer(Duration::from_secs(1)).await;
    camera
        .take(stage, &format!("instance-export{suffix}.png"))
        .await?;
    stage.close_dialogs().await?;
    let other = made.instances[3].instance.id().to_string();
    stage.update(|window, cx| {
        play::no_player(
            &MinecraftError::NotConnected.into(),
            play::Game::of_instance(other),
            Default::default(),
            window,
            cx,
        )
    })?;
    camera
        .take(stage, &format!("instance-play{suffix}.png"))
        .await?;
    stage.close_dialogs().await?;
    stage.settings(|page, _, cx| page.preview_launcher_defaults(cx))?;
    let small = stage.update(|window, _| window.viewport_size())?;
    stage.resize(size(small.width, px(4400.)))?;
    camera
        .take(stage, &format!("settings-launcher{suffix}.png"))
        .await?;
    stage.resize(small)?;
    stage.settings(|page, _, cx| page.preview_launcher_defaults(cx))?;
    games_import(stage, camera, suffix).await?;
    stage.show(Route::Modpacks)
}

/// The list of Prism Launcher's instances in the settings, and its import.
async fn games_import(stage: &Stage, camera: &Camera, suffix: &str) -> Result<()> {
    stage.show(Route::Settings)?;
    let import = |change: fn(&mut GamesImport, &mut Context<GamesImport>)| {
        stage.settings(move |page, _, cx| page.games_import_view().update(cx, change))
    };
    import(GamesImport::toggle)?;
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

pub async fn make(host: &QuadrantHost) -> Result<InstanceInfos> {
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
    super::entry_tabs::fill(&launcher.game_folder(&id)?)?;
    launcher.edit(&id, |instance| {
        instance.options = InstanceOptions {
            java: Some(JavaChoice::Managed {
                vendor: JavaVendor::Temurin,
                major: 21,
                version: None,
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
    launcher.apply_modpack(&id, ALPHA_PACK, false).await?;
    launcher.bind_modpack(ALPHA_PACK, Some(&id))?;
    launcher.list()
}

/// The instances with something to show on every card.
pub fn show_states(stage: &Stage, made: &InstanceInfos) -> Result<()> {
    show_step(stage, made, Step::Assets)
}

fn running() -> RunningGame {
    RunningGame {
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
    }
}

/// Makes an instance of its own and returns its id.
pub async fn make_one(stage: &Stage) -> Result<String> {
    let made = on_host(stage, |host| async move {
        let isles = NewInstance {
            name: "Isles".into(),
            minecraft_version: "26.1".into(),
            loader: None,
            options: InstanceOptions::default(),
        };
        Ok(host.launcher().create(isles)?.id().to_string())
    });
    let id = made.await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    stage.timer(Duration::from_secs(1)).await;
    Ok(id)
}

/// Shows the game of the instance with this id as running.
pub async fn run(stage: &Stage, id: String) -> Result<()> {
    let infos = on_host(stage, |host| async move {
        let mut infos = host.launcher().list()?;
        infos.instances.retain(|info| info.instance.id() == id);
        Ok(infos)
    });
    let mut infos = infos.await?;
    for info in &mut infos.instances {
        info.state = InstanceState::Running { game: running() };
    }
    preview(stage, infos)
}

/// [`show_states`] with the second one at this step of its start.
fn show_step(stage: &Stage, made: &InstanceInfos, step: Step) -> Result<()> {
    let states = [
        InstanceState::Idle,
        InstanceState::Installing {
            progress: Some(InstallProgress {
                step,
                transfer: Transfer {
                    files_done: 1800,
                    files: 4100,
                    bytes_done: 190_000_000,
                    bytes: 412_000_000,
                },
            }),
        },
        InstanceState::Running { game: running() },
    ];
    let mut infos = made.clone();
    infos.instances[1].modpack = Some(BETA_PACK.to_string());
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
