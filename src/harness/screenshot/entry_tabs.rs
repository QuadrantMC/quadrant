//! Worlds and Screenshots, which stand in a frame like the page of a game. What
//! they show is made in the sandbox. The data packs are Modrinth's real ones,
//! and no server is asked.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use chrono::{TimeDelta, Utc};
use gpui::{
    AnyView, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _,
    Pixels, Point, Render, SharedString, Size, Styled as _, Window, div, point, px, rems, size,
};
use gpui_component::{Root, h_flex, v_flex};
use quadrant_core::{
    install::ProjectRef,
    launcher::{
        instance::NewInstance,
        options::InstanceOptions,
        servers::ping::ServerStatus,
        worlds::backups::{self, Backup},
    },
    providers::Provider,
};
use quadrant_host::{
    QuadrantHost,
    launcher::{GiveUp, Launcher},
};

use super::{Camera, NETWORK_SETTLE, Stage, WINDOW, settings::apply};
use crate::{
    app::QuadrantApp,
    backend::Backend,
    color_theme,
    i18n::{Locale, t},
    instances::Instances,
    pages::entry_tabs::{
        Screenshots, Worlds,
        samples::{Level, draw, make_world, take},
    },
    prefs::Prefs,
    snackbar, theme, widgets,
};

const SMALLEST: Size<Pixels> = size(px(800.), px(600.));

/// The first release of Terralith for 1.21.1 that has a newer one.
const TERRALITH: (&str, &str) = ("terralith", "PcYlKx8w");
const VEINMINER: (&str, &str) = ("veinminer", "8cEJouzY");

/// The page of a game around one of its tabs.
struct Frame {
    name: SharedString,
    open: &'static str,
    tab: AnyView,
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let chip = |label: &'static str| {
            div()
                .px_4()
                .py_2()
                .rounded(theme::radius_pill())
                .font_weight(FontWeight::BOLD)
                .text_sm()
                .bg(match label == self.open {
                    true => p.primary,
                    false => p.control,
                })
                .child(t(label))
        };
        let head = h_flex()
            .p_4()
            .gap_4()
            .rounded(theme::radius_card())
            .bg(p.surface)
            .child(div().size_12().rounded(theme::radius_tile()).bg(p.control))
            .child(
                widgets::heading(self.name.clone())
                    .text_xl()
                    .font_weight(FontWeight::EXTRA_BOLD),
            );
        let tabs = ["worlds", "tabScreenshots", "tabLog"];
        h_flex()
            .size_full()
            .text_color(p.text)
            .font_family(theme::text_family())
            .child(div().w(rems(4.25)).h_full())
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pt(rems(4.))
                    .gap_3()
                    .child(
                        v_flex()
                            .px_4()
                            .gap_3()
                            .child(head)
                            .child(h_flex().gap_2().children(tabs.map(chip))),
                    )
                    .child(div().flex_1().min_h_0().child(self.tab.clone())),
            )
            .child(snackbar::view(cx))
    }
}

/// Puts `build`'s tab into the window in place of the app, runs `shoot` on it
/// and brings the app back.
async fn in_frame<V: Render>(
    stage: &Stage,
    name: &'static str,
    open: &'static str,
    build: impl FnOnce(&mut Window, &mut Context<V>) -> V,
    shoot: impl AsyncFnOnce(Entity<V>) -> Result<()>,
) -> Result<()> {
    let app = stage.update(|window, cx| crate::app::in_window(window, cx))?;
    let app: Entity<QuadrantApp> = app.context("the window has no app")?;
    let tab = stage.update(|window, cx| {
        let tab = cx.new(|cx| build(window, cx));
        let frame = cx.new(|_| Frame {
            name: name.into(),
            open,
            tab: tab.clone().into(),
        });
        window.replace_root(cx, |window, cx| Root::new(frame, window, cx));
        tab
    })?;
    let done = shoot(tab).await;
    stage.close_dialogs().await?;
    stage.update(|window, cx| {
        window.replace_root(cx, |window, cx| Root::new(app, window, cx));
    })?;
    done
}

struct Made {
    id: String,
    other: String,
    game: PathBuf,
}

/// Two games: one that has everything and one with nothing in it.
async fn make(stage: &Stage) -> Result<Made> {
    on_host(stage, |host| async move {
        // It wants a key, which a picture shouldn't.
        host.set_config_value("curseforge", false.into())?;
        let launcher = host.launcher();
        let make = |name: &str, version: &str| {
            let made = launcher.create(NewInstance {
                name: name.into(),
                minecraft_version: version.into(),
                loader: None,
                options: InstanceOptions::default(),
            })?;
            Ok::<_, anyhow::Error>(made.id().to_string())
        };
        let id = make("Alpha Pack", "1.21.1")?;
        let other = make("Skyblock with friends", "1.20.1")?;
        let game = launcher.game_folder(&id)?;
        fill(&game)?;
        for (name, address) in [
            ("Friends SMP", "play.example.net"),
            ("Minigames", "mg.example.org"),
            (
                "The server with the longest name that anybody could think of",
                "a-very-long-host-name-of-somebody.servers.example.com:25599",
            ),
        ] {
            launcher.add_server(&id, name, address).await?;
        }
        for (project, file) in [TERRALITH, VEINMINER] {
            let project = ProjectRef {
                provider: Provider::Modrinth,
                id: project.into(),
            };
            let install = launcher.install_data_pack(&id, "hilltop", &project, Some(file));
            install.await?;
        }
        launcher
            .switch_data_packs(&id, "hilltop", vec!["my-recipes.zip".into()], false)
            .await?;
        back_up(launcher, &id, &game).await?;
        Ok(Made { id, other, game })
    })
    .await
}

/// Makes backups of the first world by hand and as a start does, and of one that
/// is gone.
async fn back_up(launcher: &Launcher, id: &str, game: &Path) -> Result<()> {
    let give_up = GiveUp::default();
    backups::back_up_automatically(game, "hilltop", &|_| {}, &give_up)?;
    launcher.back_up_world(id, "hilltop").await?;
    let level = Level {
        name: "A world that is gone",
        mode: 0,
        difficulty: 3,
        hardcore: false,
        played: Utc::now(),
        version: "1.20.4",
    };
    let gone = make_world(game, "gone", &level)?;
    backups::back_up_automatically(game, "gone", &|_| {}, &give_up)?;
    std::fs::remove_dir_all(gone)?;
    Ok(())
}

/// Puts worlds, data packs and screenshots into a game's folder.
pub fn fill(game: &Path) -> Result<()> {
    let now = Utc::now();
    let level = |name, mode, days| Level {
        name,
        mode,
        difficulty: 3,
        hardcore: false,
        played: now - TimeDelta::days(days),
        version: "1.21.1",
    };
    let hilltop = make_world(game, "hilltop", &level("Hilltop", 0, 0))?;
    draw(&hilltop.join("icon.png"), (64, 64), 0)?;
    std::fs::write(hilltop.join("r.0.0.mca"), vec![0; 41 << 20])?;
    let packs = hilltop.join("datapacks");
    std::fs::create_dir_all(&packs)?;
    std::fs::write(packs.join("my-recipes.zip"), "mine")?;
    let test = make_world(game, "test", &level("Test world", 1, 19))?;
    draw(&test.join("icon.png"), (64, 64), 1)?;
    let hardcore = Level {
        hardcore: true,
        version: "1.20.4",
        ..level(
            "A world with a name that somebody made very long on purpose",
            0,
            64,
        )
    };
    make_world(game, "hardcore", &hardcore)?;
    let broken = make_world(game, "broken", &level("", 0, 0))?;
    std::fs::write(broken.join("level.dat"), "broken")?;
    let taken = [(0, 2), (0, 40), (0, 75), (0, 96), (1, 30), (19, 5), (19, 9)];
    for (seed, (days, minutes)) in taken.into_iter().enumerate() {
        let at = now - TimeDelta::days(days) - TimeDelta::minutes(minutes);
        take(game, at, seed as u32)?;
    }
    Ok(())
}

async fn on_host<T: Send + 'static, Fut>(
    stage: &Stage,
    f: impl FnOnce(QuadrantHost) -> Fut + Send + 'static,
) -> Result<T>
where
    Fut: Future<Output = Result<T>> + Send + 'static,
{
    stage.update(|_, cx| Backend::global(cx).run(cx, f))?.await
}

async fn clear(stage: &Stage, made: Made) -> Result<()> {
    on_host(stage, |host| async move {
        for id in [made.id, made.other] {
            host.launcher().erase(&id).await?;
        }
        host.set_config_value("curseforge", true.into())
    })
    .await?;
    stage.update(|_, cx| Instances::changed(cx))
}

/// The looks besides the default one, all in the smallest window.
fn looks(base: &Prefs) -> Vec<(&'static str, Prefs)> {
    let locale = |locale| Prefs {
        locale,
        ..base.clone()
    };
    let themes = color_theme::built_in().iter();
    let theme = |name: &'static str| {
        let theme = themes.clone().find(|theme| theme.id.as_str() == name);
        let prefs = theme.map(|theme| Prefs {
            color_theme: theme.id.clone(),
            ..base.clone()
        });
        prefs.map(|prefs| (name, prefs))
    };
    let mut looks: Vec<_> = ["light", "launcher"]
        .into_iter()
        .filter_map(theme)
        .collect();
    looks.push(("uk", locale(Locale::named("uk"))));
    looks.push(("tr", locale(Locale::named("tr"))));
    looks
}

fn answers() -> [(String, Option<ServerStatus>); 2] {
    let friends = ServerStatus {
        players: Some((4, 20)),
        version: Some("Paper 1.21.1".into()),
        milliseconds: 34,
        icon: None,
    };
    [
        ("play.example.net".into(), Some(friends)),
        ("mg.example.org".into(), None),
    ]
}

/// The ⋯ of the first world, inside the 20 pixels of shadow around the window.
fn first_menu(window: &mut Window, _: &mut App) -> Point<Pixels> {
    let rem = window.rem_size();
    point(
        window.viewport_size().width - px(20.) - rems(4.) * rem,
        px(20.) + rems(19.) * rem,
    )
}

pub async fn worlds(stage: &Stage, camera: &Camera) -> Result<()> {
    let made = make(stage).await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    let (id, other) = (made.id.clone(), made.other.clone());
    let build = {
        let id = id.clone();
        move |window: &mut Window, cx: &mut Context<Worlds>| {
            let mut tab = Worlds::new(id, window, cx);
            let long = "a-very-long-host-name-of-somebody.servers.example.com:25599";
            tab.preview_answers(answers(), cx);
            tab.preview_answers([(long.to_string(), None)], cx);
            tab
        }
    };
    in_frame(stage, "Alpha Pack", "worlds", build, async |tab| {
        let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
        worlds_in(stage, camera, &tab, &other, "").await?;
        stage.resize(SMALLEST)?;
        for (name, prefs) in looks(&base) {
            apply(stage, prefs)?;
            worlds_in(stage, camera, &tab, &other, &format!("-{name}")).await?;
        }
        stage.resize(WINDOW)?;
        apply(stage, base)
    })
    .await?;
    let build = |window: &mut Window, cx: &mut Context<Worlds>| Worlds::new(other, window, cx);
    let name = "Skyblock with friends";
    in_frame(stage, name, "worlds", build, async |_| {
        camera.take(stage, "worlds-empty.png").await
    })
    .await?;
    let build =
        |window: &mut Window, cx: &mut Context<Worlds>| Worlds::new("missing".into(), window, cx);
    in_frame(stage, "Alpha Pack", "worlds", build, async |_| {
        camera.take(stage, "worlds-failed.png").await
    })
    .await?;
    clear(stage, made).await
}

async fn worlds_in(
    stage: &Stage,
    camera: &Camera,
    tab: &Entity<Worlds>,
    other: &str,
    suffix: &str,
) -> Result<()> {
    let picture = |part: &str| format!("worlds{part}{suffix}.png");
    camera.take(stage, &picture("")).await?;
    let menu = stage.update(first_menu)?;
    stage.press(menu, 1)?;
    stage.draw()?;
    camera.take(stage, &picture("-menu")).await?;
    // Outside of it, which closes it.
    stage.press(point(px(40.), px(40.)), 1)?;
    stage.draw()?;
    stage.wheel(-2000.)?;
    camera.take(stage, &picture("-servers")).await?;
    stage.wheel(2000.)?;

    let update = |f: &dyn Fn(&mut Worlds, &mut Window, &mut Context<Worlds>)| {
        stage.update(|window, cx| tab.update(cx, |tab, cx| f(tab, window, cx)))
    };
    update(&|tab, window, cx| tab.preview_copy("hilltop", other.to_string(), window, cx))?;
    camera.take(stage, &picture("-copy")).await?;
    stage.close_dialogs().await?;
    update(&|tab, window, cx| tab.preview_server(window, cx))?;
    camera.take(stage, &picture("-server")).await?;
    stage.close_dialogs().await?;
    update(&|tab, window, cx| tab.preview_delete("hilltop", window, cx))?;
    camera.take(stage, &picture("-delete")).await?;
    stage.close_dialogs().await?;

    let packs = stage
        .update(|window, cx| tab.update(cx, |tab, cx| tab.preview_packs("hilltop", window, cx)))?;
    let packs = packs.context("the world is gone")?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &picture("-packs")).await?;
    stage.update(|window, cx| packs.update(cx, |packs, cx| packs.preview_find(window, cx)))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &picture("-packs-find")).await?;
    stage.close_dialogs().await?;
    backups_in(stage, camera, tab, suffix).await?;
    stage.update(|_, cx| tab.update(cx, |tab, cx| tab.back(cx)))?;
    Ok(())
}

/// The backups of one world and of all, and what is asked before one comes back.
async fn backups_in(
    stage: &Stage,
    camera: &Camera,
    tab: &Entity<Worlds>,
    suffix: &str,
) -> Result<()> {
    let picture = |part: &str| format!("worlds-backups{part}{suffix}.png");
    for (world, name) in [(Some("hilltop"), ""), (None, "-all")] {
        stage.update(|window, cx| {
            tab.update(cx, |tab, cx| tab.preview_backups(world, window, cx))
        })?;
        stage.timer(NETWORK_SETTLE).await;
        camera.take(stage, &picture(name)).await?;
    }
    let backup = Backup {
        file: "automatic/hilltop.zip".into(),
        world: "hilltop".into(),
        name: "Hilltop".into(),
        made: Utc::now(),
        is_automatic: true,
        version: None,
        size: 0,
    };
    for (in_place, name) in [(false, "-as-new"), (true, "-in-place")] {
        stage.update(|window, cx| {
            tab.update(cx, |tab, cx| {
                tab.preview_restore(&backup, in_place, window, cx)
            })
        })?;
        camera.take(stage, &picture(name)).await?;
        stage.close_dialogs().await?;
    }
    Ok(())
}

pub async fn screenshots(stage: &Stage, camera: &Camera) -> Result<()> {
    let made = make(stage).await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    let id = made.id.clone();
    let build =
        |window: &mut Window, cx: &mut Context<Screenshots>| Screenshots::new(id, window, cx);
    in_frame(stage, "Alpha Pack", "tabScreenshots", build, async |tab| {
        let shoot = async |suffix: &str| -> Result<()> {
            let picture = |part: &str| format!("screenshots{part}{suffix}.png");
            camera.take(stage, &picture("")).await?;
            stage.update(|window, cx| tab.update(cx, |tab, cx| tab.preview_open(1, window, cx)))?;
            camera.take(stage, &picture("-open")).await?;
            stage.close_dialogs().await
        };
        let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
        shoot("").await?;
        stage.resize(SMALLEST)?;
        for (name, prefs) in looks(&base) {
            apply(stage, prefs)?;
            shoot(&format!("-{name}")).await?;
        }
        stage.resize(WINDOW)?;
        apply(stage, base)?;
        // More than fit, and one that is no picture at all.
        let now = Utc::now();
        for ix in 0..120 {
            take(&made.game, now - TimeDelta::hours(ix * 3), ix as u32 % 7)?;
        }
        std::fs::write(made.game.join("screenshots/broken.png"), "broken")?;
        stage.update(|_, cx| tab.update(cx, |tab, cx| tab.revalidate(cx)))?;
        stage.timer(NETWORK_SETTLE).await;
        camera.take(stage, "screenshots-many.png").await?;
        stage.wheel(-2500.)?;
        stage.timer(NETWORK_SETTLE).await;
        camera.take(stage, "screenshots-scrolled.png").await
    })
    .await?;
    let other = made.other.clone();
    let build =
        |window: &mut Window, cx: &mut Context<Screenshots>| Screenshots::new(other, window, cx);
    let name = "Skyblock with friends";
    in_frame(stage, name, "tabScreenshots", build, async |_| {
        camera.take(stage, "screenshots-empty.png").await
    })
    .await?;
    clear(stage, made).await
}
