//! A modpack that is for a server: on its page, where it is given away and where
//! it comes from somebody else, and the dialog that makes a server of it. Nothing
//! is shared, downloaded or joined.

use anyhow::{Context as _, Result};
use quadrant_core::{
    models::{LocalModpack, PackServer},
    modpacks::export::Extras,
};

use super::{Camera, SMALLEST, Stage, WINDOW, play::on_host, samples::ALPHA_PACK, settings::apply};
use crate::{
    color_theme,
    i18n::{Locale, t},
    instances::Instances,
    loadable::Loadable,
    local_packs::LocalPacks,
    pages::{
        ListDialog as Dialog, Target, add_files,
        export::{self, Format, ServerForm, sample_server},
    },
    prefs::Prefs,
};

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    let file = std::env::temp_dir().join("quadrant-sample-server.zip");
    let to = file.clone();
    let made = on_host(stage, |host| async move {
        let server = PackServer::new("Friends", "play.example.net:25570")?;
        host.set_modpack_server(ALPHA_PACK, Some(server)).await?;
        let extras = Extras {
            server: true,
            ..Extras::default()
        };
        host.export_modpack_with(ALPHA_PACK.into(), to, extras)
            .await?;
        let made = host.launcher().new_for_modpack(ALPHA_PACK)?;
        let id = made.id().to_string();
        host.launcher().bind_modpack(ALPHA_PACK, Some(&id))?;
        Ok(id)
    })
    .await?;
    stage.update(|_, cx| {
        LocalPacks::changed(cx);
        Instances::changed(cx);
    })?;

    pictures(stage, camera, &file, "").await?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let light = color_theme::built_in()
        .iter()
        .find(|theme| theme.id.as_str() == "light")
        .context("no light theme")?;
    let light = Prefs {
        color_theme: light.id.clone(),
        ..base.clone()
    };
    let ukrainian = Prefs {
        locale: Locale::named("uk"),
        ..base.clone()
    };
    for (prefs, suffix) in [(light, "-light"), (ukrainian, "-uk")] {
        apply(stage, prefs)?;
        stage.resize(SMALLEST)?;
        pictures(stage, camera, &file, suffix).await?;
        stage.resize(WINDOW)?;
    }
    apply(stage, base)?;

    std::fs::remove_file(&file)?;
    on_host(stage, |host| async move {
        host.set_modpack_server(ALPHA_PACK, None).await?;
        host.launcher().erase(&made).await?;
        Ok(())
    })
    .await?;
    stage.update(|_, cx| {
        LocalPacks::changed(cx);
        Instances::changed(cx);
    })
}

/// As long as both can be, to hide where it leads.
fn long_server() -> Result<PackServer> {
    let address = format!(
        "play.example.net.{}other.example",
        "a-long-name.".repeat(17)
    );
    PackServer::new(&"Friends and family ".repeat(5), &address)
}

async fn pictures(
    stage: &Stage,
    camera: &Camera,
    file: &std::path::Path,
    suffix: &str,
) -> Result<()> {
    let picture = |name: &str| format!("pack-server/{name}{suffix}.png");
    stage.open_details(ALPHA_PACK)?;
    camera.take(stage, &picture("page")).await?;
    stage.modpacks(|page, _, cx| page.back(cx))?;
    for (dialog, name) in [(Dialog::Server, "server"), (Dialog::Share, "share")] {
        stage.on_modpack(ALPHA_PACK, |page, pack, window, cx| {
            page.preview_dialog(dialog, pack, window, cx)
        })?;
        camera.take(stage, &picture(name)).await?;
        stage.close_dialogs().await?;
    }
    for (name, server) in [("received", None), ("received-long", Some(long_server()?))] {
        stage.on_modpack(ALPHA_PACK, |page, pack, window, cx| {
            let pack = LocalModpack {
                server: server.or_else(|| pack.server.clone()),
                ..LocalModpack::clone(&pack)
            };
            page.preview_received(&pack, window, cx)
        })?;
        camera.take(stage, &picture(name)).await?;
        stage.modpacks(|page, _, cx| page.back(cx))?;
    }

    let file = file.to_path_buf();
    stage.update(|window, cx| add_files::add(vec![file], None, window, cx))?;
    camera.take(stage, &picture("import")).await?;
    stage.close_dialogs().await?;

    let form = stage.update(|window, cx| {
        let target = Target::of_modpack(ALPHA_PACK, cx);
        export::open(target, window, cx)
    })?;
    stage.draw()?;
    stage.update(|_, cx| form.update(cx, |form, cx| form.pick(Format::Quadrant, cx)))?;
    camera.take(stage, &picture("export")).await?;
    stage.update(|_, cx| form.update(cx, |form, cx| form.pick(Format::Prism, cx)))?;
    camera.take(stage, &picture("export-prism")).await?;
    stage.close_dialogs().await?;

    let form = stage.update(|window, cx| export::open_server(ALPHA_PACK, window, cx))?;
    stage.draw()?;
    let show = |plan| {
        stage.update(|_, cx| form.update(cx, |form: &mut ServerForm, cx| form.show(plan, cx)))
    };
    show(Loadable::Loading)?;
    camera.take(stage, &picture("make-asks")).await?;
    show(Loadable::Ready(sample_server()))?;
    camera.take(stage, &picture("make")).await?;
    stage.wheel(-10_000.)?;
    camera.take(stage, &picture("make-end")).await?;
    stage.update(|_, cx| export::preview_running(true, cx))?;
    camera.take(stage, &picture("make-running")).await?;
    stage.update(|_, cx| export::preview_running(false, cx))?;
    show(Loadable::Failed(t("errorServerLoaderUnsupported")))?;
    camera.take(stage, &picture("make-unsupported")).await?;
    stage.close_dialogs().await
}
