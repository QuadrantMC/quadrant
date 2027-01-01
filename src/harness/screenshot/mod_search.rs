//! A search for a broken mod, from what it says at first to what it finds, over
//! rounds that nobody plays.

use std::time::Duration;

use anyhow::{Context as _, Result, bail};
use gpui::{px, size};
use quadrant_core::{
    launcher::broken_mod::{Answer, Verdict},
    models::{InstallProgress, Step, Transfer},
    on_off::switch_file,
};
use quadrant_host::{
    QuadrantHost,
    launcher::{InstanceState, SearchInfo},
};

use super::{Camera, SETTLE, Stage, WINDOW, play::on_host, settings::apply};
use crate::{
    color_theme,
    i18n::Locale,
    instances::Instances,
    local_packs::LocalPacks,
    mod_search::{self, samples},
    pages::entry_tabs::samples::{Level, make_world},
    prefs::Prefs,
    route::Route,
};

const PACK: &str = "Winter Pack";
const CULPRIT: &str = "looks";
const MODS: [(&str, &str, &str); 12] = [
    ("balm", "Balm", "minecraft"),
    ("waystones", "Waystones", "balm"),
    ("iris", "Iris Shaders", "minecraft"),
    (CULPRIT, "Better Looks", "iris"),
    ("more-looks", "Better Looks: Winter Textures", "looks"),
    ("lithium", "Lithium", "minecraft"),
    ("ferritecore", "FerriteCore", "minecraft"),
    ("jade", "Jade", "minecraft"),
    ("emi", "EMI", "minecraft"),
    ("appleskin", "AppleSkin", "minecraft"),
    ("zoomify", "Zoomify", "minecraft"),
    ("snow", "Snow! Real Magic!", "minecraft"),
];
const ERROR: &str = "java.lang.IllegalStateException: Failed to compile shader composite1: \
    0:12: 'shadowtex0' : undeclared identifier";

pub async fn dialog(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let id = on_host(stage, make).await?;
    stage.update(|_, cx| {
        LocalPacks::global(cx).update(cx, |packs, cx| packs.refresh(cx));
        Instances::changed(cx);
    })?;
    stage.show(Route::Modpacks)?;
    stage.timer(SETTLE).await;
    let shot = shots(stage, camera, &id, base.clone()).await;
    stage.resize(WINDOW)?;
    apply(stage, base)?;
    stage.close_dialogs().await?;
    on_host(stage, move |host| async move {
        host.launcher().erase(&id).await?;
        host.delete_modpack(PACK.to_string()).await?;
        Ok(())
    })
    .await?;
    stage.update(|_, cx| {
        LocalPacks::global(cx).update(cx, |packs, cx| packs.refresh(cx));
        Instances::changed(cx);
    })?;
    shot
}

async fn make(host: QuadrantHost) -> Result<String> {
    let game = host.get_minecraft_folder()?;
    let pack = game.join("modpacks").join(PACK);
    samples::make_pack(&pack, &MODS)?;
    std::fs::create_dir_all(pack.join("1.21.1"))?;
    std::fs::write(pack.join("1.21.1/old-library.jar"), "jar")?;
    let launcher = host.launcher();
    let id = launcher.new_for_modpack(PACK)?.id().to_string();
    launcher.bind_modpack(PACK, Some(&id))?;
    let game = launcher.game_folder(&id)?;
    for (folder, name) in [
        ("home", "Hilltop"),
        (
            "sunday",
            "The world we play in every Sunday since last spring",
        ),
    ] {
        let level = Level {
            name,
            mode: 0,
            difficulty: 2,
            hardcore: false,
            played: chrono::Utc::now(),
            version: "1.21.1",
        };
        make_world(&game, folder, &level)?;
    }
    Ok(id)
}

async fn shots(stage: &Stage, camera: &Camera, id: &str, base: Prefs) -> Result<()> {
    states(stage, camera, id, "").await?;
    let themes = color_theme::built_in().iter();
    let themes = themes.filter(|theme| ["light", "launcher"].contains(&theme.id.as_str()));
    let themes = themes.map(|theme| {
        let prefs = Prefs {
            color_theme: theme.id.clone(),
            ..base.clone()
        };
        (theme.id.as_str(), prefs)
    });
    let languages =
        [("uk", Locale::named("uk")), ("tr", Locale::named("tr"))].map(|(name, locale)| {
            let prefs = Prefs {
                locale,
                ..base.clone()
            };
            (name, prefs)
        });
    stage.resize(size(px(800.), px(600.)))?;
    for (name, prefs) in themes.chain(languages) {
        apply(stage, prefs)?;
        states(stage, camera, id, &format!("-{name}")).await?;
    }
    Ok(())
}

/// The dialog at each step of a search, and the list beside one.
async fn states(stage: &Stage, camera: &Camera, id: &str, suffix: &str) -> Result<()> {
    let picture = |part: &str| format!("mod-search-{part}{suffix}.png");
    open(stage, id)?;
    camera.take(stage, &picture("start")).await?;
    stage.close_dialogs().await?;
    begin(stage, id).await?;
    open(stage, id)?;
    camera.take(stage, &picture("first")).await?;

    let mut info = search(stage, id).await?;
    info.state = InstanceState::Installing {
        progress: Some(InstallProgress {
            step: Step::Assets,
            transfer: Transfer {
                files_done: 1800,
                files: 4100,
                bytes_done: 190_000_000,
                bytes: 412_000_000,
            },
        }),
    };
    let of = id.to_string();
    stage.update(|_, cx| {
        Instances::global(cx).update(cx, |it, cx| it.preview_search(&of, info, cx));
    })?;
    camera.take(stage, &picture("installing")).await?;

    round(stage, id, Some(ERROR)).await?;
    round(
        stage,
        id,
        Some("java.net.BindException: Address already in use"),
    )
    .await?;
    camera.take(stage, &picture("question")).await?;
    answer(stage, id, Answer::Gone).await?;
    camera.take(stage, &picture("some")).await?;
    stage.close_dialogs().await?;
    camera.take(stage, &picture("list")).await?;

    while let Some(has_it) = plays_culprit(&search(stage, id).await?) {
        round(stage, id, has_it.then_some(ERROR)).await?;
        if !has_it {
            answer(stage, id, Answer::Gone).await?;
        }
    }
    open(stage, id)?;
    camera.take(stage, &picture("found")).await?;
    stage.close_dialogs().await?;
    end(stage, id).await?;

    // Nobody can tell which one it is.
    begin(stage, id).await?;
    for said in [Answer::StillThere, Answer::Gone] {
        round(stage, id, None).await?;
        answer(stage, id, said).await?;
    }
    while plays_culprit(&search(stage, id).await?).is_some() {
        round(stage, id, None).await?;
        answer(stage, id, Answer::Unclear).await?;
    }
    open(stage, id)?;
    camera.take(stage, &picture("one-of")).await?;
    switch_first(stage, id, false).await?;
    camera.take(stage, &picture("one-off")).await?;
    switch_first(stage, id, true).await?;
    stage.close_dialogs().await?;
    end(stage, id).await
}

/// Whether the culprit is on in the next round, if there is one.
fn plays_culprit(info: &SearchInfo) -> Option<bool> {
    let search = info.search.rounds.search();
    let round = search.round()?;
    let file = format!("{CULPRIT}.jar");
    let on = round.on.iter().map(|place| &search.suspects()[*place]);
    Some(on.into_iter().any(|it| it.file == file))
}

/// Turns the first of the mods that it can be on or off, as the page of the
/// modpack does.
async fn switch_first(stage: &Stage, id: &str, on: bool) -> Result<()> {
    let info = search(stage, id).await?;
    let search = info.search.rounds.search();
    let Some(Verdict::OneOf { mods, .. }) = search.verdict() else {
        bail!("it is clear which mod it is");
    };
    let file = search.suspects()[mods[0]].file.clone();
    let id = id.to_string();
    on_host(stage, move |host| async move {
        let mods = host.launcher().game_folder(&id)?.join("mods");
        switch_file(&mods, &file, on)?;
        Ok(())
    })
    .await?;
    changed(stage).await
}

fn open(stage: &Stage, id: &str) -> Result<()> {
    let id = id.to_string();
    stage.update(|window, cx| mod_search::open(id, window, cx))
}

async fn search(stage: &Stage, id: &str) -> Result<SearchInfo> {
    let id = id.to_string();
    let search = on_host(stage, |host| async move { host.launcher().search_of(&id) });
    search.await?.context("there is no search")
}

async fn begin(stage: &Stage, id: &str) -> Result<()> {
    let id = id.to_string();
    on_host(stage, |host| async move {
        host.launcher().start_search(&id, None).await
    })
    .await?;
    changed(stage).await
}

/// Ends the round that is next, with this crash.
async fn round(stage: &Stage, id: &str, crash: Option<&'static str>) -> Result<()> {
    let info = search(stage, id).await?;
    on_host(stage, move |host| async move {
        samples::end_round(&host, &info, crash)
    })
    .await?;
    changed(stage).await
}

async fn answer(stage: &Stage, id: &str, answer: Answer) -> Result<()> {
    let id = id.to_string();
    on_host(stage, move |host| async move {
        host.launcher().answer_round(&id, answer).await
    })
    .await?;
    changed(stage).await
}

async fn end(stage: &Stage, id: &str) -> Result<()> {
    let id = id.to_string();
    on_host(stage, |host| async move {
        host.launcher().end_search(&id).await
    })
    .await?;
    changed(stage).await
}

/// Has the app read what the host has now, before a dialog goes by it.
async fn changed(stage: &Stage) -> Result<()> {
    stage.update(|_, cx| Instances::changed(cx))?;
    stage.timer(Duration::from_secs(1)).await;
    Ok(())
}
