//! The Log tab and what tells of a crash, over the files of games that were
//! never played. Until an entry's page has the tab, it stands in a window of
//! its own that is laid out like that page.

use std::{
    io::Write as _,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::{Context as _, Result};
use chrono::{DateTime, Local, TimeDelta, Utc};
use gpui::{
    AnyView, AppContext as _, Context, Entity, FontWeight, IntoElement, KeyDownEvent, KeyUpEvent,
    Keystroke, ParentElement as _, PlatformInput, Render, Styled as _, Window, div, px, size,
};
use gpui_component::{Root, h_flex, v_flex};
use quadrant_core::{
    events::{HostEvent, InstanceChange, InstanceEvent, PlayingAs, RunningGame},
    launcher::logs,
};
use quadrant_host::{
    QuadrantHost,
    launcher::{InstanceState, LAST_RUN},
};

use super::{Camera, Stage, WINDOW, instances::on_host, settings::apply};
use crate::{
    app, color_theme,
    events::HostEvents,
    game_crash::{self, CrashId, CrashNote, Place},
    i18n::{Locale, t},
    instances::Instances,
    pages::entry_tabs::log::LogTab,
    prefs::Prefs,
    snackbar, theme,
};

const PACK: &str = "Alpha Pack";
const REPORT: &str = "crash-2026-12-28_12.04.10-client.txt";

const LOG: &str = "\
[TIME:07] [main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.16.9
[TIME:07] [main/INFO]: Loading 3 mods: iris 1.8.0, lithium 0.13.0, sodium 0.6.0
[TIME:08] [main/WARN]: Mod 'iris' recommends sodium 0.7.x, which is missing
[TIME:09] [Render thread/DEBUG]: Created: 1024x512x4 minecraft:textures/atlas/blocks.png-atlas
[TIME:10] [Render thread/INFO]: Setting user: Alex
[TIME:12] [Render thread/INFO]: OpenAL initialized on device Built-in Audio Analog Stereo
[TIME:20] [Server thread/INFO]: Starting integrated minecraft server version 1.21.1
[TIME:21] [Server thread/INFO]: Preparing start region for dimension minecraft:overworld
[TIME:24] [Server thread/INFO]: Alex joined the game
[TIME:40] [Render thread/ERROR]: Failed to compile shader composite1
net.irisshaders.iris.gl.shader.ShaderCompileException: composite1.fsh: 0:12: 'shadowtex0' : undeclared identifier
\tat net.irisshaders.iris.gl.shader.GlShader.create(GlShader.java:58)
\tat net.irisshaders.iris.pipeline.ProgramBuilder.build(ProgramBuilder.java:91)
[TIME:41] [Render thread/INFO]: Crash report saved to: #@!@# crash-2026-12-28_12.04.10-client.txt
";

const NAMES_IRIS: &str = "\
---- Minecraft Crash Report ----
// Daisy, daisy...

Time: 2026-12-28 12:04:10
Description: Rendering overlay

java.lang.IllegalStateException: Failed to compile shader composite1
\tat net.irisshaders.iris.gl.shader.GlShader.create(GlShader.java:58)
\tat net.irisshaders.iris.pipeline.ProgramBuilder.build(ProgramBuilder.java:91)

-- System Details --
Details:
\tMinecraft Version: 1.21.1
\tOperating System: Linux (amd64)
\tJava Version: 21.0.5, Eclipse Adoptium
\tSuspected Mods: Iris Shaders (iris), Version: 1.8.0
";

/// Logs of games that crashed for a reason that is told in them.
const CAUSES: [(&str, &str); 6] = [
    (
        "java",
        "java.lang.UnsupportedClassVersionError: a/B has been compiled by a more recent version of \
         the Java Runtime (class file version 65.0), this version of the Java Runtime only \
         recognizes class file versions up to 61.0",
    ),
    (
        "missing",
        "Incompatible mods found!\n\
         \t - Mod 'Iris Shaders' (iris) 1.8 requires version 0.6 of mod 'Sodium' (sodium), which is missing!\n\
         \t - Mod 'Iris Shaders' (iris) 1.8 requires any version of fabric-api, which is missing!\n\
         \t - Mod 'Iris Shaders' (iris) 1.8 requires version 1.21.4 of 'Minecraft' (minecraft), but only the wrong version is present: 1.21.1!\n\
         \t - Mod 'Lithium' (lithium) 0.13 requires version 0.17 of mod 'Fabric Loader' (fabricloader), but only the wrong version is present: 0.16.9!",
    ),
    (
        "both",
        "Incompatible mods found!\n\
         \t - Mod 'Iris Shaders' (iris) 1.8 is incompatible with any version of mod 'Lithium' (lithium), but a matching version is present: 0.13.0!",
    ),
    ("memory", "java.lang.OutOfMemoryError: Java heap space"),
    ("driver", "# C  [libnvidia-glcore.so.550.1+0x1]"),
    ("unknown", "[TIME:07] [main/INFO]: Loading Minecraft 1.21.1"),
];

/// The folders of an instance.
#[derive(Clone)]
struct Files {
    game: PathBuf,
    run: PathBuf,
    mods: PathBuf,
    data: PathBuf,
}

impl Files {
    /// As a game leaves them that crashed just now.
    fn crashed(&self, log: &str, report: Option<&str>) -> Result<()> {
        let end = Utc::now();
        write(&self.run.join("output.log"), &at(log, end), end)?;
        let file = self.game.join("crash-reports").join(REPORT);
        match report {
            Some(report) => write(&file, report, end),
            None if file.exists() => Ok(std::fs::remove_file(file)?),
            None => Ok(()),
        }
    }

    fn older_runs(&self) -> Result<()> {
        let logs = self.game.join("logs");
        for (hours, minutes, name) in [
            (15, 47, "2026-12-30-2.log"),
            (21, 8, "2026-12-30-1.log"),
            (90, 188, "2026-12-27-1.log"),
        ] {
            let end = Utc::now() - TimeDelta::hours(hours);
            let begun = end - TimeDelta::minutes(minutes);
            let text = at(LOG, begun).replace("Crash report saved", "Stopping! Nothing saved");
            let last = end.with_timezone(&Local).format("%H:%M");
            let text = format!("{text}[{last}:03] [Render thread/INFO]: Stopping!\n");
            write(&logs.join(name), &text, end)?;
        }
        Ok(())
    }

    fn recordings(&self) -> Result<()> {
        for (hours, megabytes) in [(1, 84), (30, 212)] {
            let path = self.run.join(format!("recordings/{hours}.jfr"));
            write(&path, "", Utc::now())?;
            let file = std::fs::File::options().write(true).open(&path)?;
            file.set_len(megabytes << 20)?;
            file.set_modified(SystemTime::now() - Duration::from_secs(hours * 3600))?;
        }
        Ok(())
    }

    /// More logs than the list shows at once.
    fn shared(&self) -> Result<()> {
        let logs = (0..12).map(|nth: i64| {
            let created = Utc::now() - TimeDelta::hours(nth * 13);
            serde_json::json!({
                "id": format!("AbC{nth}"),
                "url": format!("https://mclo.gs/AbC{nth}"),
                "token": "",
                "created": created,
                "expires": null,
                "instance": "Alpha-Pack",
                "instanceName": match nth {
                    2 => "All the Mods with friends, the server that starts anew every winter",
                    _ => PACK,
                },
                "run": LAST_RUN,
            })
        });
        let logs = serde_json::Value::from_iter(logs);
        write(
            &self.data.join("shared-logs.json"),
            &logs.to_string(),
            Utc::now(),
        )
    }

    /// A jar that says it is the mod `id`, in place of what the sandbox has.
    fn jar(&self, id: &str, name: &str, needs: &str) -> Result<()> {
        let mut jar =
            zip::ZipWriter::new(std::fs::File::create(self.mods.join(format!("{id}.jar")))?);
        jar.start_file::<_, ()>("fabric.mod.json", Default::default())?;
        let about = format!(
            r#"{{"schemaVersion":1,"id":"{id}","version":"1.8.0","name":"{name}","depends":{{"{needs}":"*"}}}}"#
        );
        jar.write_all(about.as_bytes())?;
        jar.finish()?;
        Ok(())
    }
}

/// `log` with the minutes of `time`.
fn at(log: &str, time: DateTime<Utc>) -> String {
    let time = time.with_timezone(&Local).format("%H:%M");
    log.replace("TIME", &time.to_string())
}

fn write(path: &Path, text: &str, modified: DateTime<Utc>) -> Result<()> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(path, text)?;
    let file = std::fs::File::options().write(true).open(path)?;
    Ok(file.set_modified(modified.into())?)
}

async fn make(host: QuadrantHost) -> Result<(String, Files)> {
    let launcher = host.launcher();
    let instance = launcher.new_for_modpack(PACK)?;
    let id = instance.id().to_string();
    let game = launcher.game_folder(&id)?;
    let data = game.ancestors().nth(3).context("the data folder")?;
    let files = Files {
        run: game.with_file_name("run"),
        mods: game.join("mods"),
        data: data.to_path_buf(),
        game,
    };
    Ok((id, files))
}

/// Everything around the tab or the crash that isn't the slice's own.
struct Around {
    view: AnyView,
    is_list: bool,
}

impl Render for Around {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let picture = div().size(px(48.)).rounded(px(14.)).bg(p.control);
        let words = |under: &'static str| {
            v_flex()
                .child(div().text_xl().font_weight(FontWeight::BOLD).child(PACK))
                .child(div().text_sm().text_color(p.text_muted).child(under))
        };
        let page = match self.is_list {
            true => v_flex().p_4().child(
                v_flex()
                    .p_5()
                    .gap_4()
                    .rounded(theme::radius_card())
                    .bg(p.page)
                    .border_2()
                    .border_color(p.text_danger)
                    .child(
                        h_flex()
                            .gap_4()
                            .child(picture)
                            .child(words("Crashed a minute ago")),
                    )
                    .child(self.view.clone()),
            ),
            false => {
                let head = h_flex()
                    .p_4()
                    .gap_4()
                    .rounded(theme::radius_card())
                    .bg(p.surface)
                    .child(picture)
                    .child(words("Fabric · 1.21.1 · 3 mods"));
                let tabs = ["mods", "tabLog"].map(|tab| {
                    div()
                        .px_4()
                        .py_2()
                        .rounded(theme::radius_pill())
                        .bg(if tab == "mods" { p.control } else { p.primary })
                        .font_weight(FontWeight::BOLD)
                        .text_sm()
                        .child(t(tab))
                });
                v_flex()
                    .size_full()
                    .p_4()
                    .gap_3()
                    .child(head)
                    .child(h_flex().gap_2().children(tabs))
                    .child(div().flex_1().min_h_0().child(self.view.clone()))
            }
        };
        div()
            .size_full()
            // As much as the rail and the title bar take.
            .pl(px(68.))
            .pt(px(60.))
            .text_color(p.text)
            .font_family(theme::text_family())
            .child(page)
            .child(snackbar::view(cx))
    }
}

/// Puts `view` in the window, where the app was.
fn stand(stage: &Stage, view: AnyView, is_list: bool) -> Result<()> {
    stage.update(|window, cx| {
        window.replace_root(cx, |window, cx| {
            let around = cx.new(|_| Around { view, is_list });
            Root::new(around, window, cx)
        });
    })
}

fn emit(stage: &Stage, id: &str, change: InstanceChange) -> Result<()> {
    let event = InstanceEvent {
        instance: id.to_string(),
        change,
    };
    stage.update(|_, cx| {
        let events = HostEvents::global(cx);
        cx.update_entity(&events, |_, cx| cx.emit(HostEvent::Instance(event)));
    })
}

fn press_keys(stage: &Stage, keys: &'static str) -> Result<()> {
    for key in keys.split(' ') {
        let keystroke = Keystroke::parse(key)?;
        let down = KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: false,
            prefer_character_input: false,
        };
        for event in [
            PlatformInput::KeyDown(down),
            PlatformInput::KeyUp(KeyUpEvent { keystroke }),
        ] {
            stage.update(|window, cx| window.dispatch_event(event, cx))?;
        }
        stage.draw()?;
    }
    Ok(())
}

/// Nothing yet, then a game that prints, then a log that can't be read.
async fn empty(stage: &Stage, camera: &Camera, id: &str, files: &Files) -> Result<()> {
    let tab = open(stage, id)?;
    camera.take(stage, "log-tab-empty.png").await?;
    let mut infos = on_host(stage, |host| async move { host.launcher().list() }).await?;
    for info in &mut infos.instances {
        info.state = InstanceState::Running {
            game: RunningGame {
                started: Utc::now(),
                player: PlayingAs::Demo,
                minecraft_version: "1.21.1".into(),
                loader: None,
                java: 21,
            },
        };
    }
    stage.update(|_, cx| {
        Instances::global(cx).update(cx, |instances, cx| instances.preview(infos, cx))
    })?;
    stage.update(|_, cx| tab.update(cx, |tab, cx| tab.preview_run(LAST_RUN, cx)))?;
    stage.timer(Duration::from_secs(1)).await;
    let log = at(&LOG.repeat(4), Utc::now());
    write(&files.run.join("output.log"), &log, Utc::now())?;
    let lines = logs::lines(&log);
    emit(stage, id, InstanceChange::Printed(lines.into()))?;
    camera.take(stage, "log-tab-running.png").await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    stage.update(|_, cx| tab.update(cx, |tab, cx| tab.preview_run("gone.log", cx)))?;
    camera.take(stage, "log-tab-error.png").await
}

fn open(stage: &Stage, id: &str) -> Result<Entity<LogTab>> {
    let id = id.to_string();
    let tab = stage.update(|window, cx| cx.new(|cx| LogTab::new(id, window, cx)))?;
    stand(stage, tab.clone().into(), false)?;
    Ok(tab)
}

/// The tab of a game that crashed, all its dialogs, and the crash in a list.
async fn states(
    stage: &Stage,
    camera: &Camera,
    id: &str,
    files: &Files,
    suffix: &str,
) -> Result<()> {
    let picture = |part: &str| format!("log-tab-{part}{suffix}.png");
    files.crashed(&LOG.repeat(3), Some(NAMES_IRIS))?;
    // Another game is the last one now.
    forget(stage, id)?;
    let tab = open(stage, id)?;
    let on_tab = |f: fn(&mut LogTab, &mut Window, &mut Context<LogTab>)| {
        stage.update(|window, cx| tab.update(cx, |tab, cx| f(tab, window, cx)))
    };
    camera.take(stage, &picture("crashed")).await?;
    on_tab(|tab, window, cx| tab.preview_search("iris", window, cx))?;
    camera.take(stage, &picture("search")).await?;
    on_tab(|tab, window, cx| {
        tab.preview_search("", window, cx);
        tab.preview_errors(cx);
    })?;
    camera.take(stage, &picture("errors")).await?;
    on_tab(|tab, _, cx| tab.preview_run("2026-12-27-1.log", cx))?;
    camera.take(stage, &picture("older")).await?;
    on_tab(|tab, _, cx| {
        tab.preview_errors(cx);
        tab.preview_run(REPORT, cx);
    })?;
    camera.take(stage, &picture("report")).await?;
    on_tab(|tab, _, cx| tab.preview_run(LAST_RUN, cx))?;
    stage.timer(Duration::from_secs(1)).await;

    // The picker is before the search, which has the focus.
    stage.draw()?;
    press_keys(stage, "shift-tab enter")?;
    camera.take(stage, &picture("runs")).await?;
    press_keys(stage, "escape")?;

    on_tab(|tab, window, cx| tab.preview_share(window, cx))?;
    camera.take(stage, &picture("share")).await?;
    press_keys(stage, "tab enter")?;
    camera.take(stage, &picture("share-text")).await?;
    stage.close_dialogs().await?;
    on_tab(|tab, window, cx| tab.preview_shared(window, cx))?;
    camera.take(stage, &picture("shared")).await?;
    stage.close_dialogs().await?;
    on_tab(|tab, window, cx| tab.preview_recordings(window, cx))?;
    camera.take(stage, &picture("recordings")).await?;
    stage.close_dialogs().await?;

    on_tab(|tab, _, cx| tab.preview_link(cx))?;
    camera.take(stage, &picture("link")).await?;

    stage.update(|_, cx| game_crash::tell(id.to_string(), PACK.to_string(), cx))?;
    in_list(stage, id)?;
    camera.take(stage, &picture("list")).await?;
    // The first button opens the log, the one after it turns the mod off.
    press_keys(stage, "tab tab enter")?;
    camera.take(stage, &picture("needed-by")).await?;
    stage.close_dialogs().await?;
    // The message goes before the next picture.
    stage.timer(Duration::from_secs(12)).await;
    stage.draw()
}

/// The last game's crash where the instance stands in a list.
fn in_list(stage: &Stage, id: &str) -> Result<()> {
    let note = stage.update(|window, cx| {
        // It was on something that the picture before had.
        window.blur(cx);
        CrashNote::new(CrashId::last(id), Place::List, cx)
    })?;
    stand(stage, note.into(), true)
}

/// Has what is known of the last game forgotten.
fn forget(stage: &Stage, id: &str) -> Result<()> {
    let game = RunningGame {
        started: Utc::now(),
        player: PlayingAs::Demo,
        minecraft_version: "1.21.1".into(),
        loader: None,
        java: 21,
    };
    emit(stage, id, InstanceChange::Started(game))
}

/// What else a crash can come from, each with its own buttons.
async fn causes(stage: &Stage, camera: &Camera, id: &str, files: &Files) -> Result<()> {
    for (name, log) in CAUSES {
        files.crashed(log, None)?;
        forget(stage, id)?;
        in_list(stage, id)?;
        camera
            .take(stage, &format!("log-tab-cause-{name}.png"))
            .await?;
    }
    Ok(())
}

pub async fn tab(stage: &Stage, camera: &Camera) -> Result<()> {
    let app = stage.update(|window, cx| app::in_window(window, cx))?;
    let app = app.context("the window has no app")?;
    let (id, files) = on_host(stage, make).await?;
    stage.update(|_, cx| Instances::changed(cx))?;
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;

    empty(stage, camera, &id, &files).await?;
    files.jar("iris", "Iris Shaders", "minecraft")?;
    files.jar("lithium", "Lithium", "iris")?;
    files.older_runs()?;
    files.recordings()?;
    files.shared()?;
    states(stage, camera, &id, &files, "").await?;
    causes(stage, camera, &id, &files).await?;

    let themes = color_theme::built_in().iter();
    let themes = themes.filter(|theme| ["light", "launcher"].contains(&theme.id.as_str()));
    let themes = themes.map(|theme| {
        let prefs = Prefs {
            color_theme: theme.id.clone(),
            ..base.clone()
        };
        (theme.id.as_str(), prefs)
    });
    let languages = [("uk", Locale::Ukrainian), ("tr", Locale::Turkish)].map(|(name, locale)| {
        let prefs = Prefs {
            locale,
            ..base.clone()
        };
        (name, prefs)
    });
    stage.resize(size(px(800.), px(600.)))?;
    for (name, prefs) in themes.chain(languages) {
        apply(stage, prefs)?;
        states(stage, camera, &id, &files, &format!("-{name}")).await?;
    }
    stage.resize(WINDOW)?;
    apply(stage, base)?;

    stage.update(|window, cx| {
        window.replace_root(cx, |window, cx| Root::new(app, window, cx));
    })?;
    on_host(
        stage,
        |host| async move { host.launcher().delete(&id).await },
    )
    .await?;
    stage.update(|_, cx| Instances::changed(cx))
}
