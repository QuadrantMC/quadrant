//! Pictures on the clipboard. GPUI puts them there on Windows and macOS, and
//! on Linux only text.

use std::path::PathBuf;

use anyhow::Result;
use gpui::{App, AppContext as _, Task};

/// Copies the PNG `file`. The answer comes once other programs can paste it.
#[cfg(all(target_os = "linux", not(test)))]
pub fn copy_picture(file: PathBuf, cx: &App) -> Task<Result<()>> {
    use std::sync::Mutex;

    use arboard::{Clipboard, ImageData};

    /// Other programs get the picture from this for as long as it is here.
    static CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);

    cx.background_spawn(async move {
        let picture = crate::local_images::open(&file, None)?;
        let (width, height) = (picture.width() as usize, picture.height() as usize);
        let picture = ImageData {
            width,
            height,
            bytes: picture.into_raw().into(),
        };
        let mut clipboard = CLIPBOARD.lock().unwrap_or_else(|held| held.into_inner());
        let clipboard = match &mut *clipboard {
            Some(clipboard) => clipboard,
            none => none.insert(Clipboard::new()?),
        };
        Ok(clipboard.set_image(picture)?)
    })
}

/// Copies the PNG `file`.
#[cfg(any(not(target_os = "linux"), test))]
pub fn copy_picture(file: PathBuf, cx: &App) -> Task<Result<()>> {
    use gpui::{ClipboardItem, Image, ImageFormat};

    let bytes = cx.background_spawn(async move { std::fs::read(file) });
    cx.spawn(async move |cx| {
        let picture = Image::from_bytes(ImageFormat::Png, bytes.await?);
        cx.update(|cx| cx.write_to_clipboard(ClipboardItem::new_image(&picture)));
        Ok(())
    })
}
