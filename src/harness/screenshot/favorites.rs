//! The favorites. What they are comes from the live Modrinth API. Nothing here
//! installs.

use anyhow::Result;
use quadrant_core::{
    models::{InstalledMod, ModSource, ModType},
    providers::Project,
};

use super::{
    Camera, NETWORK_SETTLE, SMALLEST, Stage, WINDOW, mods_tab::looks, samples::ALPHA_PACK,
    settings::apply,
};
use crate::{favorites::FavoriteStore, prefs::Prefs, route::Route};

/// Continuity, Mod Menu, Fabric API, Xaero's Minimap, a resource pack, a shader
/// and a modpack.
const FAVORITES: [(&str, ModType); 7] = [
    ("1IjD5062", ModType::Mod),
    ("mOgUt4GM", ModType::Mod),
    ("P7dR8mSH", ModType::Mod),
    ("1bokaNcj", ModType::Mod),
    ("50dA9Sha", ModType::ResourcePack),
    ("HVnmMxH1", ModType::ShaderPack),
    ("1KVo5zza", ModType::Modpack),
];

fn toggle(stage: &Stage) -> Result<()> {
    stage.update(|_, cx| {
        for (id, mod_type) in FAVORITES {
            let entry = InstalledMod {
                mod_type: mod_type.into(),
                ..InstalledMod::minimal(id.into(), ModSource::Modrinth, String::new())
            };
            FavoriteStore::toggle(&[Project::from(&entry).into()], cx);
        }
    })
}

pub async fn pages(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::Search)?;
    stage.settle_search().await?;
    camera.take(stage, "favorites/search.png").await?;
    stage.search(|page, _, cx| page.show_favorites(true, cx))?;
    stage.settle_frames().await?;
    camera.take(stage, "favorites/none.png").await?;

    toggle(stage)?;
    stage.timer(NETWORK_SETTLE).await;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    shoot(stage, camera, "").await?;
    stage.resize(SMALLEST)?;
    for (name, prefs) in looks(&base) {
        apply(stage, prefs)?;
        shoot(stage, camera, &format!("-{name}")).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)?;
    toggle(stage)?;
    stage.search(|page, _, cx| page.show_favorites(false, cx))
}

async fn shoot(stage: &Stage, camera: &Camera, suffix: &str) -> Result<()> {
    stage.search(|page, _, cx| {
        page.show_favorites(false, cx);
        page.show_favorites(true, cx);
    })?;
    stage.settle_frames().await?;
    camera
        .take(stage, &format!("favorites/list{suffix}.png"))
        .await?;
    stage.search(|page, _, cx| {
        page.favorites_into(ALPHA_PACK.into(), cx);
        page.favorites().update(cx, |view, cx| view.choose_all(cx));
    })?;
    stage.settle_frames().await?;
    camera
        .take(stage, &format!("favorites/choosing{suffix}.png"))
        .await?;
    let form = stage.search(|page, window, cx| {
        let view = page.favorites();
        view.update(cx, |view, cx| view.add_chosen(window, cx))
    })?;
    stage.timer(NETWORK_SETTLE).await;
    camera
        .take(stage, &format!("favorites/add{suffix}.png"))
        .await?;
    if let Some(form) = form {
        stage.update(|_, cx| form.update(cx, |form, cx| form.preview_warnings(cx)))?;
    }
    stage.settle_frames().await?;
    camera
        .take(stage, &format!("favorites/add-warnings{suffix}.png"))
        .await?;
    stage.close_dialogs().await?;
    stage.search(|page, _, cx| {
        page.back(cx);
    })
}
