//! The screenshots of a game folder, and small pictures of them for lists.
//!
//! The small ones are in Quadrant's cache folder and never beside the user's
//! own. Each is named after what it was made from, so a changed screenshot gets
//! a new one.

use std::{
    io::{Cursor, ErrorKind, Read as _},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use anyhow::Context as _;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, Utc};
use image::{ImageFormat, ImageReader, Limits, codecs::jpeg::JpegEncoder};
use serde::Serialize;

use super::png;
use crate::{
    Result,
    cache::cache_dir,
    error::ErrorCode,
    fs::{Hashes, is_single_path_component, write_file_atomically},
    recently_deleted::{DeletedFiles, DeletedFrom, DeletedKind},
};

pub const FOLDER: &str = "screenshots";
/// The longer side of a thumbnail.
const THUMBNAIL: u32 = 480;
const THUMBNAILS: &str = "thumbnails";
const THUMBNAILS_KEPT: Duration = Duration::from_secs(60 * 24 * 60 * 60);
/// The most a screenshot may have to be opened, in the file and unpacked. One of
/// an 8K screen has half of that.
const MAX_FILE: u64 = 256 * 1024 * 1024;
const MAX_UNPACKED: u64 = 256 * 1024 * 1024;
const MAX_SIDE: u32 = 20_000;

#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Screenshot {
    pub file_name: String,
    pub path: PathBuf,
    pub taken: DateTime<Utc>,
    /// In bytes.
    pub size: u64,
    /// Width and height, unless it isn't really a PNG.
    pub dimensions: Option<(u32, u32)>,
}

/// What was taken on one day of this computer's calendar.
#[derive(Serialize, Debug, Clone, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenshotDay {
    pub day: NaiveDate,
    pub screenshots: Vec<Screenshot>,
}

/// The screenshots of `game_folder`, the newest first.
pub fn list(game_folder: &Path) -> Vec<ScreenshotDay> {
    let entries = std::fs::read_dir(game_folder.join(FOLDER));
    let mut screenshots: Vec<_> = entries
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| describe(entry.path()))
        .collect();
    screenshots.sort_by(|a, b| (b.taken, &b.file_name).cmp(&(a.taken, &a.file_name)));
    let mut days: Vec<ScreenshotDay> = Vec::new();
    for screenshot in screenshots {
        let day = screenshot.taken.with_timezone(&Local).date_naive();
        match days.last_mut() {
            Some(last) if last.day == day => last.screenshots.push(screenshot),
            _ => days.push(ScreenshotDay {
                day,
                screenshots: vec![screenshot],
            }),
        }
    }
    days
}

fn describe(path: PathBuf) -> Option<Screenshot> {
    let file_name = path.file_name()?.to_str()?.to_string();
    let metadata = path.metadata().ok()?;
    if !is_png(&file_name) || !metadata.is_file() {
        return None;
    }
    let mut header = [0; png::HEADER];
    let read = std::fs::File::open(&path).and_then(|mut file| file.read_exact(&mut header));
    let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    Some(Screenshot {
        taken: time_of(&file_name).unwrap_or_else(|| modified.into()),
        size: metadata.len(),
        dimensions: read.ok().and_then(|()| png::size_of(&header)),
        file_name,
        path,
    })
}

fn is_png(file_name: &str) -> bool {
    !file_name.starts_with('.') && file_name.to_ascii_lowercase().ends_with(".png")
}

/// The time in a name as the game gives it, such as `2026-12-31_23.59.59_1.png`.
/// Unlike the file's own it stays when the file is copied.
fn time_of(file_name: &str) -> Option<DateTime<Utc>> {
    let time = file_name.get(..19)?;
    let time = NaiveDateTime::parse_from_str(time, "%Y-%m-%d_%H.%M.%S").ok()?;
    Some(time.and_local_timezone(Local).earliest()?.to_utc())
}

fn find(game_folder: &Path, file_name: &str) -> Result<PathBuf> {
    let path = game_folder.join(FOLDER).join(file_name);
    if !is_single_path_component(file_name) || !is_png(file_name) || !path.is_file() {
        return Err(ErrorCode::ScreenshotMissing.into());
    }
    Ok(path)
}

/// A picture of the screenshot whose longer side has 480 pixels, which is made
/// the first time. This takes a moment and the memory of the whole screenshot,
/// so only a few at a time.
pub fn thumbnail(game_folder: &Path, file_name: &str) -> Result<PathBuf> {
    let path = find(game_folder, file_name)?;
    let metadata = path.metadata()?;
    let modified = metadata.modified()?.duration_since(SystemTime::UNIX_EPOCH);
    let modified = modified.unwrap_or_default().as_nanos();
    let what = format!("{}\n{}\n{modified}", path.display(), metadata.len());
    let folder = cache_dir().join(THUMBNAILS);
    let thumbnail = folder.join(format!("{}.jpg", Hashes::of(what.as_bytes()).sha1));
    if thumbnail.is_file() {
        return Ok(thumbnail);
    }
    if metadata.len() > MAX_FILE {
        return Err(ErrorCode::ScreenshotUnreadable.into());
    }
    let picture = shrink(&path).context(ErrorCode::ScreenshotUnreadable)?;
    std::fs::create_dir_all(&folder)?;
    write_file_atomically(&thumbnail, picture)?;
    Ok(thumbnail)
}

fn shrink(path: &Path) -> Result<Vec<u8>> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_UNPACKED);
    let mut reader = ImageReader::open(path)?;
    // Whatever else a file is, it isn't a screenshot.
    reader.set_format(ImageFormat::Png);
    reader.limits(limits);
    let mut picture = reader.decode()?;
    if picture.width().max(picture.height()) > THUMBNAIL {
        picture = picture.thumbnail(THUMBNAIL, THUMBNAIL);
    }
    let mut jpeg = Cursor::new(Vec::new());
    picture
        .to_rgb8()
        .write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, 85))?;
    Ok(jpeg.into_inner())
}

/// Moves screenshots to what was recently deleted. One that is gone already is
/// left out, and one that can't go is among the failed.
pub fn delete(
    game_folder: &Path,
    file_names: &[String],
    from: &DeletedFrom,
) -> Result<DeletedFiles> {
    if !file_names.iter().all(|name| is_single_path_component(name)) {
        return Err(ErrorCode::InvalidRequest.into());
    }
    let there = file_names.iter();
    let there: Vec<_> = there
        .filter_map(|name| find(game_folder, name).ok())
        .collect();
    Ok(from.put_files(DeletedKind::Screenshot, &there))
}

/// Deletes the thumbnails that were made long ago. They are made again when
/// somebody looks.
pub fn prune_thumbnails() -> Result<()> {
    let entries = match std::fs::read_dir(cache_dir().join(THUMBNAILS)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries.flatten() {
        let made = entry.metadata().and_then(|metadata| metadata.modified());
        let is_old = made.is_ok_and(|made| made.elapsed().is_ok_and(|age| age > THUMBNAILS_KEPT));
        if is_old {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        error::user_facing, recently_deleted::RecentlyDeleted, test_support::set_cache_dir,
    };
    use image::{Rgba, RgbaImage};

    fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
        user_facing(result.unwrap_err()).to_string()
    }

    fn take(game: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        let folder = game.join(FOLDER);
        std::fs::create_dir_all(&folder).unwrap();
        let picture = RgbaImage::from_pixel(width, height, Rgba([200, 30, 30, 255]));
        picture.save(folder.join(name)).unwrap();
        folder.join(name)
    }

    #[test]
    fn screenshots_are_listed_by_day() {
        let game = tempfile::tempdir().unwrap();
        assert!(list(game.path()).is_empty());
        for name in [
            "2026-12-30_23.59.59.png",
            "2026-12-31_00.00.00.png",
            "2026-12-31_00.00.00_1.png",
        ] {
            take(game.path(), name, 32, 20);
        }
        let folder = game.path().join(FOLDER);
        std::fs::write(folder.join("of a mod.PNG"), "no picture").unwrap();
        std::fs::write(folder.join("notes.txt"), "").unwrap();
        std::fs::create_dir(folder.join("panorama.png")).unwrap();
        let old = std::fs::File::options()
            .write(true)
            .open(folder.join("of a mod.PNG"))
            .unwrap();
        old.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
            .unwrap();

        let days = list(game.path());
        let names = |day: &ScreenshotDay| -> Vec<String> {
            let screenshots = day.screenshots.iter();
            screenshots.map(|it| it.file_name.clone()).collect()
        };
        assert_eq!(days.len(), 3);
        assert_eq!(days[0].day.to_string(), "2026-12-31");
        assert_eq!(
            names(&days[0]),
            ["2026-12-31_00.00.00_1.png", "2026-12-31_00.00.00.png"]
        );
        assert_eq!(names(&days[1]), ["2026-12-30_23.59.59.png"]);
        assert_eq!(days[1].screenshots[0].dimensions, Some((32, 20)));
        assert_eq!(days[2].day.to_string(), "2001-09-09");
        assert_eq!(days[2].screenshots[0].dimensions, None);
    }

    #[test]
    fn a_thumbnail_is_made_once_and_anew_for_a_changed_screenshot() {
        let _cache = set_cache_dir();
        let game = tempfile::tempdir().unwrap();
        take(game.path(), "a.png", 1920, 1080);
        let first = thumbnail(game.path(), "a.png").unwrap();
        assert!(first.starts_with(cache_dir().join(THUMBNAILS)));
        assert_eq!(image::image_dimensions(&first).unwrap(), (480, 270));
        std::fs::write(&first, "kept").unwrap();
        assert_eq!(thumbnail(game.path(), "a.png").unwrap(), first);
        assert_eq!(std::fs::read(&first).unwrap(), b"kept");

        take(game.path(), "a.png", 100, 60);
        let second = thumbnail(game.path(), "a.png").unwrap();
        assert_ne!(first, second);
        assert_eq!(image::image_dimensions(&second).unwrap(), (100, 60));

        let old = std::fs::File::options().write(true).open(&first).unwrap();
        old.set_modified(SystemTime::now() - THUMBNAILS_KEPT * 2)
            .unwrap();
        prune_thumbnails().unwrap();
        assert!(!first.exists() && second.exists());
    }

    #[test]
    fn what_is_no_screenshot_gets_no_thumbnail() {
        let _cache = set_cache_dir();
        let game = tempfile::tempdir().unwrap();
        let huge = take(game.path(), "huge.png", 8, 8);
        // Says that it has 20,000 times 20,000 pixels.
        let mut raw = std::fs::read(&huge).unwrap();
        raw[16..24].copy_from_slice(&[0, 0, 0x4e, 0x20, 0, 0, 0x4e, 0x20]);
        std::fs::write(&huge, raw).unwrap();
        std::fs::write(game.path().join("secret.png"), "").unwrap();
        assert_eq!(
            code(thumbnail(game.path(), "huge.png")),
            "errorScreenshotUnreadable"
        );
        for name in ["../secret.png", "gone.png", "", "notes.txt"] {
            assert_eq!(code(thumbnail(game.path(), name)), "errorScreenshotMissing");
        }
        assert!(!cache_dir().join(THUMBNAILS).exists());
    }

    #[test]
    fn deleted_screenshots_can_come_back() {
        let game = tempfile::tempdir().unwrap();
        take(game.path(), "a.png", 8, 8);
        let from = DeletedFrom::minecraft(game.path());
        let names = |names: &[&str]| names.iter().map(|it| it.to_string()).collect::<Vec<_>>();
        let escape = delete(game.path(), &names(&["a.png", "../a.png"]), &from);
        assert_eq!(code(escape), "errorInvalidRequest");
        let deleted = delete(game.path(), &names(&["gone.png", "a.png"]), &from).unwrap();
        let deleted = deleted.whole().unwrap();
        assert_eq!(deleted.len(), 1);
        assert!(deleted[0].size > 0);
        assert!(list(game.path()).is_empty());
        let deleted = &deleted[0].id;
        RecentlyDeleted::of(game.path()).restore(deleted).unwrap();
        assert_eq!(list(game.path()).len(), 1);
    }
}
