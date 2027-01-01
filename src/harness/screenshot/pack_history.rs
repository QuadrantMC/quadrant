//! What was changed in a modpack, and going back from there. The points are made
//! by real changes; only when they were, and what one of them says it was, is
//! made up, since an update would download.

use std::path::Path;

use anyhow::{Context as _, Result};
use chrono::{TimeDelta, Utc};
use quadrant_core::{
    models::{InstalledMod, ModLoader, ModSource},
    modpacks::items::PackItem,
};
use quadrant_host::QuadrantHost;
use serde_json::{Value, json};

use super::{Camera, SETTLE, SMALLEST, Stage, WINDOW, mods_tab::in_page, settings::apply};
use crate::{
    backend::Backend, i18n::Locale, local_packs::LocalPacks, pages::pack_history, prefs::Prefs,
};

const PACK: &str = "Evenings";

fn entry(name: &str, version: &str) -> InstalledMod {
    let id = name.to_lowercase().replace(' ', "-");
    let file = format!("{id}-fabric-{version}.jar");
    InstalledMod {
        name: name.into(),
        version: version.into(),
        ..InstalledMod::minimal(
            id.clone(),
            ModSource::Modrinth,
            format!("https://cdn.modrinth.com/data/{id}/versions/{version}/{file}"),
        )
    }
}

fn file(entry: &InstalledMod) -> &str {
    entry.download_url.rsplit('/').next().unwrap_or_default()
}

fn change(path: &Path, change: impl FnOnce(&mut Value)) -> Result<()> {
    let mut value = serde_json::from_slice(&std::fs::read(path)?)?;
    change(&mut value);
    Ok(std::fs::write(path, value.to_string())?)
}

async fn make(host: QuadrantHost) -> Result<()> {
    host.create_modpack(PACK.into(), "1.21.1".into(), ModLoader::Fabric)
        .await?;
    let folder = host.get_modpacks_folder()?.join(PACK);
    let old = ["Sodium", "Iris", "Lithium", "Mod Menu"].map(|name| entry(name, "1.4.0"));
    let others = [
        "Entity Culling",
        "FerriteCore",
        "Simple Voice Chat",
        "Zoomify",
        "Dynamic FPS",
    ];
    let others = others.map(|name| entry(name, "2.0.1"));
    let manifest = folder.join("modConfigV2.json");
    change(&manifest, |manifest| {
        manifest["mods"] = json!([&old[..], &others[..]].concat());
    })?;
    for entry in old.iter().chain(&others) {
        std::fs::write(folder.join(file(entry)), file(entry))?;
    }
    let items = |mods: &[InstalledMod]| mods.iter().map(PackItem::of).collect::<Vec<_>>();
    host.delete_mods(PACK, items(&others)).await?;
    host.switch_mods(PACK, items(&old[3..]), false).await?;
    // So long ago that turning it on is a change of its own.
    change(&folder.join(".quadrantHistory/2.json"), |record| {
        record["made"] = json!(Utc::now() - TimeDelta::hours(1));
    })?;
    host.switch_mods(PACK, items(&old[3..]), true).await?;
    let new = ["Sodium", "Iris", "Lithium"].map(|name| entry(name, "1.5.2"));
    for (old, new) in old.iter().zip(&new) {
        std::fs::remove_file(folder.join(file(old)))?;
        std::fs::write(folder.join(file(new)), file(new))?;
    }
    // It was only turned on for the point.
    let menu = folder.join(file(&old[3]));
    std::fs::rename(&menu, menu.with_added_extension("disabled"))?;
    change(&manifest, |manifest| {
        manifest["mods"] = json!([&new[..], &old[3..]].concat());
    })?;
    host.update_modpack(PACK.into(), None, Some("1.21.4".into()), None)
        .await?;
    for (point, reason, hours) in [
        (1, "deleted", 24 * 9),
        (2, "turnedOff", 30),
        (3, "updated", 29),
        (4, "edited", 1),
    ] {
        let path = folder.join(format!(".quadrantHistory/{point}.json"));
        change(&path, |record| {
            record["reason"] = reason.into();
            record["made"] = json!(Utc::now() - TimeDelta::hours(hours));
        })?;
    }
    Ok(())
}

pub async fn dialogs(stage: &Stage, camera: &Camera) -> Result<()> {
    let task = stage.update(|_, cx| Backend::global(cx).run(cx, make))?;
    task.await?;
    stage.update(|_, cx| LocalPacks::changed(cx))?;
    stage.timer(SETTLE).await;
    in_page(stage, PACK, async |_| {
        camera.take(stage, "history/page.png").await
    })
    .await?;
    let task = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move { host.modpack_history(PACK).await })
    })?;
    let changes = task.await?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let ukrainian = Prefs {
        locale: Locale::named("uk"),
        ..base.clone()
    };
    for (suffix, size, prefs) in [("", WINDOW, base.clone()), ("-uk", SMALLEST, ukrainian)] {
        stage.resize(size)?;
        apply(stage, prefs)?;
        stage.update(|window, cx| pack_history::open(PACK.into(), window, cx))?;
        camera
            .take(stage, &format!("history/list{suffix}.png"))
            .await?;
        let change = changes.iter().find(|change| change.point == 1);
        let change = change.context("the first change is gone")?;
        stage.update(|window, cx| pack_history::preview_question(PACK, change, window, cx))?;
        camera
            .take(stage, &format!("history/go-back{suffix}.png"))
            .await?;
        stage.close_dialogs().await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)
}
