//! The mods of a modpack, in a frame like the page of a game. The mods are
//! Modrinth's real ones in versions that have newer ones, with made-up jars.
//! Nothing here installs: a download would also land in the host's shared
//! download cache, outside the sandbox.

use std::{
    io::{Cursor, Write as _},
    path::Path,
    time::Duration,
};

use anyhow::{Context as _, Result};
use gpui::{
    AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _, Pixels, Render,
    Size, Styled as _, Window, div, point, px, rems, size,
};
use gpui_component::{Root, h_flex, v_flex};
use quadrant_core::{
    models::{InstalledMod, InstalledModpack, ModLoader, ModSource, PrereleaseChoice},
    modpacks::items::{PackItem, RulesChange},
};
use quadrant_host::QuadrantHost;

use super::{Camera, NETWORK_SETTLE, Stage, WINDOW, settings::apply};
use crate::{
    app,
    backend::Backend,
    color_theme,
    i18n::Locale,
    local_packs::LocalPacks,
    pages::entry_tabs::mods::{ModsTab, Press},
    prefs::Prefs,
    snackbar, theme, widgets,
};

const SMALLEST: Size<Pixels> = size(px(800.), px(600.));

const PACK: &str = "Cozy Fabric";
const EMPTY: &str = "Nothing yet";
const BROKEN: &str = "From the future";
const LARGE: &str = "Everything at once";

/// A mod of the pictures.
struct Sample {
    project: &'static str,
    /// What its jar calls it.
    id: &'static str,
    file_id: &'static str,
    file: &'static str,
    version: &'static str,
    needs: &'static [&'static str],
}

const MODS: [Sample; 8] = [
    Sample {
        project: "P7dR8mSH",
        id: "fabric-api",
        file_id: "gQS3JbZO",
        file: "fabric-api-0.103.0%2B1.21.1.jar",
        version: "0.103.0+1.21.1",
        needs: &[],
    },
    Sample {
        project: "AANobbMI",
        id: "sodium",
        file_id: "89KWO2YP",
        file: "sodium-fabric-0.8.14%2Bmc1.21.1.jar",
        version: "0.8.14+mc1.21.1",
        needs: &[],
    },
    Sample {
        project: "YL57xq9U",
        id: "iris",
        file_id: "zsoi0dso",
        file: "iris-fabric-1.8.8%2Bmc1.21.1.jar",
        version: "1.8.8+mc1.21.1",
        needs: &["sodium"],
    },
    Sample {
        project: "gvQqBUqZ",
        id: "lithium",
        file_id: "E5eJVp4O",
        file: "lithium-fabric-0.15.1%2Bmc1.21.1.jar",
        version: "0.15.1+mc1.21.1",
        needs: &[],
    },
    Sample {
        project: "mOgUt4GM",
        id: "modmenu",
        file_id: "6lgOkclV",
        file: "modmenu-11.0.5.jar",
        version: "11.0.5",
        needs: &["fabric-api"],
    },
    Sample {
        project: "NNAgCjsB",
        id: "entityculling",
        file_id: "MYrVvddp",
        file: "entityculling-fabric-1.12.0-mc1.21.1.jar",
        version: "1.12.0",
        needs: &["fabric-api"],
    },
    Sample {
        project: "uXXizFIs",
        id: "ferritecore",
        file_id: "wmIZ4wP4",
        file: "ferritecore-7.0.0-fabric.jar",
        version: "7.0.0",
        needs: &[],
    },
    // What is newer is a beta.
    Sample {
        project: "9eGKb6K1",
        id: "voicechat",
        file_id: "VS5X7jZd",
        file: "voicechat-fabric-1.21.1-2.6.22.jar",
        version: "1.21.1-2.6.22",
        needs: &["fabric-api"],
    },
];

fn listed(id: &str) -> PackItem {
    PackItem::Mod {
        source: ModSource::Modrinth,
        id: id.into(),
    }
}

/// The page of a game around the tab.
struct Frame {
    name: &'static str,
    tab: Entity<ModsTab>,
}

impl Render for Frame {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let head = h_flex()
            .mx_4()
            .mb_4()
            .p_4()
            .gap_4()
            .rounded(theme::radius_card())
            .bg(p.surface)
            .child(div().size_12().rounded(theme::radius_tile()).bg(p.control))
            .child(
                widgets::heading(self.name)
                    .text_xl()
                    .font_weight(FontWeight::EXTRA_BOLD),
            );
        h_flex()
            .size_full()
            .text_color(p.text)
            .font_family(theme::text_family())
            .child(div().flex_none().w(rems(4.25)))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pt(rems(4.))
                    .child(head)
                    .child(div().flex_1().min_h_0().child(self.tab.clone())),
            )
            .child(snackbar::view(cx))
    }
}

/// Puts the tab for the modpack `name` into the window in place of the app,
/// runs `shoot` on it and brings the app back.
async fn in_frame(
    stage: &Stage,
    name: &'static str,
    shoot: impl AsyncFnOnce(Entity<ModsTab>) -> Result<()>,
) -> Result<()> {
    let app = stage.update(|window, cx| app::in_window(window, cx))?;
    let app = app.context("the window has no app")?;
    let tab = stage.update(|window, cx| {
        let tab = cx.new(|cx| ModsTab::new(name.into(), window, cx));
        let frame = cx.new(|_| Frame {
            name,
            tab: tab.clone(),
        });
        window.replace_root(cx, |window, cx| Root::new(frame, window, cx));
        tab
    })?;
    let done = shoot(tab).await;
    stage.close_dialogs().await?;
    stage.update(|window, cx| {
        window.replace_root(cx, |window, cx| Root::new(app, window, cx));
    })?;
    done
}

/// A jar of the Fabric mod `id`.
fn jar(id: &str, name: &str, version: &str, needs: &[&str]) -> Result<Vec<u8>> {
    let depends: serde_json::Map<_, _> = needs
        .iter()
        .map(|id| (id.to_string(), "*".into()))
        .collect();
    let about = serde_json::json!({
        "schemaVersion": 1, "id": id, "name": name, "version": version, "depends": depends,
    });
    let mut jar = zip::ZipWriter::new(Cursor::new(Vec::new()));
    jar.start_file("fabric.mod.json", zip::write::SimpleFileOptions::default())?;
    jar.write_all(about.to_string().as_bytes())?;
    Ok(jar.finish()?.into_inner())
}

async fn make(host: QuadrantHost) -> Result<()> {
    let packs = host.get_modpacks_folder()?;
    for name in [PACK, EMPTY] {
        host.create_modpack(name.into(), "1.21.1".into(), ModLoader::Fabric)
            .await?;
    }
    let folder = packs.join(PACK);
    for sample in MODS {
        let Sample {
            project,
            id,
            file_id,
            file,
            version,
            needs,
        } = sample;
        let url = format!("https://cdn.modrinth.com/data/{project}/versions/{file_id}/{file}");
        std::fs::write(
            folder.join(file.replace("%2B", "+")),
            jar(id, id, version, needs)?,
        )?;
        let entry = InstalledMod::minimal(project.into(), ModSource::Modrinth, url);
        host.register_mod(entry, PACK.into()).await?;
    }
    let long = "a-tweak-whose-author-could-not-decide-on-a-shorter-name-for-it-fabric-1.21.1.jar";
    for (file, id, version) in [
        ("own-tweaks-1.2.jar", "own-tweaks", "1.2"),
        (long, "long", "3.0.0-rc.1"),
    ] {
        std::fs::write(folder.join(file), jar(id, id, version, &[])?)?;
    }
    host.switch_mods(PACK, vec![listed("gvQqBUqZ")], false)
        .await?;
    host.set_mod_rules(
        PACK,
        &[listed("uXXizFIs")],
        RulesChange {
            locked: Some(true),
            ..RulesChange::default()
        },
    )?;
    host.set_mod_rules(
        PACK,
        &[listed("9eGKb6K1")],
        RulesChange {
            prereleases: Some(PrereleaseChoice::Always),
            ..RulesChange::default()
        },
    )?;
    let broken = packs.join(BROKEN);
    std::fs::create_dir_all(&broken)?;
    std::fs::write(
        broken.join("modConfigV2.json"),
        "{\"modConfigVersion\": \"2\", ",
    )?;
    std::fs::write(
        broken.join("sodium.jar"),
        jar("sodium", "Sodium", "1.0", &[])?,
    )?;
    make_large(&packs.join(LARGE))
}

/// A modpack with 500 mods.
fn make_large(folder: &Path) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    let words = [
        "Better", "Simple", "Cozy", "Faster", "Extra", "Quiet", "Wild", "Tiny", "Grand", "Old",
    ];
    let things = [
        "Torches", "Villages", "Chunks", "Maps", "Storage", "Farming", "Weather", "Biomes",
        "Tools", "Lights",
    ];
    let mut mods = Vec::new();
    for n in 0..500_usize {
        let name = format!("{} {} {}", words[n % 10], things[n / 10 % 10], n / 100 + 1);
        let file = format!("mod-{n}.jar");
        std::fs::write(
            folder.join(&file),
            jar(&format!("mod-{n}"), &name, "1.0.0", &[])?,
        )?;
        mods.push(InstalledMod {
            name,
            download_count: 1000 - n as i64,
            ..InstalledMod::minimal(
                format!("fixture-{n}"),
                ModSource::Modrinth,
                format!("https://cdn.modrinth.com/data/fixture/versions/v{n}/{file}"),
            )
        });
    }
    let manifest = InstalledModpack {
        mod_config_version: "2".into(),
        quadrant_version: "fixture".into(),
        name: LARGE.into(),
        version: "1.21.1".into(),
        mod_loader: ModLoader::Fabric,
        mods,
    };
    std::fs::write(
        folder.join("modConfigV2.json"),
        serde_json::to_vec(&manifest)?,
    )?;
    Ok(())
}

pub async fn tab(stage: &Stage, camera: &Camera) -> Result<()> {
    let made = stage.update(|_, cx| Backend::global(cx).run(cx, make))?;
    made.await?;
    stage.update(|_, cx| LocalPacks::changed(cx))?;
    stage.timer(NETWORK_SETTLE).await;

    in_frame(stage, PACK, async |tab| {
        let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
        shoot(stage, camera, &tab, "").await?;
        #[cfg(feature = "launcher")]
        while_playing(stage, camera).await?;
        stage.resize(SMALLEST)?;
        for (name, prefs) in looks(&base) {
            apply(stage, prefs)?;
            shoot(stage, camera, &tab, &format!("-{name}")).await?;
        }
        stage.resize(WINDOW)?;
        apply(stage, base)
    })
    .await?;
    for (pack, name) in [(EMPTY, "empty"), (BROKEN, "unreadable"), (LARGE, "large")] {
        in_frame(stage, pack, async |_| {
            stage.settle_frames().await?;
            camera.take(stage, &format!("mods-tab/{name}.png")).await?;
            stage.wheel(-1_000_000.)?;
            stage.settle_frames().await?;
            camera
                .take(stage, &format!("mods-tab/{name}-end.png"))
                .await
        })
        .await?;
    }
    Ok(())
}

/// The tab while the game runs that has the modpack.
#[cfg(feature = "launcher")]
async fn while_playing(stage: &Stage, camera: &Camera) -> Result<()> {
    use quadrant_core::{
        events::{PlayingAs, RunningGame},
        launcher::{instance::NewInstance, options::InstanceOptions},
    };
    use quadrant_host::launcher::InstanceState;

    use crate::instances::Instances;

    let game = NewInstance {
        name: PACK.into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    };
    let made = stage.update(|_, cx| {
        Backend::global(cx).run(cx, |host| async move {
            let launcher = host.launcher();
            launcher.create(game)?;
            let made = launcher.list()?;
            for info in &made.instances {
                launcher.delete(info.instance.id()).await?;
            }
            Ok(made)
        })
    })?;
    let mut infos = made.await?;
    for info in &mut infos.instances {
        info.modpack = Some(PACK.into());
        info.state = InstanceState::Running {
            game: RunningGame {
                started: chrono::Utc::now(),
                player: PlayingAs::Player {
                    name: "Alex".into(),
                },
                minecraft_version: "1.21.1".into(),
                loader: None,
                java: 21,
            },
        };
    }
    let show = |infos| {
        stage.update(|_, cx| {
            Instances::global(cx).update(cx, |instances, cx| instances.preview(infos, cx))
        })
    };
    show(infos)?;
    camera.take(stage, "mods-tab/playing.png").await?;
    show(Default::default())
}

/// The looks besides the default one.
fn looks(base: &Prefs) -> Vec<(&'static str, Prefs)> {
    let locale = |locale| Prefs {
        locale,
        ..base.clone()
    };
    let theme = |name: &'static str| {
        let theme = color_theme::built_in()
            .iter()
            .find(|theme| theme.id.as_str() == name)?;
        let prefs = Prefs {
            color_theme: theme.id.clone(),
            ..base.clone()
        };
        Some((name, prefs))
    };
    let mut looks = vec![("small", base.clone())];
    looks.extend(["light", "launcher"].into_iter().filter_map(theme));
    looks.push(("uk", locale(Locale::Ukrainian)));
    looks.push(("tr", locale(Locale::Turkish)));
    looks
}

async fn shoot(stage: &Stage, camera: &Camera, tab: &Entity<ModsTab>, suffix: &str) -> Result<()> {
    let on = |f: &dyn Fn(&mut ModsTab, &mut Window, &mut Context<ModsTab>)| {
        stage.update(|window, cx| tab.update(cx, |tab, cx| f(tab, window, cx)))
    };
    let press = |press: Press| on(&move |tab, window, cx| tab.press(press, window, cx));
    let picture = |name: &str| format!("mods-tab/{name}{suffix}.png");

    camera.take(stage, &picture("list")).await?;
    // The ⋯ of the first row.
    let menu = stage.update(|window, _| {
        let rem = window.rem_size();
        let width = window.viewport_size().width;
        point(width - rems(4.9) * rem, rems(17.6) * rem)
    })?;
    stage.press(menu, 1)?;
    stage.draw()?;
    camera.take(stage, &picture("menu")).await?;
    stage.press(super::actions::CORNER, 1)?;
    stage.draw()?;

    press(Press::Switch("Sodium"))?;
    camera.take(stage, &picture("turn-off")).await?;
    stage.close_dialogs().await?;
    on(&|tab, _, cx| tab.drop_switches(cx))?;
    press(Press::Select(&["Sodium", "Lithium"]))?;
    camera.take(stage, &picture("selection")).await?;
    press(Press::Delete(&["Fabric API", "Lithium"]))?;
    camera.take(stage, &picture("delete")).await?;
    stage.close_dialogs().await?;
    on(&|tab, window, cx| {
        tab.back(cx);
        tab.preview_found("own-tweaks-1.2.jar", "Own Tweaks", 3, cx);
        tab.find("tweak", window, cx);
    })?;
    camera.take(stage, &picture("found")).await?;
    on(&|tab, window, cx| tab.find("nothing like it", window, cx))?;
    camera.take(stage, &picture("no-match")).await?;
    on(&|tab, window, cx| {
        tab.preview_found("", "", 0, cx);
        tab.find("", window, cx);
    })?;

    press(Press::ChangeVersion("Sodium"))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &picture("versions")).await?;
    stage.close_dialogs().await?;
    press(Press::WhatsNew("Entity Culling"))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &picture("whats-new")).await?;
    stage.close_dialogs().await?;

    press(Press::Updates)?;
    if suffix.is_empty() {
        stage.draw()?;
        stage.timer(Duration::from_millis(300)).await;
        camera.take_now(stage, &picture("updates-checking"))?;
    }
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &picture("updates")).await?;
    if ["", "-uk"].contains(&suffix) {
        stage.resize_height(1400.)?;
        camera.take(stage, &picture("updates-all")).await?;
        stage.resize(if suffix.is_empty() { WINDOW } else { SMALLEST })?;
    }
    press(Press::News("Sodium"))?;
    stage.timer(NETWORK_SETTLE).await;
    camera.take(stage, &picture("updates-news")).await?;
    press(Press::News("Sodium"))?;
    on(&|tab, _, cx| tab.preview_updating(Some(42), cx))?;
    camera.take(stage, &picture("updating")).await?;
    on(&|tab, _, cx| {
        tab.preview_updating(None, cx);
        tab.back(cx);
    })?;
    camera.take(stage, &picture("list-with-updates")).await
}
