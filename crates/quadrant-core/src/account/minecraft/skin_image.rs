//! The pictures of skins and capes: which ones Minecraft takes, and how a
//! player looks in them from the front and from behind.
//!
//! A picture is read whole before it counts as one, and is written anew from
//! its pixels, so nothing else that was in a file gets to Minecraft with it.

use std::io::Cursor;

use png::{BitDepth, ColorType, Decoder, Encoder, Limits, Transformations};
use serde::{Deserialize, Serialize};

use crate::{Result, error::ErrorCode, fs::sha512_hex};

/// The most a file may have, and what reading one may take. The pixels are
/// 16 KB.
pub const MAX_FILE: usize = 1024 * 1024;

const WIDTH: u32 = 64;
const HEIGHT: u32 = 64;
/// Skins from before Minecraft 1.8, whose left arm and leg are the right ones
/// mirrored, and every cape.
const HALF_HEIGHT: u32 = 32;

/// How wide the arms are that a skin was made for.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SkinModel {
    /// Four pixels.
    #[default]
    Classic,
    /// Three pixels.
    Slim,
}

impl SkinModel {
    /// The name that Minecraft's services take, in any case.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Slim => "slim",
        }
    }
}

/// Pixels of four bytes, red, green, blue and alpha, in rows from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Picture {
    fn blank(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; (width * height * 4) as usize],
        }
    }

    /// Reads a PNG that has one of these heights and the width of every skin.
    fn read(file: &[u8], heights: &[u32]) -> Result<Self> {
        let refused = || anyhow::Error::from(ErrorCode::NotASkin);
        if file.len() > MAX_FILE {
            return Err(refused());
        }
        let mut decoder = Decoder::new_with_limits(Cursor::new(file), Limits { bytes: MAX_FILE });
        decoder
            .set_transformations(Transformations::normalize_to_color8() | Transformations::ALPHA);
        decoder.set_ignore_text_chunk(true);
        decoder.set_ignore_iccp_chunk(true);
        let header = decoder.read_header_info().map_err(|_| refused())?;
        let (width, height) = (header.width, header.height);
        if width != WIDTH || !heights.contains(&height) {
            return Err(refused());
        }
        let mut reader = decoder.read_info().map_err(|_| refused())?;
        // `png` panics at a palette that ends in the middle of a color.
        let palette = reader.info().palette.as_ref();
        if palette.is_some_and(|colors| colors.len() % 3 != 0) {
            return Err(refused());
        }
        let mut bytes = vec![0; reader.output_buffer_size().ok_or_else(refused)?];
        let frame = reader.next_frame(&mut bytes).map_err(|_| refused())?;
        let mut picture = Self::blank(width, height);
        // What an animated file shows first can be smaller than the file says.
        if (frame.width, frame.height) != (width, height) {
            return Err(refused());
        }
        for (index, pixel) in picture.pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let read: [u8; 4] = match frame.color_type {
                ColorType::Rgba => bytes[index * 4..][..4].try_into()?,
                ColorType::GrayscaleAlpha => {
                    let (gray, alpha) = (bytes[index * 2], bytes[index * 2 + 1]);
                    [gray, gray, gray, alpha]
                }
                _ => return Err(refused()),
            };
            // Programs, Minecraft's own among them, keep different colors where
            // nothing is seen of them.
            if read[3] != 0 {
                pixel.copy_from_slice(&read);
            }
        }
        Ok(picture)
    }

    /// As the PNG that is kept and sent.
    pub fn to_png(&self) -> Result<Vec<u8>> {
        let mut file = Vec::new();
        let mut encoder = Encoder::new(&mut file, self.width, self.height);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        encoder.write_header()?.write_image_data(&self.pixels)?;
        Ok(file)
    }

    fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * self.width + x) * 4) as usize;
        self.pixels[at..][..4]
            .try_into()
            .expect("a pixel has four bytes")
    }

    fn area(&self, (x, y, width, height): Area) -> impl Iterator<Item = [u8; 4]> {
        (y..y + height).flat_map(move |y| (x..x + width).map(move |x| self.pixel(x, y)))
    }

    /// Draws the `area` of `from` at `x` and `y`. The skin itself hides what is
    /// behind it even where it says otherwise, as in the game, and what is worn
    /// over it doesn't.
    fn draw(&mut self, from: &Picture, area: Area, (x, y): (u32, u32), how: Drawn) {
        let (left, top, width, height) = area;
        for row in 0..height {
            for column in 0..width {
                let source = if how.mirrored {
                    width - 1 - column
                } else {
                    column
                };
                let [red, green, blue, alpha] = from.pixel(left + source, top + row);
                let at = (((y + row) * self.width + x + column) * 4) as usize;
                let below = &mut self.pixels[at..][..4];
                let alpha = if how.over { u32::from(alpha) } else { 255 };
                for (below, above) in below.iter_mut().zip([red, green, blue, 255]) {
                    let mixed = u32::from(above) * alpha + u32::from(*below) * (255 - alpha);
                    *below = (mixed / 255) as u8;
                }
            }
        }
    }
}

/// Left, top, width and height.
type Area = (u32, u32, u32, u32);

#[derive(Clone, Copy)]
struct Drawn {
    over: bool,
    mirrored: bool,
}

/// From where a player is looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Front,
    Back,
}

/// A player's head is this wide and high.
pub const HEAD: u32 = 8;
/// And the whole player.
pub const FIGURE: (u32, u32) = (16, 32);

/// A picture that Minecraft takes as a skin.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinImage(Picture);

impl SkinImage {
    /// Fails with [`ErrorCode::NotASkin`] unless `file` is a PNG of 64 by 64
    /// pixels, or 64 by 32 as before Minecraft 1.8.
    pub fn read(file: &[u8]) -> Result<Self> {
        Picture::read(file, &[HEIGHT, HALF_HEIGHT]).map(Self)
    }

    pub fn to_png(&self) -> Result<Vec<u8>> {
        self.0.to_png()
    }

    /// The same for a picture that looks the same.
    pub(super) fn fingerprint(&self) -> String {
        sha512_hex(&self.0.pixels)
    }

    /// What the skin was most likely drawn for: for slim arms nothing is where
    /// the fourth pixel of the right one would be.
    pub fn guessed_model(&self) -> SkinModel {
        let is_slim =
            self.0.height == HEIGHT && self.0.area((54, 20, 2, 12)).all(|[.., alpha]| alpha == 0);
        if is_slim {
            SkinModel::Slim
        } else {
            SkinModel::Classic
        }
    }

    /// The face with what is worn over it.
    pub fn head(&self) -> Picture {
        let mut head = Picture::blank(HEAD, HEAD);
        self.draw_head(&mut head, (0, 0), Side::Front);
        head
    }

    fn draw_head(&self, on: &mut Picture, at: (u32, u32), side: Side) {
        let left = match side {
            Side::Front => 8,
            Side::Back => 24,
        };
        on.draw(&self.0, (left, 8, HEAD, HEAD), at, SKIN);
        // Old skins filled what is over the head without meaning it, and the
        // game leaves it out unless some of it is clear.
        let mut hat = self.0.area((32, 0, 32, 16));
        if self.0.height == HEIGHT || hat.any(|[.., alpha]| alpha < 128) {
            on.draw(&self.0, (left + 32, 8, HEAD, HEAD), at, OVER);
        }
    }

    /// The whole player, [`FIGURE`] pixels, with the cape when seen from behind.
    pub fn figure(&self, model: SkinModel, side: Side, cape: Option<&CapeImage>) -> Picture {
        let mut figure = Picture::blank(FIGURE.0, FIGURE.1);
        let skin = &self.0;
        let is_whole = skin.height == HEIGHT;
        self.draw_head(&mut figure, (4, 0), side);

        let arm = match model {
            SkinModel::Classic => 4,
            SkinModel::Slim => 3,
        };
        // On the picture's left is the player's right, from behind the left.
        let (body, right_arm, right_leg, left_arm, left_leg) = match side {
            Side::Front => (20, 44, 4, 36, 20),
            Side::Back => (32, 48 + arm, 12, 40 + arm, 28),
        };
        let (right_arm_at, right_leg_at, left_arm_at, left_leg_at) = match side {
            Side::Front => (4 - arm, 4, 12, 8),
            Side::Back => (12, 8, 4 - arm, 4),
        };
        let mut draw = |area: Area, at, how| figure.draw(skin, area, at, how);
        // Each area with how far below it is what is worn over it.
        draw((body, 20, 8, 12), (4, 8), SKIN);
        draw((right_arm, 20, arm, 12), (right_arm_at, 8), SKIN);
        draw((right_leg, 20, 4, 12), (right_leg_at, 20), SKIN);
        if is_whole {
            draw((left_arm, 52, arm, 12), (left_arm_at, 8), SKIN);
            draw((left_leg, 52, 4, 12), (left_leg_at, 20), SKIN);
            draw((body, 36, 8, 12), (4, 8), OVER);
            draw((right_arm, 36, arm, 12), (right_arm_at, 8), OVER);
            draw((right_leg, 36, 4, 12), (right_leg_at, 20), OVER);
            draw((left_arm + 16, 52, arm, 12), (left_arm_at, 8), OVER);
            draw((left_leg - 16, 52, 4, 12), (left_leg_at, 20), OVER);
        } else {
            let mirrored = Drawn {
                mirrored: true,
                ..SKIN
            };
            draw((right_arm, 20, arm, 12), (left_arm_at, 8), mirrored);
            draw((right_leg, 20, 4, 12), (left_leg_at, 20), mirrored);
        }
        if let (Side::Back, Some(CapeImage(cape))) = (side, cape) {
            figure.draw(cape, (1, 1, 10, 16), (3, 8), OVER);
        }
        figure
    }
}

const SKIN: Drawn = Drawn {
    over: false,
    mirrored: false,
};
const OVER: Drawn = Drawn {
    over: true,
    mirrored: false,
};

/// The picture of a cape.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapeImage(Picture);

impl CapeImage {
    pub fn read(file: &[u8]) -> Result<Self> {
        Picture::read(file, &[HALF_HEIGHT]).map(Self)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A PNG of these measures whose pixels are what `color` says.
    pub fn png(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut picture = Picture::blank(width, height);
        for y in 0..height {
            for x in 0..width {
                let at = ((y * width + x) * 4) as usize;
                picture.pixels[at..][..4].copy_from_slice(&color(x, y));
            }
        }
        picture.to_png().unwrap()
    }

    /// Tells every pixel from every other.
    fn by_place(x: u32, y: u32) -> [u8; 4] {
        [x as u8, y as u8, 7, 255]
    }

    fn is_refused(file: &[u8]) -> bool {
        let error = SkinImage::read(file).unwrap_err();
        error.downcast_ref() == Some(&ErrorCode::NotASkin)
    }

    #[test]
    fn only_a_whole_png_of_a_skins_size_is_a_skin() {
        for height in [64, 32] {
            let file = png(64, height, by_place);
            let skin = SkinImage::read(&file).unwrap();
            assert_eq!(skin.0.pixel(63, 31), [63, 31, 7, 255]);
            assert_eq!(SkinImage::read(&skin.to_png().unwrap()).unwrap(), skin);
        }
        for (width, height) in [(64, 65), (32, 64), (128, 128), (64, 16)] {
            assert!(is_refused(&png(width, height, by_place)));
        }
        let file = png(64, 64, by_place);
        assert!(is_refused(&file[..file.len() / 2]), "cut short");
        assert!(is_refused(b"GIF89a"));
        assert!(is_refused(b""));
        let mut padded = file;
        padded.resize(MAX_FILE + 1, 0);
        assert!(is_refused(&padded));
    }

    #[test]
    fn a_palette_that_ends_within_a_color_is_refused() {
        let indexed = |palette: usize| {
            let mut file = Vec::new();
            let mut encoder = Encoder::new(&mut file, 64, 64);
            encoder.set_color(ColorType::Indexed);
            encoder.set_depth(BitDepth::Eight);
            encoder.set_palette(vec![9; palette]);
            encoder
                .write_header()
                .unwrap()
                .write_image_data(&[0; 64 * 64])
                .unwrap();
            file
        };
        assert!(SkinImage::read(&indexed(48)).is_ok());
        for palette in [47, 49] {
            assert!(is_refused(&indexed(palette)), "{palette} bytes");
        }
    }

    #[test]
    fn a_picture_that_says_to_be_huge_is_refused_before_it_is_read() {
        let mut file = png(64, 64, by_place);
        // The width in the header, whose checksum isn't right then either.
        file[16..20].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(is_refused(&file));
    }

    #[test]
    fn nothing_but_the_pixels_is_sent() {
        let picture = Picture::blank(64, 64);
        let mut file = Vec::new();
        let mut encoder = Encoder::new(&mut file, 64, 64);
        encoder.set_color(ColorType::Rgba);
        encoder.set_depth(BitDepth::Eight);
        let (key, text) = ("Author".to_string(), "Somebody".to_string());
        encoder.add_text_chunk(key, text).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&picture.pixels).unwrap();
        writer.finish().unwrap();
        let has_author = |file: &[u8]| file.windows(8).any(|part| part == b"Somebody");
        assert!(has_author(&file));
        let skin = SkinImage::read(&file).unwrap();
        assert!(!has_author(&skin.to_png().unwrap()));
    }

    #[test]
    fn colors_nobody_sees_dont_make_another_skin() {
        let skin = |clear: u8| {
            SkinImage::read(&png(64, 64, |x, _| match x {
                0 => [clear, clear, clear, 0],
                _ => [1, 2, 3, 255],
            }))
            .unwrap()
        };
        assert_eq!(skin(0), skin(200));
    }

    #[test]
    fn slim_arms_are_told_by_what_is_left_empty() {
        let slim = png(64, 64, |x, y| match (x, y) {
            (54..=55, 20..=31) => [0; 4],
            _ => [1, 2, 3, 255],
        });
        let model = |file: &[u8]| SkinImage::read(file).unwrap().guessed_model();
        assert_eq!(model(&slim), SkinModel::Slim);
        assert_eq!(model(&png(64, 64, by_place)), SkinModel::Classic);
        assert_eq!(model(&png(64, 32, |_, _| [0; 4])), SkinModel::Classic);
    }

    /// A skin with nothing worn over it.
    fn plain(height: u32) -> SkinImage {
        let file = png(64, height, |x, y| match (x, y) {
            (32.., 0..=15) | (_, 32..=47) | (0..=15 | 48.., 48..) => [0; 4],
            _ => by_place(x, y),
        });
        SkinImage::read(&file).unwrap()
    }

    #[test]
    fn a_figure_takes_each_part_from_its_place() {
        let at = |skin: &SkinImage, model, side, x, y| {
            let [red, green, ..] = skin.figure(model, side, None).pixel(x, y);
            (red, green)
        };
        use {Side::*, SkinModel::*};
        let skin = plain(64);
        // The face, the body, both arms and both legs, each at its left end.
        for (x, y, from) in [
            (4, 0, (8, 8)),
            (4, 8, (20, 20)),
            (0, 8, (44, 20)),
            (12, 8, (36, 52)),
            (4, 20, (4, 20)),
            (8, 20, (20, 52)),
        ] {
            assert_eq!(at(&skin, Classic, Front, x, y), from, "front {x} {y}");
        }
        for (x, y, from) in [
            (4, 0, (24, 8)),
            (4, 8, (32, 20)),
            (0, 8, (44, 52)),
            (12, 8, (52, 20)),
            (4, 20, (28, 52)),
            (8, 20, (12, 20)),
        ] {
            assert_eq!(at(&skin, Classic, Back, x, y), from, "back {x} {y}");
        }
        assert_eq!(at(&skin, Slim, Front, 1, 8), (44, 20));
        assert_eq!(at(&skin, Slim, Back, 12, 8), (51, 20));
        assert_eq!(at(&skin, Slim, Back, 1, 8), (43, 52));
        let slim = skin.figure(Slim, Front, None);
        assert_eq!([slim.pixel(0, 8), slim.pixel(15, 8)], [[0; 4]; 2]);

        // An old skin's left is its right, mirrored.
        let old = plain(32);
        assert_eq!(at(&old, Classic, Front, 12, 8), (47, 20));
        assert_eq!(at(&old, Classic, Front, 11, 20), (4, 20));
    }

    #[test]
    fn what_is_worn_over_the_skin_is_seen() {
        let red = [255, 0, 0, 255];
        let hat = png(64, 64, |x, y| match (x, y) {
            (40..=47, 8..=11) => red,
            (32.., 0..=15) => [0; 4],
            _ => by_place(x, y),
        });
        let head = SkinImage::read(&hat).unwrap().head();
        assert_eq!(head.pixel(0, 0), red);
        assert_eq!(head.pixel(0, 4), [8, 12, 7, 255]);

        // An old skin that fills all of it has none.
        let filled = SkinImage::read(&png(64, 32, by_place)).unwrap();
        assert_eq!(filled.head().pixel(0, 0), [8, 8, 7, 255]);
    }

    #[test]
    fn a_cape_is_seen_from_behind() {
        let cape = CapeImage::read(&png(64, 32, |_, _| [9, 9, 9, 255])).unwrap();
        let skin = plain(64);
        let seen = |side| {
            skin.figure(SkinModel::Classic, side, Some(&cape))
                .pixel(5, 10)
        };
        assert_eq!(seen(Side::Back), [9, 9, 9, 255]);
        assert_ne!(seen(Side::Front), [9, 9, 9, 255]);
        assert!(CapeImage::read(&png(64, 64, by_place)).is_err());
    }
}
