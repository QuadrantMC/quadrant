//! The dialogs that take a modpack to another version and compare it with
//! another one. What is found is made up; no copy is made and nothing is added.

use anyhow::{Context as _, Result};
use gpui::{px, size};
use quadrant_core::{
    compare::{Compared, Comparison},
    install::moving::MoveTarget,
    models::ModLoader,
};

use super::{Camera, NETWORK_SETTLE, Stage, WINDOW, samples::ALPHA_PACK, settings::apply};
use crate::{
    color_theme,
    i18n::Locale,
    local_packs::LocalPacks,
    pages::{compare, moving, pack_diff::samples},
    prefs::Prefs,
};

pub async fn dialogs(stage: &Stage, camera: &Camera) -> Result<()> {
    pictures(stage, camera, "").await?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let in_theme = |id: &str| {
        let mut themes = color_theme::built_in().iter();
        let theme = themes.find(|it| it.id.as_str() == id);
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
        pictures(stage, camera, name).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)
}

async fn pictures(stage: &Stage, camera: &Camera, look: &str) -> Result<()> {
    let name = |picture: &str| format!("moves/{picture}{look}.png");
    let pack = stage.update(|_, cx| {
        let packs = LocalPacks::global(cx);
        packs.read(cx).named(ALPHA_PACK).cloned()
    })?;
    let pack = pack.context("the sample modpack is gone")?;

    stage.update(|window, cx| moving::preview::edit_other(&pack, window, cx))?;
    camera.take(stage, &name("edit")).await?;
    stage.close_dialogs().await?;

    stage.update(|window, cx| moving::open(pack.clone(), None, window, cx))?;
    camera.take(stage, &name("move-asks")).await?;
    stage.close_dialogs().await?;
    let target = MoveTarget {
        minecraft: "1.21.4".to_string(),
        loader: ModLoader::Fabric,
    };
    let form = stage.update(|window, cx| moving::open(pack.clone(), Some(target), window, cx))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &name("move-found")).await?;
    stage.update(|_, cx| form.update(cx, |form, cx| form.preview_lines(cx)))?;
    camera.take(stage, &name("move")).await?;
    stage.update(|_, cx| form.update(cx, |form, cx| form.preview_notes(cx)))?;
    camera.take(stage, &name("move-notes")).await?;
    stage.update(|_, cx| form.update(cx, |form, cx| form.preview_lines(cx)))?;
    stage.update(|_, cx| form.update(cx, |form, cx| form.preview_making(cx)))?;
    camera.take(stage, &name("move-runs")).await?;
    stage.close_dialogs().await?;

    let form = stage.update(|window, cx| compare::open(ALPHA_PACK.into(), &[], window, cx))?;
    camera.take(stage, &name("compare-asks")).await?;
    let about = |name: &str, version: &str, mod_loader| Compared {
        name: name.to_string(),
        version: version.to_string(),
        mod_loader,
    };
    let compared = Comparison {
        from: about(ALPHA_PACK, "1.20.1", ModLoader::Fabric),
        to: about(
            "Better Minecraft with friends",
            "1.21.1",
            ModLoader::NeoForge,
        ),
        diff: samples::diff(),
        unlisted: 2,
    };
    stage.update(|_, cx| form.update(cx, |form, cx| form.show(compared, cx)))?;
    camera.take(stage, &name("compare")).await?;
    stage.close_dialogs().await
}
