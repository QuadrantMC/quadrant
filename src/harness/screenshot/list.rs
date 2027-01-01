//! The list in its groups, with icons of every kind, and what changes them, over
//! modpacks and a Minecraft made for it. While the launcher is hidden it is the
//! Apply page.

use std::{path::PathBuf, time::Duration};

use anyhow::Result;
use chrono::{TimeDelta, Utc};
use gpui::{Pixels, Point, Size, point, px, size};
use quadrant_core::{
    entries::{
        EntryKey,
        groups::Groups,
        icons::{EntryIcon, Icon, Icons},
    },
    launcher::{instance::NewInstance, options::InstanceOptions, places},
    settings,
};
use quadrant_host::QuadrantHost;

use super::{Camera, NETWORK_SETTLE, Stage, WINDOW, samples::ALPHA_PACK, settings::apply};
use crate::{
    arrangement::Arrangement,
    backend::Backend,
    color_theme,
    harness::stage::BETA_PACK,
    i18n::Locale,
    instances::Instances,
    launcher,
    local_packs::LocalPacks,
    pages::{
        ListDialog as Dialog,
        entry_tabs::samples::{Level, draw, make_world},
    },
    prefs::Prefs,
};

/// The smallest window there can be.
const SMALLEST: Size<Pixels> = size(px(800.), px(500.));

/// The button that orders the list, from the right.
const ORDER: Point<Pixels> = point(px(300.), px(129.));

/// The menu of the entry on top, from the left.
const MORE_ON_TOP: Point<Pixels> = point(px(690.), px(362.));

/// The menu of the first entry in a group, from the right.
const MORE: Point<Pixels> = point(px(102.), px(501.));

const FRIENDS: &str = "Skyblock with friends";
const LONG: &str = "Create Above and Beyond, the long way around the whole world";
const TEST: &str = "Test kitchen";

const PACKS: [(&str, &str, &str); 3] = [
    (FRIENDS, "1.21.1", "NeoForge"),
    (LONG, "1.20.1", "Forge"),
    (TEST, "1.21.1", "Fabric"),
];

/// How many more there are for the long list.
const MANY: usize = 500;

pub async fn arranged(stage: &Stage, camera: &Camera) -> Result<()> {
    let is_shown = stage.update(|_, cx| launcher::is_shown(cx))?;
    let made = on_host(stage, |host| async move { make(&host).await }).await?;
    reread(stage)?;
    stage.timer(NETWORK_SETTLE).await;
    let taken = match is_shown {
        true => pictures(stage, camera).await,
        false => apply_page(stage, camera).await,
    };
    stage.close_dialogs().await?;
    on_host(stage, |host| async move {
        host.launcher().erase(&made).await?;
        let folder = folder(&host)?;
        let many = (0..MANY).map(name_of);
        for name in PACKS
            .map(|(name, ..)| name.to_string())
            .into_iter()
            .chain(many)
        {
            let _ = std::fs::remove_dir_all(folder.join(name));
        }
        host.change_settings(|values| {
            for key in [
                settings::ENTRY_GROUPS.key,
                settings::ENTRY_ICONS.key,
                settings::PACK_PLACES.key,
            ] {
                values.remove(key);
            }
        })
    })
    .await?;
    reread(stage)?;
    taken
}

async fn pictures(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.resize(size(WINDOW.width, px(1000.)))?;
    camera.take(stage, "list/list.png").await?;
    let width = WINDOW.width;
    for (at, name) in [
        (point(width - ORDER.x, ORDER.y), "order"),
        (MORE_ON_TOP, "more-top"),
        (point(width - MORE.x, MORE.y), "more"),
    ] {
        menu(stage, camera, at, &format!("list/{name}.png")).await?;
    }
    stage.resize(WINDOW)?;
    dialogs(stage, camera, "").await?;

    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    for theme in color_theme::built_in() {
        let prefs = Prefs {
            color_theme: theme.id.clone(),
            ..base.clone()
        };
        apply(stage, prefs)?;
        let name = format!("list/theme-{}.png", theme.id.as_str());
        camera.take(stage, &name).await?;
    }
    stage.resize(SMALLEST)?;
    for (locale, name) in [
        (Locale::ENGLISH, "en"),
        (Locale::named("tr"), "tr"),
        (Locale::named("uk"), "uk"),
    ] {
        let prefs = Prefs {
            locale,
            chosen_locale: Some(locale),
            ..base.clone()
        };
        apply(stage, prefs)?;
        camera
            .take(stage, &format!("list/smallest-{name}.png"))
            .await?;
        dialogs(stage, camera, &format!("-smallest-{name}")).await?;
    }
    apply(stage, base)?;
    stage.resize(WINDOW)?;
    stage.modpacks(|page, _, cx| page.preview_deletion(TEST, cx))?;
    camera.take_now(stage, "list/deleting.png")?;
    stage.timer(Duration::from_secs(1)).await;
    camera.take_now(stage, "list/undo.png")?;
    on_host(stage, |host| async move {
        for number in 0..MANY {
            write(&host, &name_of(number), "1.21.1", "Fabric")?;
        }
        Ok(())
    })
    .await?;
    reread(stage)?;
    camera.take(stage, "list/many.png").await?;
    stage.wheel(-20_000.)?;
    stage.settle_frames().await?;
    camera.take(stage, "list/many-scrolled.png").await?;
    stage.wheel(1_000_000.)
}

async fn apply_page(stage: &Stage, camera: &Camera) -> Result<()> {
    camera.take(stage, "list/apply.png").await?;
    let order = point(WINDOW.width - ORDER.x, ORDER.y);
    menu(stage, camera, order, "list/apply-order.png").await?;
    dialogs(stage, camera, "-apply").await?;
    stage.resize(SMALLEST)?;
    camera.take(stage, "list/apply-smallest.png").await?;
    stage.resize(WINDOW)
}

/// Takes the menu that a press `at` opens.
async fn menu(stage: &Stage, camera: &Camera, at: Point<Pixels>, name: &str) -> Result<()> {
    stage.press(at, 1)?;
    stage.draw()?;
    camera.take(stage, name).await?;
    stage.press(at, 1)?;
    stage.settle_frames().await
}

async fn dialogs(stage: &Stage, camera: &Camera, suffix: &str) -> Result<()> {
    let picture = |name| format!("list/{name}{suffix}.png");
    for (dialog, pack, name) in [
        (Dialog::Look, FRIENDS, "look"),
        (Dialog::Group, FRIENDS, "group"),
        (Dialog::Duplicate, ALPHA_PACK, "duplicate"),
    ] {
        stage.on_modpack(pack, |page, pack, window, cx| {
            page.preview_dialog(dialog, pack, window, cx)
        })?;
        camera.take(stage, &picture(name)).await?;
        stage.close_dialogs().await?;
    }
    Ok(())
}

fn name_of(number: usize) -> String {
    format!("Modpack {number:03}")
}

fn folder(host: &QuadrantHost) -> Result<PathBuf> {
    let mc_folder = settings::MC_FOLDER.read(&host.config_values()?);
    Ok(PathBuf::from(mc_folder).join("modpacks"))
}

fn write(host: &QuadrantHost, name: &str, version: &str, loader: &str) -> Result<()> {
    let folder = folder(host)?.join(name);
    std::fs::create_dir_all(&folder)?;
    let manifest = serde_json::json!({
        "modConfigVersion": "2", "quadrantVersion": "", "name": name,
        "version": version, "modLoader": loader, "mods": [],
    });
    std::fs::write(folder.join("modConfigV2.json"), manifest.to_string())?;
    Ok(())
}

/// Gives the modpack mods whose icons are on Modrinth.
fn give_mods(host: &QuadrantHost, name: &str) -> Result<()> {
    let manifest = folder(host)?.join(name).join("modConfigV2.json");
    let mut written: serde_json::Value = serde_json::from_slice(&std::fs::read(&manifest)?)?;
    let mods = [
        ("AANobbMI", "sodium"),
        ("gvQqBUqZ", "lithium"),
        ("YL57xq9U", "iris"),
        ("P7dR8mSH", "fabric-api"),
    ];
    let mods = mods.into_iter().map(|(id, slug)| {
        serde_json::json!({
            "id": id, "name": slug, "slug": slug, "source": "ModSource.modRinth",
            "downloadUrl": format!("https://cdn.modrinth.com/data/{id}/{slug}.jar"),
        })
    });
    written["mods"] = mods.collect();
    Ok(std::fs::write(manifest, written.to_string())?)
}

/// Makes everything and returns the id of the Minecraft that plays Alpha Pack.
async fn make(host: &QuadrantHost) -> Result<String> {
    for (name, version, loader) in PACKS {
        write(host, name, version, loader)?;
    }
    give_mods(host, LONG)?;
    let launcher = host.launcher();
    let made = launcher.create(NewInstance {
        name: ALPHA_PACK.into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    })?;
    let made = made.id().to_string();
    let now = Utc::now();
    launcher.edit(&made, |instance| instance.played(now, 40 * 3600))?;
    launcher.apply_modpack(&made, ALPHA_PACK, false).await?;
    launcher.bind_modpack(ALPHA_PACK, Some(&made))?;
    let level = Level {
        name: "Hilltop",
        mode: 0,
        difficulty: 2,
        hardcore: false,
        played: now,
        version: "1.21.1",
    };
    let world = make_world(&launcher.game_folder(&made)?, "hilltop", &level)?;
    draw(&world.join("icon.png"), (64, 64), 0)?;

    let picture = host.pictures().with_extension("example.png");
    let colors = |x: u32, y: u32| image::Rgb([90 + (x / 4) as u8, 70, 200 - (y / 4) as u8]);
    image::RgbImage::from_fn(400, 300, colors).save(&picture)?;
    let kept = host.keep_picture(picture.clone()).await?;
    std::fs::remove_file(picture)?;
    host.change_settings(move |values| {
        for (pack, days) in [(FRIENDS, 1), (LONG, 4), (TEST, 40)] {
            places::used(values, pack, now - TimeDelta::days(days));
        }
        let mut groups = Groups::default();
        groups.shown = true;
        for (pack, group) in [
            (FRIENDS, "With friends"),
            (LONG, "With friends"),
            (TEST, "Testing"),
        ] {
            groups.put(&EntryKey::pack(pack), Some(group));
        }
        groups.write(values);
        let mut icons = Icons::read(values);
        icons.set(
            &EntryKey::pack(FRIENDS),
            EntryIcon {
                chosen: None,
                website: Some("https://cdn.modrinth.com/data/AANobbMI/icon.png".into()),
            },
        );
        icons.choose(&EntryKey::pack(BETA_PACK), Some(Icon::Picture(kept)));
        icons.write(values);
    })?;
    Ok(made)
}

fn reread(stage: &Stage) -> Result<()> {
    stage.update(|_, cx| {
        Arrangement::changed(cx);
        LocalPacks::changed(cx);
        Instances::changed(cx);
    })
}

async fn on_host<T: Send + 'static, Fut>(
    stage: &Stage,
    f: impl FnOnce(QuadrantHost) -> Fut + Send + 'static,
) -> Result<T>
where
    Fut: Future<Output = Result<T>> + Send + 'static,
{
    let task = stage.update(|_, cx| Backend::global(cx).run(cx, f))?;
    task.await
}
