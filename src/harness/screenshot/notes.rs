//! Notes and tags: on the cards, on a modpack's page and on its mods, and the
//! dialog that writes them.

use anyhow::Result;
use quadrant_core::{
    models::{ModSource, Note},
    modpacks::items::PackItem,
};
use quadrant_host::{NotesPlace, QuadrantHost};

use super::{
    Camera, NETWORK_SETTLE, SMALLEST, Stage, WINDOW,
    mods_tab::{in_page, looks},
    samples::ALPHA_PACK,
    settings::apply,
};
use crate::{
    backend::Backend, harness::stage::BETA_PACK, local_packs::LocalPacks, prefs::Prefs,
    route::Route,
};

fn note(text: &str, tags: &[&str]) -> Note {
    Note {
        text: text.into(),
        tags: tags.iter().map(ToString::to_string).collect(),
    }
}

fn fixture(id: &str) -> PackItem {
    PackItem::Mod {
        source: ModSource::Modrinth,
        id: format!("fixture-{id}"),
    }
}

fn written() -> [(&'static str, Option<PackItem>, Note); 5] {
    let why = "For the old laptop, so no shaders.\n\n\
        Stay on 1.21.1: the server won't move before spring. Ask Maria before you \
        take out Lithium, since her farm needs it. Everything else can be updated \
        whenever there is something new, one at a time, and the world is backed up \
        on Sundays.\n\nThe resource packs are only on my computer.";
    [
        (ALPHA_PACK, None, note(why, &["with friends", "laptop"])),
        (BETA_PACK, None, note("", &["tech", "with friends"])),
        (
            ALPHA_PACK,
            Some(fixture("lithium")),
            note(
                "Maria's farm needs it. 0.15 breaks the sorter.",
                &["server"],
            ),
        ),
        (
            ALPHA_PACK,
            Some(fixture("iris")),
            note("", &["looks", "turn off on the laptop"]),
        ),
        (
            ALPHA_PACK,
            Some(fixture("sodium")),
            note("The reason it runs at all", &[]),
        ),
    ]
}

/// Writes them all, or takes them away.
pub(super) async fn write(stage: &Stage, keep: bool) -> Result<()> {
    let job = move |host: QuadrantHost| async move {
        for (pack, item, new) in written() {
            let new = if keep { new } else { Note::default() };
            host.change_note(pack, item.as_ref(), |note| *note = new)?;
        }
        Ok(())
    };
    let job = stage.update(|_, cx| Backend::global(cx).run(cx, job))?;
    job.await?;
    stage.update(|_, cx| LocalPacks::changed(cx))?;
    stage.timer(NETWORK_SETTLE).await;
    Ok(())
}

pub async fn pages(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::Modpacks)?;
    write(stage, true).await?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    shoot(stage, camera, "").await?;
    stage.resize(SMALLEST)?;
    for (name, prefs) in looks(&base) {
        apply(stage, prefs)?;
        shoot(stage, camera, &format!("-{name}")).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)?;
    write(stage, false).await
}

async fn shoot(stage: &Stage, camera: &Camera, suffix: &str) -> Result<()> {
    let take = async |name: &str| {
        stage.settle_frames().await?;
        camera
            .take(stage, &format!("notes/{name}{suffix}.png"))
            .await
    };
    take("list").await?;
    for (name, item) in [("dialog", None), ("dialog-mod", Some("iris"))] {
        let of_mod = item.map(|id| (fixture(id), "Iris Shaders".into()));
        stage.modpacks(|page, window, cx| page.write_note(ALPHA_PACK, of_mod, window, cx))?;
        take(name).await?;
        stage.close_dialogs().await?;
    }
    let too_long = "Too long. ".repeat(201);
    stage.update(|window, cx| crate::pages::notes::open_typed(ALPHA_PACK, too_long, window, cx))?;
    take("dialog-too-long").await?;
    stage.close_dialogs().await?;
    let merged = "Both texts stay when two computers wrote one. ".repeat(100);
    for (name, place, kept) in [
        (
            "dialog-until-synced",
            NotesPlace::OnlyHereUntilSynced,
            "Ask Maria first.",
        ),
        (
            "dialog-so-far",
            NotesPlace::OnlyHereSoFar,
            "Ask Maria first.",
        ),
        ("dialog-synced", NotesPlace::Synced, "Ask Maria first."),
        ("dialog-not-synced", NotesPlace::Synced, &merged),
    ] {
        stage.update(|window, cx| {
            crate::pages::notes::open_kept(ALPHA_PACK, kept.into(), place, window, cx)
        })?;
        take(name).await?;
        stage.close_dialogs().await?;
    }
    in_page(stage, ALPHA_PACK, async |_| take("page").await).await
}
