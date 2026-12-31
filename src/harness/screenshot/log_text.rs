//! The widget that shows a log, in a dialog, over lines made up for it.

use anyhow::Result;
use gpui::{
    AppContext as _, Entity, ParentElement as _, PlatformInput, Styled as _, div, point, px,
};
use quadrant_core::launcher::logs;

use super::{Camera, Stage, settings::apply};
use crate::{color_theme, dialog::Ask, prefs::Prefs, widgets::LogText};

const LOG: &str = "\
[12:01:07] [main/INFO]: Loading Minecraft 1.21.1 with Fabric Loader 0.16.9
[12:01:08] [main/WARN]: Mod 'iris' recommends sodium 0.7.x, which is missing
[12:01:09] [Render thread/DEBUG]: Created: 1024x512 blocks.png-atlas
[12:04:10] [Render thread/ERROR]: Failed to compile shader composite1
net.irisshaders.iris.gl.shader.ShaderCompileException: composite1.fsh
\tat net.irisshaders.iris.gl.shader.GlShader.create(GlShader.java:58)
\tat net.irisshaders.iris.pipeline.ProgramBuilder.build(ProgramBuilder.java:91)
printed past the log
[12:04:11] [Render thread/INFO]: Crash report saved";

pub async fn log(stage: &Stage, camera: &Camera) -> Result<()> {
    let base = stage.update(|_, cx| Prefs::global(cx).clone())?;
    for theme in color_theme::built_in() {
        apply(
            stage,
            Prefs {
                color_theme: theme.id.clone(),
                ..base.clone()
            },
        )?;
        let log = open(stage)?;
        let picture = |part| format!("log-{}{part}.png", theme.id.as_str());
        stage.update(|_, cx| {
            log.update(cx, |log, cx| {
                log.search("iris", cx);
                log.go_to_match(true, cx);
            })
        })?;
        camera.take(stage, &picture("")).await?;
        select(stage)?;
        camera.take(stage, &picture("-selected")).await?;
        stage.close_dialogs().await?;
    }
    apply(stage, base)
}

fn open(stage: &Stage) -> Result<Entity<LogText>> {
    stage.update(|window, cx| {
        let log = cx.new(|cx| {
            let mut log = LogText::new(cx);
            log.show(logs::lines(LOG), cx);
            log
        });
        let shown = log.clone();
        Ask::new("latest.log", "OK").open(
            move |_, _| div().h(px(320.)).child(shown.clone()),
            |_, _| {},
            window,
            cx,
        );
        log
    })
}

/// Drags over the lines, from the third one to the seventh.
fn select(stage: &Stage) -> Result<()> {
    let size = stage.update(|window, _| window.viewport_size())?;
    let middle = point(size.width / 2., size.height / 2.);
    let (from, to) = (
        middle - point(px(120.), px(150.)),
        middle + point(px(80.), px(-70.)),
    );
    stage.button_down(from, 1)?;
    stage.update(|window, cx| {
        let moved = gpui::MouseMoveEvent {
            position: to,
            pressed_button: Some(gpui::MouseButton::Left),
            modifiers: gpui::Modifiers::default(),
        };
        window.dispatch_event(PlatformInput::MouseMove(moved), cx);
    })?;
    stage.button_up(to, 1)
}
