//! Worlds, data packs and screenshots made up for tests and pictures.

use std::{
    path::{Path, PathBuf},
    time::SystemTime,
};

use anyhow::Result;
use chrono::{DateTime, Utc};
use image::{Rgb, RgbImage, imageops::FilterType};

/// What a `level.dat` says.
pub struct Level<'a> {
    pub name: &'a str,
    /// Survival, creative, adventure or spectator.
    pub mode: i32,
    /// Peaceful to hard.
    pub difficulty: i8,
    pub hardcore: bool,
    pub played: DateTime<Utc>,
    pub version: &'a str,
}

/// Makes the world `folder` in this game's folder.
pub fn make_world(game: &Path, folder: &str, level: &Level) -> Result<PathBuf> {
    let world = game.join("saves").join(folder);
    std::fs::create_dir_all(&world)?;
    std::fs::write(world.join("level.dat"), level.bytes())?;
    Ok(world)
}

impl Level<'_> {
    /// As NBT, which names each value after its type.
    fn bytes(&self) -> Vec<u8> {
        const COMPOUND: u8 = 10;
        let string = |text: &str| [&(text.len() as u16).to_be_bytes(), text.as_bytes()].concat();
        let named =
            |kind: u8, name: &str, value: &[u8]| [&[kind], &string(name)[..], value].concat();
        let version = [&named(8, "Name", &string(self.version))[..], &[0]].concat();
        let data = [
            named(8, "LevelName", &string(self.name)),
            named(3, "GameType", &self.mode.to_be_bytes()),
            named(1, "Difficulty", &self.difficulty.to_be_bytes()),
            named(1, "hardcore", &[self.hardcore.into()]),
            named(
                4,
                "LastPlayed",
                &self.played.timestamp_millis().to_be_bytes(),
            ),
            named(COMPOUND, "Version", &version),
            vec![0],
        ];
        let root = named(COMPOUND, "Data", &data.concat());
        [named(COMPOUND, "", &root), vec![0]].concat()
    }
}

/// Draws hills under a sun, which `seed` places, as the picture `file`.
pub fn draw(file: &Path, size: (u32, u32), seed: u32) -> Result<()> {
    const SKIES: [[u8; 3]; 5] = [
        [104, 166, 209],
        [212, 140, 108],
        [42, 30, 105],
        [106, 148, 212],
        [62, 32, 100],
    ];
    const GRASS: [u8; 3] = [48, 116, 56];
    const EARTH: [u8; 3] = [98, 72, 48];
    let (width, height) = (32, 32 * size.1 / size.0);
    let picture = RgbImage::from_fn(width, height, |x, y| {
        let hill = (x / 2 * 7 + seed * 5 + (x / 2) * (x / 2) * (seed + 3)) % 5;
        let ground = height * 11 / 20 + hill;
        let sun = 6 + seed * 9 % 20;
        Rgb(match () {
            _ if y > ground + 1 => EARTH,
            _ if y > ground => GRASS,
            _ if (sun..sun + 3).contains(&x) && (2..5).contains(&y) => [252, 226, 138],
            _ => SKIES[seed as usize % SKIES.len()],
        })
    });
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let nearest = FilterType::Nearest;
    Ok(image::imageops::resize(&picture, size.0, size.1, nearest).save(file)?)
}

/// Makes a screenshot of this game as Minecraft names them.
pub fn take(game: &Path, at: DateTime<Utc>, seed: u32) -> Result<String> {
    let local = at.with_timezone(&chrono::Local);
    let name = format!("{}.png", local.format("%Y-%m-%d_%H.%M.%S"));
    let file = game.join("screenshots").join(&name);
    draw(&file, (640, 360), seed)?;
    std::fs::File::options()
        .write(true)
        .open(&file)?
        .set_modified(SystemTime::from(at))?;
    Ok(name)
}
