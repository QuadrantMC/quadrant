//! Pictures of the user's own that are icons. Quadrant keeps a small copy of
//! each, named after what is in it, so the file that was picked can go, and
//! entries with the same picture share one.

use std::{
    io::Cursor,
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::Context as _;
use image::{
    DynamicImage, ImageDecoder as _, ImageFormat, ImageReader, Limits,
    imageops::FilterType::{Nearest, Triangle},
};

use crate::{
    Result,
    error::ErrorCode,
    fs::{sha512_hex, write_file_atomically},
};

/// The folder in Quadrant's data folder that they are in.
pub const FOLDER: &str = "icons";
/// The width and height of a copy.
const SIDE: u32 = 256;
/// Up to this a picture is taken for one drawn dot by dot, which stay sharp.
const DOTS: u32 = 64;
/// The most a picture may have to be opened, in the file and unpacked.
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_UNPACKED: u64 = 256 * 1024 * 1024;
const MAX_SIDE: u32 = 20_000;
const KEPT_UNUSED: Duration = Duration::from_secs(24 * 60 * 60);
const HASH: usize = 64;
const ENDING: &str = ".png";

/// Whether [`keep`] could have named a file like this. Nothing else is one, so
/// a name from the settings never leads out of the folder.
pub fn is_picture_name(name: &str) -> bool {
    let hash = name.strip_suffix(ENDING).unwrap_or_default();
    let is_hex = |c: char| matches!(c, '0'..='9' | 'a'..='f');
    hash.len() == HASH && hash.chars().all(is_hex)
}

/// Keeps the middle of the picture at `path` as an icon in `folder` and returns
/// the name of the copy. This takes a moment and the memory of the picture.
pub fn keep(folder: &Path, path: &Path) -> Result<String> {
    let picture = open(path).context(ErrorCode::ScreenshotUnreadable)?;
    let mut png = Cursor::new(Vec::new());
    square(picture).write_to(&mut png, ImageFormat::Png)?;
    let png = png.into_inner();
    let name = format!("{}{ENDING}", &sha512_hex(&png)[..HASH]);
    std::fs::create_dir_all(folder)?;
    // Also when it is there: it is new then, and `prune` leaves it alone.
    write_file_atomically(&folder.join(&name), png)?;
    Ok(name)
}

fn open(path: &Path) -> Result<DynamicImage> {
    anyhow::ensure!(path.metadata()?.is_file(), "it is no file");
    anyhow::ensure!(path.metadata()?.len() <= MAX_FILE, "the file is too large");
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_UNPACKED);
    // Files are often called something else than they are.
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    anyhow::ensure!(
        decoder.total_bytes() <= MAX_UNPACKED,
        "the picture is too large"
    );
    // A phone says how it was held.
    let orientation = decoder.orientation()?;
    let mut picture = DynamicImage::from_decoder(decoder)?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

fn square(picture: DynamicImage) -> DynamicImage {
    let side = picture.width().min(picture.height());
    let filter = if side <= DOTS { Nearest } else { Triangle };
    let picture = picture.resize_to_fill(SIDE, SIDE, filter);
    DynamicImage::ImageRgba8(picture.to_rgba8())
}

/// Deletes the pictures in `folder` that `is_used` knows nothing of, unless they
/// are from today: one that was kept just now may not be in the settings yet.
pub fn prune(folder: &Path, is_used: impl Fn(&str) -> bool) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let made = entry.metadata().and_then(|metadata| metadata.modified());
        let is_old = made.is_ok_and(|made| made.elapsed().is_ok_and(|age| age > KEPT_UNUSED));
        if is_picture_name(&name)
            && is_old
            && !is_used(&name)
            && let Err(error) = std::fs::remove_file(entry.path())
        {
            log::warn!("Couldn't delete an icon that nothing has: {error}");
        }
    }
}

/// Where the picture called `name` is.
pub fn path(folder: &Path, name: &str) -> Option<PathBuf> {
    is_picture_name(name).then(|| folder.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::user_facing;
    use image::{Rgba, RgbaImage};

    fn save(folder: &Path, name: &str, picture: RgbaImage) -> PathBuf {
        let path = folder.join(name);
        DynamicImage::ImageRgba8(picture)
            .save_with_format(&path, ImageFormat::Png)
            .unwrap();
        path
    }

    #[test]
    fn a_picture_is_kept_as_a_small_square_that_outlives_it() {
        let dir = tempfile::tempdir().unwrap();
        let icons = dir.path().join(FOLDER);
        // A blue stripe in the middle of a wide red one.
        let wide = RgbaImage::from_fn(900, 300, |x, _| match x {
            300..600 => Rgba([0, 0, 255, 255]),
            _ => Rgba([255, 0, 0, 255]),
        });
        // Its name says that it is something else.
        let picked = save(dir.path(), "picked.jpg", wide.clone());
        let name = keep(&icons, &picked).unwrap();
        assert!(is_picture_name(&name), "{name}");
        std::fs::remove_file(&picked).unwrap();

        let kept = image::open(path(&icons, &name).unwrap()).unwrap();
        assert_eq!((kept.width(), kept.height()), (SIDE, SIDE));
        let kept = kept.to_rgba8();
        assert_eq!(kept[(128, 128)], Rgba([0, 0, 255, 255]));
        assert_eq!(kept[(2, 2)], Rgba([0, 0, 255, 255]), "only the middle");

        let again = save(dir.path(), "again.png", wide);
        assert_eq!(keep(&icons, &again).unwrap(), name);
        assert_eq!(std::fs::read_dir(&icons).unwrap().count(), 1);
    }

    #[test]
    fn a_picture_drawn_in_dots_stays_sharp() {
        let dir = tempfile::tempdir().unwrap();
        let dots = RgbaImage::from_fn(2, 2, |x, y| Rgba([255 * ((x + y) % 2) as u8, 0, 0, 255]));
        let name = keep(dir.path(), &save(dir.path(), "dots.png", dots)).unwrap();
        let kept = image::open(dir.path().join(name)).unwrap().to_rgba8();
        let red = |x: u32, y: u32| kept[(x, y)][0];
        assert_eq!([red(127, 0), red(128, 0), red(255, 255)], [0, 255, 0]);
    }

    #[test]
    fn what_is_no_picture_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("text.png");
        std::fs::write(&text, "no picture").unwrap();
        for path in [text, dir.path().to_path_buf(), dir.path().join("gone.png")] {
            let error = keep(&dir.path().join(FOLDER), &path).unwrap_err();
            assert_eq!(
                user_facing(error).to_string(),
                "errorScreenshotUnreadable",
                "{path:?}"
            );
        }
        assert!(!dir.path().join(FOLDER).exists());
        // Says it is larger than any that is opened.
        let mut png = std::fs::read(save(dir.path(), "a.png", RgbaImage::new(1, 1))).unwrap();
        png[16..20].copy_from_slice(&40_000_u32.to_be_bytes());
        let huge = dir.path().join("huge.png");
        std::fs::write(&huge, png).unwrap();
        keep(&dir.path().join(FOLDER), &huge).unwrap_err();
    }

    #[test]
    fn only_what_nothing_shows_is_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let (used, unused) = (format!("{}.png", "a".repeat(64)), "b".repeat(64) + ".png");
        let new = format!("{}.png", "c".repeat(64));
        for name in [&used, &unused, &"mine.png".to_string(), &new] {
            let file = std::fs::File::create(dir.path().join(name)).unwrap();
            if *name != new {
                file.set_modified(std::time::UNIX_EPOCH).unwrap();
            }
        }
        prune(dir.path(), |name| name == used);
        assert!(dir.path().join(&used).exists() && dir.path().join("mine.png").exists());
        assert!(!dir.path().join(&unused).exists());
        assert!(dir.path().join(&new).exists());
        prune(&dir.path().join("nowhere"), |_| false);
        for name in ["../a.png", "a.png", &"A".repeat(64), ""] {
            assert_eq!(path(dir.path(), name), None);
        }
    }
}
