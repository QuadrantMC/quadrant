//! The first-run introduction, and the one about friends.

use anyhow::{Result, ensure};

use super::{Camera, Stage};
use crate::{oobe, social};

pub async fn pages(stage: &Stage, camera: &Camera) -> Result<()> {
    shoot(stage, camera, false, "introduction").await?;
    if stage.update(|_, cx| social::is_shown(cx))? {
        shoot(stage, camera, true, "introduction/friends").await?;
    }
    stage.update(|_, cx| oobe::preview_clear(cx))?;
    Ok(())
}

async fn shoot(stage: &Stage, camera: &Camera, friends: bool, prefix: &str) -> Result<()> {
    let count = stage.update(|_, cx| oobe::preview_len(friends, cx))?;
    ensure!(count > 0, "the introduction has no cards");
    for step in 0..count {
        stage.update(|_, cx| oobe::preview(friends, step, cx))?;
        camera
            .take(stage, &format!("{prefix}-{}.png", step + 1))
            .await?;
    }
    Ok(())
}
