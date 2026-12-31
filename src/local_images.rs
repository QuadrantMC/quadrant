//! Pictures of this computer that lists show: worlds, servers and screenshots.
//!
//! GPUI's own `img(path)` keeps every picture for good, in its full size, and
//! never reads it again. [`LocalImages`] has those on screen and a few more,
//! as small as they are drawn. The files are from anybody, so their size is
//! bounded.

use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Cursor, Seek},
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Result, ensure};
use gpui::{
    Context, ElementId, IntoElement, ObjectFit, ParentElement as _, RenderImage, RenderOnce,
    SharedString, Styled as _, StyledImage as _, Window, div, img, prelude::FluentBuilder as _,
};
use image::{ImageReader, Limits, RgbaImage};
use smallvec::smallvec;

use crate::{backend::Backend, motion};

/// The most a picture may have, in its file and unpacked. A screenshot of an 8K
/// screen has half of that.
const MAX_BYTES: u64 = 256 << 20;
const MAX_SIDE: u32 = 20_000;

/// How many are read at once.
const AT_ONCE: usize = 3;

/// The picture in `file`, no larger than `within` if that is given.
pub fn open(file: &Path, within: Option<u32>) -> Result<RgbaImage> {
    let file = File::open(file)?;
    ensure!(
        file.metadata()?.len() <= MAX_BYTES,
        "the picture is too large"
    );
    decode(BufReader::new(file), within)
}

fn decode(picture: impl BufRead + Seek, within: Option<u32>) -> Result<RgbaImage> {
    let mut reader = ImageReader::new(picture).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_BYTES);
    reader.limits(limits);
    let picture = reader.decode()?;
    let picture = match within {
        Some(side) if picture.width().max(picture.height()) > side => picture.thumbnail(side, side),
        _ => picture,
    };
    Ok(picture.into_rgba8())
}

/// Where a picture comes from, which also is what it is found by.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    File(PathBuf),
    /// A PNG from a list of servers.
    Icon(Arc<[u8]>),
    /// The small picture of a screenshot.
    Thumbnail {
        instance: String,
        file_name: String,
    },
}

struct Kept {
    image: Option<Arc<RenderImage>>,
    state: State,
    /// The last drawing that asked for it.
    asked: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    /// To be read, for the first time or again.
    Waiting,
    Reading,
    Read,
}

pub struct LocalImages {
    /// How large the longer side of one is at most.
    within: u32,
    /// How many stay when they aren't on screen.
    keep: usize,
    drawing: u64,
    kept: HashMap<Source, Kept>,
}

impl LocalImages {
    pub fn new(within: u32, keep: usize, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            for image in this.kept.drain().filter_map(|(_, kept)| kept.image) {
                cx.drop_image(image, None);
            }
        })
        .detach();
        Self {
            within,
            keep,
            drawing: 0,
            kept: HashMap::new(),
        }
    }

    /// Begins a drawing of the view that shows them. What the last one didn't
    /// ask for is off the screen: it isn't read any more, and is let go of when
    /// there are too many.
    pub fn next_drawing(&mut self, cx: &mut Context<Self>) {
        let last = self.drawing;
        self.drawing += 1;
        let is_gone = |kept: &Kept| kept.asked < last && kept.state != State::Reading;
        self.kept
            .retain(|_, kept| kept.image.is_some() || !is_gone(kept));
        let gone = self.kept.iter().filter(|(_, kept)| is_gone(kept));
        let mut gone: Vec<_> = gone
            .map(|(source, kept)| (kept.asked, source.clone()))
            .collect();
        gone.sort_by_key(|(asked, _)| *asked);
        let excess = self.kept.len().saturating_sub(self.keep);
        for (_, source) in gone.into_iter().take(excess) {
            let image = self.kept.remove(&source).and_then(|kept| kept.image);
            if let Some(image) = image {
                // The window that is being drawn can't be told yet.
                cx.defer(move |cx| cx.drop_image(image, None));
            }
        }
    }

    /// The picture, once it is read. One that can't be is none.
    pub fn get(&mut self, source: &Source, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let drawing = self.drawing;
        let kept = self.kept.entry(source.clone()).or_insert(Kept {
            image: None,
            state: State::Waiting,
            asked: drawing,
        });
        kept.asked = drawing;
        let image = kept.image.clone();
        if kept.state == State::Waiting {
            self.read(source, cx);
        }
        image
    }

    /// Reads all of them again as they are asked for. They stay until then.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        for kept in self.kept.values_mut() {
            if kept.state == State::Read {
                kept.state = State::Waiting;
            }
        }
        cx.notify();
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.kept
            .values()
            .filter(|kept| kept.image.is_some())
            .count()
    }

    fn read(&mut self, source: &Source, cx: &mut Context<Self>) {
        let reading = self.kept.values();
        let reading = reading.filter(|kept| kept.state == State::Reading).count();
        if reading >= AT_ONCE {
            return;
        }
        if let Some(kept) = self.kept.get_mut(source) {
            kept.state = State::Reading;
        }
        let (from, within) = (source.clone(), self.within);
        let task = Backend::global(cx).run(cx, move |host| async move {
            let file = match from {
                Source::Icon(icon) => {
                    return pixels(move || decode(Cursor::new(icon), Some(within))).await;
                }
                Source::File(file) => file,
                Source::Thumbnail {
                    instance,
                    file_name,
                } => host.launcher().thumbnail(&instance, &file_name).await?,
            };
            pixels(move || open(&file, Some(within))).await
        });
        let source = source.clone();
        cx.spawn(async move |this, cx| {
            let image = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(kept) = this.kept.get_mut(&source) else {
                    return;
                };
                kept.state = State::Read;
                let image = image
                    .inspect_err(|error| log::warn!("Can't show the picture {source}: {error:#}"));
                let before = std::mem::replace(&mut kept.image, image.ok());
                if let Some(before) = before {
                    cx.drop_image(before, None);
                }
                // One that waited has its turn when it is asked for again.
                cx.notify();
            });
        })
        .detach();
    }
}

impl std::fmt::Display for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::File(file) => file.display().fmt(f),
            Self::Icon(_) => f.write_str("of a server"),
            Self::Thumbnail { file_name, .. } => file_name.fmt(f),
        }
    }
}

async fn pixels(
    read: impl FnOnce() -> Result<RgbaImage> + Send + 'static,
) -> Result<Arc<RenderImage>> {
    let read = move || {
        let mut picture = read()?;
        // The order in which gpui has them.
        for pixel in picture.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        let frames = smallvec![image::Frame::new(picture)];
        Ok(Arc::new(RenderImage::new(frames)))
    };
    tokio::task::spawn_blocking(read).await?
}

/// A picture that fills its box, whose corners it takes, and fades in once it is
/// there.
#[derive(IntoElement)]
pub struct Filling {
    pub id: SharedString,
    pub image: Option<Arc<RenderImage>>,
    pub corners: gpui::AbsoluteLength,
    pub fit: ObjectFit,
}

impl RenderOnce for Filling {
    fn render(self, window: &mut Window, cx: &mut gpui::App) -> impl IntoElement {
        let id = ElementId::Name(self.id);
        let share = motion::arrived(id, self.image.is_some(), motion::FADE, window, cx);
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .when_some(self.image, |this, image| {
                this.child(
                    // Without a place of its own it would be as high as its width
                    // makes it.
                    img(image)
                        .absolute()
                        .size_full()
                        .rounded(self.corners)
                        .object_fit(self.fit)
                        .opacity(share),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use image::ImageFormat;

    use super::*;
    use crate::{
        pages::entry_tabs::samples::draw,
        test_app::{self, wait_for},
    };

    #[test]
    fn a_picture_is_made_as_small_as_asked_and_a_huge_one_refused() {
        let encoded = |width, height| {
            let mut bytes = Cursor::new(Vec::new());
            let picture = image::GrayImage::new(width, height);
            picture.write_to(&mut bytes, ImageFormat::Png).unwrap();
            bytes.into_inner()
        };
        let size = |width, height, within| {
            let picture = decode(Cursor::new(encoded(width, height)), within)?;
            Ok::<_, anyhow::Error>((picture.width(), picture.height()))
        };
        assert_eq!(size(640, 360, Some(64)).unwrap(), (64, 36));
        assert_eq!(size(64, 64, Some(256)).unwrap(), (64, 64));
        assert_eq!(size(640, 360, None).unwrap(), (640, 360));
        assert!(size(MAX_SIDE + 1, 1, Some(64)).is_err());
        assert!(decode(Cursor::new(b"no picture".to_vec()), Some(64)).is_err());
    }

    /// Draws its pictures from `first` on, two at a time.
    struct Shelf {
        pictures: gpui::Entity<LocalImages>,
        files: Vec<PathBuf>,
        first: usize,
    }

    impl gpui::Render for Shelf {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let shown = &self.files[self.first..self.first + 2];
            self.pictures.update(cx, |pictures, cx| {
                pictures.next_drawing(cx);
                for file in shown {
                    pictures.get(&Source::File(file.clone()), cx);
                }
            });
            div()
        }
    }

    #[gpui::test]
    fn only_pictures_on_screen_and_a_few_more_are_kept(cx: &mut gpui::TestAppContext) {
        use gpui::AppContext as _;

        let dir = tempfile::tempdir().unwrap();
        let files = (0..12).map(|ix| dir.path().join(format!("{ix}.png")));
        let files: Vec<_> = files.collect();
        for file in &files {
            draw(file, (64, 36), 1).unwrap();
        }
        let shown = files.clone();
        let (view, mut cx) = test_app::open(dir.path(), cx, |_, cx| {
            let pictures = cx.new(|cx| LocalImages::new(32, 4, cx));
            cx.observe(&pictures, |_, _, cx| cx.notify()).detach();
            Shelf {
                pictures,
                files: shown,
                first: 0,
            }
        });
        for first in 0..=10 {
            view.update(&mut cx, |view, cx| {
                view.first = first;
                cx.notify();
            });
            let shown = files[first + 1].clone();
            wait_for(&mut cx, "the picture", |cx| {
                view.update(cx, |view, cx| {
                    let pictures = view.pictures.read(cx);
                    let kept = pictures.kept.get(&Source::File(shown.clone()));
                    kept.is_some_and(|kept| kept.image.is_some())
                })
            });
        }
        view.update(&mut cx, |_, cx| cx.notify());
        cx.run_until_parked();
        let (count, first) = view.update(&mut cx, |view, cx| {
            let pictures = view.pictures.read(cx);
            let first = Source::File(files[0].clone());
            (pictures.count(), pictures.kept.contains_key(&first))
        });
        assert!((2..=5).contains(&count) && !first, "{count}");
    }
}
