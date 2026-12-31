//! Skins on the screen. Theirs are a few pixels that have to stay sharp, so
//! they are enlarged before anything smooths them.

use std::sync::Arc;

use gpui::{App, Img, RenderImage, Styled as _, img};
use quadrant_core::account::minecraft::skin_image;
use smallvec::smallvec;

#[derive(Clone)]
pub struct Picture(Arc<RenderImage>);

impl Picture {
    /// `picture` with each of its pixels `scale` pixels wide.
    pub fn new(picture: &skin_image::Picture, scale: u32) -> Self {
        let (width, height) = (picture.width * scale, picture.height * scale);
        let enlarged = image::RgbaImage::from_fn(width, height, |x, y| {
            let at = ((y / scale * picture.width + x / scale) * 4) as usize;
            let [red, green, blue, alpha] = picture.pixels[at..at + 4] else {
                unreachable!("a slice of four");
            };
            // The order in which gpui has them.
            image::Rgba([blue, green, red, alpha])
        });
        Self(Arc::new(RenderImage::new(smallvec![image::Frame::new(
            enlarged
        )])))
    }

    pub fn element(&self) -> Img {
        img(self.0.clone()).flex_none()
    }

    /// Whether this is `other` itself, not one that looks the same.
    #[cfg(test)]
    pub fn is(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }

    /// Frees what the windows keep of it, once nothing shows it any more.
    pub fn forget(self, cx: &mut App) {
        // While a window is being updated it can't be told.
        cx.defer(move |cx| cx.drop_image(self.0, None));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_pixel_is_enlarged_and_keeps_its_color() {
        let two = skin_image::Picture {
            width: 2,
            height: 1,
            pixels: vec![1, 2, 3, 255, 4, 5, 6, 0],
        };
        let picture = Picture::new(&two, 8);
        assert_eq!(picture.0.size(0).width.0, 16);
        let bytes = picture.0.as_bytes(0).unwrap();
        let at = |x: u32| &bytes[x as usize * 4..][..4];
        assert_eq!(at(7), [3, 2, 1, 255]);
        assert_eq!(at(8), [6, 5, 4, 0]);
    }
}
