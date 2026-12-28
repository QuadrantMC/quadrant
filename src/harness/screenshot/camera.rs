use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use anyhow::{Context as _, Result, ensure};

use super::{SETTLE, Stage, in_private_session};
use crate::motion;

/// Takes the pictures, each at a path of its own under one folder.
pub struct Camera {
    dir: PathBuf,
}

impl Camera {
    pub fn new(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    /// Saves the window at rest, once what was just asked for has arrived.
    pub async fn take(&self, stage: &Stage, name: &str) -> Result<()> {
        stage.timer(SETTLE).await;
        // An animation starts at the first frame that shows it, and this
        // window draws only here: one frame starts it, the picture is taken
        // at rest.
        stage.park_pointer()?;
        stage.draw()?;
        stage
            .timer(motion::longest() + Duration::from_millis(50))
            .await;
        self.take_now(stage, name)
    }

    /// Draws and saves a frame at once, for a moment within an animation.
    pub fn take_now(&self, stage: &Stage, name: &str) -> Result<()> {
        let path = self.dir.join(name);
        std::fs::create_dir_all(path.parent().context("a picture without a folder")?)?;
        if in_private_session() {
            ask_compositor(&path)?;
        } else {
            // The window is hidden, so the platform never asks it for frames;
            // each picture draws one itself.
            let image = stage.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                window.render_to_image()
            })??;
            image.save(&path)?;
        }
        println!("{}", path.display());
        Ok(())
    }

    /// Makes a change, draws its first frame, then saves frames about `at_ms`
    /// milliseconds after it.
    pub async fn timeline(
        &self,
        stage: &Stage,
        name: &str,
        change: impl FnOnce(&Stage) -> Result<()>,
        at_ms: &[u64],
    ) -> Result<()> {
        change(stage)?;
        stage.draw()?;
        let started = Instant::now();
        for &ms in at_ms {
            // Waits at least a moment, so tasks the change started (a page
            // leaving after its own animation) get to run as they would.
            let wait = Duration::from_millis(ms)
                .checked_sub(started.elapsed())
                .unwrap_or(Duration::from_millis(1));
            stage.timer(wait).await;
            // The frames views asked for, which the hidden window never gets:
            // a grid following its new width, an animation's next step.
            stage.update(|window, cx| window.simulate_next_frame(cx))?;
            self.take_now(stage, &format!("{name}-{ms}ms.png"))?;
        }
        Ok(())
    }

    /// Makes a change, draws its first frame, saves the next one, part way
    /// through the transition, then saves it at rest.
    pub async fn transition(
        &self,
        stage: &Stage,
        name: &str,
        change: impl FnOnce(&Stage) -> Result<()>,
    ) -> Result<()> {
        change(stage)?;
        stage.draw()?;
        self.take_now(stage, &format!("{name}-mid.png"))?;
        stage.timer(SETTLE).await;
        self.take_now(stage, &format!("{name}-rest.png"))
    }
}

/// gpui can't render a scene to an image on Linux, so the private session's
/// compositor is asked for the window instead.
fn ask_compositor(path: &Path) -> Result<()> {
    let status = std::process::Command::new("spectacle")
        .args([
            "--background",
            "--nonotify",
            "--activewindow",
            "--no-shadow",
        ])
        .arg("--output")
        .arg(path)
        .status()
        .context("spectacle did not start")?;
    ensure!(status.success(), "spectacle took no picture");
    // 722 pixels at 1.75 end half a pixel into the last row.
    let picture = image::open(path)?;
    let height = if picture.height() == 1264 {
        1263
    } else {
        picture.height()
    };
    picture
        .crop_imm(0, 0, picture.width(), height)
        .into_rgb8()
        .save(path)?;
    Ok(())
}
