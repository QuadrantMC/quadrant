//! The menu of the arrow beside Play, with made-up accounts, worlds and servers.

use anyhow::Result;
use gpui::{px, size};
use quadrant_core::{launcher::destinations::Destination, models::QuickPlay};
use quadrant_host::launcher::{InstanceInfos, Profiler};
use uuid::Uuid;

use super::{
    Camera, Stage, WINDOW,
    play::{SMALLEST, make, on_host, show_states},
    samples::ALPHA_PACK,
    settings::apply,
};
use crate::{
    color_theme,
    i18n::{Locale, t},
    instances::{Instances, Players},
    prefs::Prefs,
    route::Route,
    snackbar::{self, Action, SnackbarKind},
};

const ACCOUNTS: [(&str, bool); 3] = [
    ("Alex", true),
    ("AlexBuilds", true),
    ("a_very_long_name", false),
];

pub async fn menus(stage: &Stage, camera: &Camera) -> Result<()> {
    let made = on_host(stage, |host| async move { make(&host).await }).await?;
    stage.show(Route::Modpacks)?;
    let shot = shots(stage, camera, &made).await;
    let ids = made.instances.iter().map(|info| info.instance.id());
    let ids: Vec<_> = ids.map(str::to_string).collect();
    on_host(stage, |host| async move {
        for id in ids {
            host.launcher().erase(&id).await?;
        }
        Ok(())
    })
    .await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    shot
}

async fn shots(stage: &Stage, camera: &Camera, made: &InstanceInfos) -> Result<()> {
    play_as(stage, &ACCOUNTS)?;
    show_states(stage, made)?;
    let of_pack = |name: &'static str| async move {
        open(stage, Some(ALPHA_PACK), "", places())?;
        camera.take(stage, &format!("start{name}.png")).await?;
        close(stage)
    };
    of_pack("").await?;

    let running = made.instances[2].instance.id();
    stage.update(|_, cx| {
        Instances::global(cx).update(cx, |instances, cx| {
            instances.preview_profilers(&Profiler::ALL);
            cx.notify();
        })
    })?;
    stage.resize_height(960.)?;
    open(stage, None, running, Vec::new())?;
    camera.take(stage, "start-running.png").await?;
    close(stage)?;
    play_as(stage, &[("Alex", true)])?;
    open(stage, Some(ALPHA_PACK), "", Vec::new())?;
    camera.take(stage, "start-places.png").await?;
    close(stage)?;
    play_as(stage, &[("Alex", false)])?;
    let own = made.instances[3].instance.id();
    open(stage, None, own, places())?;
    camera.take(stage, "start-one-account.png").await?;
    close(stage)?;

    play_as(stage, &ACCOUNTS)?;
    let mut always = made.clone();
    always.instances[3].instance.account = Some(Uuid::from_u128(1));
    show_states(stage, &always)?;
    open(stage, None, own, places())?;
    camera.take(stage, "start-always.png").await?;
    close(stage)?;
    show_states(stage, made)?;
    stage.resize(SMALLEST)?;
    of_pack("-small").await?;
    stage.resize(size(px(800.), px(600.)))?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let looks = color_theme::built_in().iter();
    let looks = looks.filter_map(|theme| {
        let name = match theme.id.as_str() {
            "light" => "-light",
            "launcher" => "-launcher",
            _ => return None,
        };
        let prefs = Prefs {
            color_theme: theme.id.clone(),
            ..base.clone()
        };
        Some((name, prefs))
    });
    let mut looks: Vec<_> = looks.collect();
    for (name, locale) in [("-uk", Locale::named("uk")), ("-tr", Locale::named("tr"))] {
        let prefs = Prefs {
            locale,
            ..base.clone()
        };
        looks.push((name, prefs));
    }
    looks.push((
        "-streamer",
        Prefs {
            streamer_mode: true,
            ..base.clone()
        },
    ));
    for (name, prefs) in looks {
        apply(stage, prefs)?;
        show_states(stage, made)?;
        of_pack(name).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)?;
    stage.update(|_, cx| {
        let actions = vec![
            Action::new("seeMods", |_, _| {}),
            Action::new("undo", |_, _| {}),
        ];
        let text = t("downloadSuccess");
        snackbar::offer(cx, SnackbarKind::Success, text, actions);
    })?;
    camera.take(stage, "start-quick-install.png").await
}

fn places() -> Vec<Destination> {
    let world = |name: &str| Destination {
        name: name.into(),
        to: QuickPlay::World {
            folder: name.into(),
        },
    };
    let server = |name: &str| Destination {
        name: name.into(),
        to: QuickPlay::Server {
            address: "play.example.org".into(),
        },
    };
    vec![
        world("Hilltop"),
        world("The world we play in every Sunday since last spring"),
        server("Friends"),
        server("Parkour"),
    ]
}

fn play_as(stage: &Stage, accounts: &[(&str, bool)]) -> Result<()> {
    stage
        .update(|_, cx| Players::global(cx).update(cx, |players, cx| players.preview(accounts, cx)))
}

fn open(
    stage: &Stage,
    pack: Option<&str>,
    instance: &str,
    destinations: Vec<Destination>,
) -> Result<()> {
    stage.modpacks(|page, _, cx| page.preview_start_menu(pack, instance, destinations, cx))
}

fn close(stage: &Stage) -> Result<()> {
    stage.modpacks(|page, _, cx| page.preview_prism_menu(None, cx))
}
