//! A modpack with resource packs and shaders: its mods, Search and the install
//! page that put more into it, and the page of one that is shared. The packs
//! are Modrinth's real ones, with made-up files. Nothing here installs.

use anyhow::Result;
use gpui::{px, size};
use quadrant_core::models::{InstalledMod, ModLoader, ModSource, ModType};
use quadrant_host::QuadrantHost;

use super::{
    Camera, NETWORK_SETTLE, SMALLEST, Stage, WINDOW,
    mods::open_first_result,
    mods_tab::{in_page, jar, looks},
    samples,
    settings::apply,
};
use crate::{
    backend::Backend,
    local_packs::LocalPacks,
    pages::{entry_tabs::mods::Press, search::logic::ContentType},
    prefs::Prefs,
    route::Route,
};

const PACK: &str = "Fabric with looks";
const TWEAKS: &str = "my-own-tweaks.zip";

const ENTRIES: [(ModType, &str, &str, &str); 5] = [
    (
        ModType::Mod,
        "AANobbMI",
        "89KWO2YP",
        "sodium-fabric-0.8.14+mc1.21.1.jar",
    ),
    (
        ModType::Mod,
        "YL57xq9U",
        "zsoi0dso",
        "iris-fabric-1.8.8+mc1.21.1.jar",
    ),
    (
        ModType::ResourcePack,
        "50dA9Sha",
        "EuGq94MY",
        "FreshAnimations_v1.9.1.zip",
    ),
    (
        ModType::ResourcePack,
        "w0TnApzs",
        "ruZOIEZE",
        "Faithful 32x - 1.21.1.zip",
    ),
    (
        ModType::ShaderPack,
        "Q1vvjJYV",
        "WngcIzt8",
        "BSLOriginal_v8.3.zip",
    ),
];

fn entry((mod_type, project, file_id, file): (ModType, &str, &str, &str)) -> InstalledMod {
    let file = file.replace(' ', "%20").replace('+', "%2B");
    let url = format!("https://cdn.modrinth.com/data/{project}/versions/{file_id}/{file}");
    InstalledMod {
        mod_type: mod_type.into(),
        sha512: Some("00".into()),
        ..InstalledMod::minimal(project.into(), ModSource::Modrinth, url)
    }
}

/// Makes the modpack and applies it to the Minecraft folder, which has another
/// Fresh Animations of the player's own.
async fn make(host: QuadrantHost) -> Result<()> {
    host.create_modpack(PACK.into(), "1.21.1".into(), ModLoader::Fabric)
        .await?;
    let folder = host.get_modpacks_folder()?.join(PACK);
    let game = host.content_folder("minecraft", ModType::ResourcePack)?;
    for pack in ENTRIES {
        let (mod_type, project, _, file) = pack;
        let (folder, contents) = match mod_type {
            ModType::ResourcePack => (folder.join("resourcepacks"), b"fixture".to_vec()),
            ModType::ShaderPack => (folder.join("shaderpacks"), b"fixture".to_vec()),
            _ => (folder.clone(), jar(project, project, "1.0", &[])?),
        };
        std::fs::create_dir_all(&folder)?;
        std::fs::write(folder.join(file), contents)?;
        host.register_mod(entry(pack), PACK.into()).await?;
    }
    std::fs::write(folder.join("resourcepacks").join(TWEAKS), "fixture")?;
    std::fs::create_dir_all(&game)?;
    std::fs::write(game.join("FreshAnimations_v1.9.1.zip"), "the player's")?;
    host.frontend_apply_modpack(PACK.into())
}

pub async fn pages(stage: &Stage, camera: &Camera) -> Result<()> {
    let made = stage.update(|_, cx| Backend::global(cx).run(cx, make))?;
    made.await?;
    stage.update(|_, cx| LocalPacks::changed(cx))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "pack-content/modpacks.png").await?;

    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    in_page(stage, PACK, async |tab| {
        let press = |press: Press| {
            stage.update(|window, cx| tab.update(cx, |tab, cx| tab.press(press, window, cx)))
        };
        camera.take(stage, "pack-content/mods.png").await?;
        stage.resize_height(1200.)?;
        camera.take(stage, "pack-content/mods-all.png").await?;
        stage.update(|_, cx| Prefs::fold_content("mods", true, cx))?;
        camera.take(stage, "pack-content/mods-folded.png").await?;
        stage.update(|_, cx| Prefs::fold_content("mods", false, cx))?;
        press(Press::Select(&["Fresh Animations", "Sodium"]))?;
        camera.take(stage, "pack-content/selection.png").await?;
        press(Press::Delete(&["Fresh Animations", "Sodium"]))?;
        camera.take(stage, "pack-content/delete.png").await?;
        stage.close_dialogs().await?;
        stage.update(|_, cx| tab.update(cx, |tab, cx| tab.back(cx)))?;
        press(Press::Updates)?;
        stage.timer(NETWORK_SETTLE).await;
        camera.take(stage, "pack-content/updates.png").await?;
        stage.update(|_, cx| tab.update(cx, |tab, cx| tab.back(cx)))?;
        for (name, prefs) in looks(&base) {
            apply(stage, prefs)?;
            let width = if name == "small" { SMALLEST } else { WINDOW }.width;
            stage.resize(size(width, px(1200.)))?;
            let picture = format!("pack-content/mods-{name}.png");
            camera.take(stage, &picture).await?;
        }
        apply(stage, base)?;
        stage.resize(WINDOW)
    })
    .await?;

    for (content, query, name) in [
        (ContentType::Shaders, "bsl", "shader"),
        (ContentType::ResourcePacks, "fresh animations", "pack"),
    ] {
        stage.show(Route::Search)?;
        stage.search(|page, window, cx| {
            page.back(cx);
            page.search_into(PACK.into(), content, window, cx);
            page.set_query(query, window, cx);
        })?;
        stage.settle_search().await?;
        let picture = format!("pack-content/search-{name}.png");
        camera.take(stage, &picture).await?;
        open_first_result(stage)?;
        stage.timer(NETWORK_SETTLE).await;
        let picture = format!("pack-content/install-{name}.png");
        camera.take(stage, &picture).await?;
    }

    let shared = samples::synced_with_packs();
    stage.show(Route::Modpacks)?;
    stage.modpacks(|page, window, cx| page.preview_shared(&shared, window, cx))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, "pack-content/shared.png").await?;
    stage.resize_height(1200.)?;
    camera.take(stage, "pack-content/shared-all.png").await?;
    stage.modpacks(|page, window, cx| page.preview_install_review(&shared, window, cx))?;
    camera.take(stage, "pack-content/shared-review.png").await?;
    stage.close_dialogs().await?;
    stage.resize(WINDOW)?;

    let applied = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            host.frontend_apply_modpack(samples::ALPHA_PACK.into())
        })
    })?;
    applied.await?;
    stage.update(|_, cx| LocalPacks::changed(cx))
}
