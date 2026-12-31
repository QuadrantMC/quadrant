//! Resource packs and shaders, and Recently deleted. What the websites would
//! say of the sandbox's files is made up, except for a pack's versions and its
//! changelog, which come from the live Modrinth API.

use anyhow::Result;
use chrono::Utc;
use gpui::{Pixels, Point, SharedString, point, px, size};
use quadrant_core::{
    content::{ContentFile, ContentLocation, ContentLocationKind, ContentSection},
    loose::{LooseFile, LooseProject, LooseUpdate},
    models::{ModLoader, ModSource, ModType},
    providers::ReleaseType,
    rules::Rules,
};

use super::{Camera, NETWORK_SETTLE, SETTLE, Stage, WINDOW, settings::apply};
use crate::{
    backend::Backend,
    color_theme,
    i18n::{Locale, t_count},
    pages::recently_deleted,
    prefs::Prefs,
    route::Route,
};

/// The menu button of the first pack, in a window of the usual size.
const FIRST_MENU: Point<Pixels> = point(px(1047.), px(302.));
/// The Add button.
const ADD: Point<Pixels> = point(px(1000.), px(128.));

pub async fn page(stage: &Stage, camera: &Camera) -> Result<()> {
    stage.show(Route::InstalledContent)?;
    camera.take(stage, "installed-content.png").await?;
    show(stage, games())?;
    camera.take(stage, "installed-content-known.png").await?;
    for (at, name) in [(FIRST_MENU, "menu"), (ADD, "add")] {
        stage.press(at, 1)?;
        stage.draw()?;
        camera
            .take(stage, &format!("installed-content-{name}.png"))
            .await?;
        // A press beside the menu closes it.
        stage.press(point(px(600.), px(20.)), 1)?;
        stage.draw()?;
    }
    parts(stage, camera, "").await?;

    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let in_locale = |locale| Prefs {
        locale,
        ..base.clone()
    };
    let themes = color_theme::built_in()
        .iter()
        .filter(|theme| ["light", "launcher"].contains(&theme.id.as_str()))
        .map(|theme| {
            let prefs = Prefs {
                color_theme: theme.id.clone(),
                ..base.clone()
            };
            (theme.id.as_str(), prefs)
        });
    let looks: Vec<_> = themes
        .chain([
            ("uk", in_locale(Locale::Ukrainian)),
            ("tr", in_locale(Locale::Turkish)),
        ])
        .collect();
    stage.resize(size(px(800.), px(600.)))?;
    for (name, prefs) in looks {
        apply(stage, prefs)?;
        show(stage, games())?;
        camera
            .take(stage, &format!("installed-content-known-{name}.png"))
            .await?;
        parts(stage, camera, &format!("-{name}")).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)?;

    show(stage, many())?;
    camera.take(stage, "installed-content-many.png").await?;
    stage.wheel(-1_000_000.)?;
    stage.settle_frames().await?;
    camera.take_now(stage, "installed-content-many-end.png")?;
    stage.installed_content(|page, _, cx| page.preview_games(Ok(Vec::new()), cx))?;
    camera.take(stage, "installed-content-none.png").await?;
    let error = SharedString::from("Permission denied (os error 13)");
    stage.installed_content(|page, _, cx| page.preview_games(Err(error), cx))?;
    camera.take(stage, "installed-content-error.png").await?;
    deleted(stage, camera).await
}

/// Choosing packs and the dialogs about one.
async fn parts(stage: &Stage, camera: &Camera, suffix: &str) -> Result<()> {
    let picture = |part| format!("installed-content-{part}{suffix}.png");
    stage.installed_content(|page, _, cx| page.preview_selection(cx))?;
    camera.take(stage, &picture("choosing")).await?;
    stage.installed_content(|page, _, cx| page.back(cx))?;
    stage.installed_content(|page, window, cx| page.preview_copy(window, cx))??;
    camera.take(stage, &picture("copy")).await?;
    stage.close_dialogs().await?;
    stage.installed_content(|page, window, cx| page.preview_versions(window, cx))??;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &picture("versions")).await?;
    stage.close_dialogs().await?;
    stage.installed_content(|page, window, cx| page.preview_changelog(window, cx))??;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &picture("changelog")).await?;
    stage.close_dialogs().await
}

/// Two packs of the sandbox and an instance deleted, listed and put back.
async fn deleted(stage: &Stage, camera: &Camera) -> Result<()> {
    let task = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            #[cfg(feature = "launcher")]
            delete_an_instance(&host).await?;
            let mut deleted = Vec::new();
            for (kind, file) in [
                (ModType::ResourcePack, "FreshAnimations_v1.10.5.zip"),
                (ModType::ShaderPack, "Bliss_v2.1.2.zip"),
            ] {
                let gone = host.delete_content("minecraft", kind, vec![file.into()]);
                deleted.extend(gone.await?);
            }
            Ok(deleted)
        })
    })?;
    let items = task.await?;
    stage.installed_content(|page, _, cx| page.revalidate(cx))?;
    stage.timer(SETTLE).await;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    let ukrainian = Prefs {
        locale: Locale::Ukrainian,
        ..base.clone()
    };
    for (suffix, size, prefs) in [
        ("", WINDOW, base.clone()),
        ("-uk", size(px(800.), px(600.)), ukrainian),
    ] {
        stage.resize(size)?;
        apply(stage, prefs)?;
        let offered = items.clone();
        stage.update(|_, cx| {
            let text = t_count("installedContentDeletedCount", offered.len(), &[]);
            recently_deleted::offer_undo(text, offered, cx)
        })?;
        camera
            .take(stage, &format!("recently-deleted-undo{suffix}.png"))
            .await?;
        stage.update(recently_deleted::open)?;
        camera
            .take(stage, &format!("recently-deleted{suffix}.png"))
            .await?;
        stage.close_dialogs().await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)?;
    let task = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            for item in items {
                host.restore_deleted(&item.id).await?;
            }
            for item in host.recently_deleted().await? {
                host.delete_for_good(&item.id).await?;
            }
            Ok(())
        })
    })?;
    task.await?;
    stage.update(recently_deleted::open)?;
    camera.take(stage, "recently-deleted-none.png").await?;
    stage.close_dialogs().await
}

#[cfg(feature = "launcher")]
async fn delete_an_instance(host: &quadrant_host::QuadrantHost) -> Result<()> {
    use quadrant_core::launcher::{instance::NewInstance, options::InstanceOptions};

    let launcher = host.launcher();
    let instance = launcher.create(NewInstance {
        name: "Skyblock with friends, the second season".into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    })?;
    launcher.delete(instance.id()).await?;
    Ok(())
}

/// The packs of these games, with what is known of the files in [`PACKS`].
fn show(stage: &Stage, games: Vec<ContentLocation>) -> Result<()> {
    stage.installed_content(|page, _, cx| {
        page.preview_games(Ok(games), cx);
        page.preview_known(|_, file_name| told(file_name), cx);
    })
}

/// A pack that Modrinth has: its file, project, name, picture, installed
/// version and the update there is.
type Pack = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    Option<(&'static str, &'static str, ReleaseType)>,
);

const PACKS: &[Pack] = &[
    (
        "FreshAnimations_v1.10.5.zip",
        "50dA9Sha",
        "Fresh Animations",
        "50dA9Sha/3132c10e9e3c73fde9799720fd3da5561071708c_96.webp",
        "1.10.5",
        Some(("Mhvuk1Hn", "1.11.3", ReleaseType::Release)),
    ),
    (
        "Faithful 32x - 1.21.zip",
        "w0TnApzs",
        "Faithful 32x",
        "w0TnApzs/e8403d1fb2f55321ae74402c1e8c90a3a5670856.png",
        "1.21-october-2026",
        None,
    ),
    (
        "ComplementaryReimagined_r5.5.zip",
        "HVnmMxH1",
        "Complementary Shaders - Reimagined",
        "HVnmMxH1/79cb7c8123bbc54945305b2ebad6b8881efdf5f8_96.webp",
        "r5.5",
        Some(("fokAwHpM", "r5.10.1", ReleaseType::Beta)),
    ),
    (
        "Bliss_v2.1.2.zip",
        "ZvMtQlho",
        "Bliss Shaders",
        "ZvMtQlho/90145c971ea24387775108fc86c89bed9bd2c8f1_96.webp",
        "2.1.2",
        None,
    ),
];

fn told(file_name: &str) -> Option<LooseFile> {
    let unknown = LooseFile {
        file_name: file_name.into(),
        sha512: String::new(),
        project: None,
        file_id: None,
        version: None,
        rules: Rules::default(),
        update: None,
    };
    let Some((_, id, name, icon, version, update)) = PACKS.iter().find(|it| it.0 == file_name)
    else {
        return Some(unknown);
    };
    let update = update.map(|(file_id, version, release_type)| LooseUpdate {
        file_id: file_id.into(),
        name: version.into(),
        version: version.into(),
        file_name: file_name.into(),
        release_type,
        published: Utc::now(),
        size: 700_000,
        distributable: true,
    });
    Some(LooseFile {
        project: Some(LooseProject {
            source: ModSource::Modrinth,
            id: id.to_string(),
            name: name.to_string(),
            icon_url: format!("https://cdn.modrinth.com/data/{icon}"),
            url: format!("https://modrinth.com/project/{id}"),
        }),
        version: Some(version.to_string()),
        rules: Rules {
            locked: *name == "Bliss Shaders",
            ..Rules::default()
        },
        update,
        ..unknown
    })
}

fn file(name: &str, size: u64) -> ContentFile {
    ContentFile {
        file_name: name.into(),
        size,
        modified: 1_789_829_160_000,
        is_directory: false,
        is_on: !name.starts_with("Faithful"),
        is_of_modpack: false,
    }
}

fn game(
    id: &str,
    kind: ContentLocationKind,
    name: &str,
    loader: Option<ModLoader>,
    [packs, shaders]: [Vec<ContentFile>; 2],
) -> ContentLocation {
    let sections = [
        (ModType::ResourcePack, packs),
        (ModType::ShaderPack, shaders),
    ];
    ContentLocation {
        id: id.into(),
        kind,
        name: name.into(),
        path: String::new(),
        minecraft_version: Some(
            if id == "prism:old" {
                "1.20.1"
            } else {
                "1.21.1"
            }
            .into(),
        ),
        mod_loader: loader,
        sections: sections
            .map(|(mod_type, files)| ContentSection { mod_type, files })
            .into(),
    }
}

fn games() -> Vec<ContentLocation> {
    let fresh = || file("FreshAnimations_v1.10.5.zip", 645_632);
    let complementary = || file("ComplementaryReimagined_r5.5.zip", 912_000);
    vec![
        #[cfg(feature = "launcher")]
        game(
            "instance:cozy",
            ContentLocationKind::Instance,
            "Cozy survival",
            Some(ModLoader::Fabric),
            [
                vec![
                    fresh(),
                    file("Faithful 32x - 1.21.zip", 14_200_000),
                    file(
                        "my-own-tweaks-with-a-very-long-name-that-goes-on-and-on-until-it-no-longer-fits-in-its-row.zip",
                        88_000,
                    ),
                ],
                vec![complementary(), file("Bliss_v2.1.2.zip", 1_782_579)],
            ],
        ),
        game(
            "minecraft",
            ContentLocationKind::Minecraft,
            "",
            Some(ModLoader::Fabric),
            [
                vec![
                    fresh(),
                    ContentFile {
                        is_of_modpack: true,
                        ..file("Faithful 32x - 1.21.zip", 14_200_000)
                    },
                ],
                vec![complementary()],
            ],
        ),
        game(
            "prism:survival",
            ContentLocationKind::Prism,
            "Survival with friends, the second season",
            None,
            [vec![], vec![complementary()]],
        ),
        game(
            "prism:old",
            ContentLocationKind::Prism,
            "Old world",
            Some(ModLoader::Forge),
            [vec![], vec![]],
        ),
    ]
}

/// 500 packs in one folder.
fn many() -> Vec<ContentLocation> {
    let packs = (1..=500).map(|index| file(&format!("Pack number {index:03}.zip"), index * 4000));
    vec![game(
        "minecraft",
        ContentLocationKind::Minecraft,
        "",
        None,
        [packs.collect(), vec![]],
    )]
}
