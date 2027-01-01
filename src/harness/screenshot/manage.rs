//! The Manage tab: with the launcher and without, as `QUADRANT_FEATURES` says,
//! wide and narrow, and with a note that is being written.

use anyhow::{Context as _, Result};
use gpui::{Context, Entity, Pixels, Size, Window, px, size};
use quadrant_core::entries::EntryKey;
#[cfg(feature = "launcher")]
use quadrant_core::models::PackServer;
use quadrant_host::NotesPlace;

use super::{
    Camera, NETWORK_SETTLE, Stage, WINDOW,
    mods_tab::{in_page, looks},
    notes::write,
    samples::ALPHA_PACK,
    settings::apply,
};
use crate::{arrangement::Arrangement, pages::Manage, prefs::Prefs};
#[cfg(feature = "launcher")]
use crate::{backend::Backend, local_packs::LocalPacks};

const SMALLEST: Size<Pixels> = size(px(800.), px(500.));

/// All of it in one column, and in two.
const TALL: [(&str, Size<Pixels>); 2] = [
    ("one-column", size(px(800.), px(1500.))),
    ("two-columns", size(px(1150.), px(1400.))),
];

pub async fn pages(stage: &Stage, camera: &Camera) -> Result<()> {
    write(stage, true).await?;
    put(stage, Some("Winter")).await?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    in_page(stage, ALPHA_PACK, async |_| {
        stage.modpacks(|page, window, cx| page.open_manage(window, cx))?;
        stage.timer(NETWORK_SETTLE).await;
        shoot(stage, camera, "").await?;
        for (name, prefs) in looks(&base) {
            apply(stage, prefs)?;
            shoot(stage, camera, &format!("-{name}")).await?;
        }
        apply(stage, base.clone())?;
        states(stage, camera).await
    })
    .await?;
    stage.resize(WINDOW)?;
    put(stage, None).await?;
    write(stage, false).await
}

/// Puts the modpack into `group` and ties it to a server, or neither.
async fn put(stage: &Stage, group: Option<&'static str>) -> Result<()> {
    stage.update(|_, cx| {
        Arrangement::change_groups(cx, move |groups| {
            groups.put(&EntryKey::pack(ALPHA_PACK), group);
        });
    })?;
    #[cfg(feature = "launcher")]
    {
        let server = group.map(|_| PackServer::new("Friends", "play.example.net:25570"));
        let server = server.transpose()?;
        let job = |host: quadrant_host::QuadrantHost| async move {
            host.set_modpack_server(ALPHA_PACK, server).await
        };
        let job = stage.update(|_, cx| Backend::global(cx).run(cx, job))?;
        job.await?;
        stage.update(|_, cx| LocalPacks::changed(cx))?;
    }
    stage.timer(NETWORK_SETTLE).await;
    Ok(())
}

async fn take(stage: &Stage, camera: &Camera, name: &str) -> Result<()> {
    stage.settle_frames().await?;
    camera.take(stage, &format!("manage/{name}.png")).await
}

async fn shoot(stage: &Stage, camera: &Camera, suffix: &str) -> Result<()> {
    for (name, size) in TALL {
        stage.resize(size)?;
        take(stage, camera, &format!("{name}{suffix}")).await?;
    }
    stage.resize(TALL[0].1)?;
    stage.settle_frames().await?;
    stage.wheel(-3000.)?;
    take(stage, camera, &format!("one-column-end{suffix}")).await?;
    stage.wheel(3000.)?;
    stage.resize(WINDOW)?;
    take(stage, camera, &format!("page{suffix}")).await?;
    stage.resize(SMALLEST)?;
    take(stage, camera, &format!("smallest{suffix}")).await?;
    stage.wheel(-380.)?;
    take(stage, camera, &format!("smallest-scrolled{suffix}")).await?;
    stage.wheel(2000.)
}

/// What the page says of the note and while a tag is typed.
async fn states(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.resize(TALL[1].1)?;
    let manage = stage.modpacks(|page, _, cx| page.manage(cx))?;
    let manage = manage.context("the Manage tab isn't open")?;
    let on = |f: &dyn Fn(&mut Manage, &mut Window, &mut Context<Manage>)| {
        let manage: &Entity<Manage> = &manage;
        stage.update(|window, cx| manage.update(cx, |page, cx| f(page, window, cx)))
    };
    on(&|page, _, cx| page.preview_place(NotesPlace::Synced, cx))?;
    on(&|page, window, cx| {
        page.tags().update(cx, |tags, cx| tags.open(window, cx));
    })?;
    take(stage, camera, "adding-a-tag").await?;
    on(&|page, window, cx| {
        let too_long = "Too long. ".repeat(201);
        page.note()
            .update(cx, |note, cx| note.type_in(too_long, window, cx));
    })?;
    take(stage, camera, "note-too-long").await?;
    on(&|page, window, cx| {
        page.note()
            .update(cx, |note, cx| note.type_in(String::new(), window, cx));
    })
}
