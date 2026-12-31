//! The pictures of skins and capes: which ones Minecraft takes, and how a
//! player looks in them from the front and from behind.
//!
//! A picture is read whole before it counts as one, and is written anew from
//! its pixels, so nothing else that was in a file gets to Minecraft with it.

use std::{borrow::Cow, io::Cursor};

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

    fn set(&mut self, x: u32, y: u32, color: [u8; 4]) {
        let at = ((y * self.width + x) * 4) as usize;
        self.pixels[at..][..4].copy_from_slice(&color);
    }

    fn clear(&mut self, (x, y, width, height): Area) {
        for y in y..y + height {
            for x in x..x + width {
                self.set(x, y, [0; 4]);
            }
        }
    }

    /// Makes the other arm or leg of the one at `from`. An arm or a leg is a
    /// box whose sides are four pixels wide. The two that end it stand above the
    /// second and the third of the four around it, and the outer side of one
    /// limb is the inner side of the other.
    fn copy_limb(&mut self, from: (u32, u32), to: (u32, u32)) {
        const SIDES: [(u32, u32, u32, u32); 6] = [
            (4, 4, 0, 4),
            (8, 8, 0, 4),
            (0, 8, 4, 12),
            (4, 4, 4, 12),
            (8, 0, 4, 12),
            (12, 12, 4, 12),
        ];
        for (left, to_left, top, height) in SIDES {
            for y in top..top + height {
                for x in 0..4 {
                    let color = self.pixel(from.0 + left + x, from.1 + y);
                    self.set(to.0 + to_left + 3 - x, to.1 + y, color);
                }
            }
        }
    }

    fn draw_head(&mut self, skin: &Picture, at: (u32, u32), side: Side) {
        let left = match side {
            Side::Front => 8,
            Side::Back => 24,
        };
        self.draw(skin, (left, 8, HEAD, HEAD), at, Drawn::Skin);
        self.draw(skin, (left + 32, 8, HEAD, HEAD), at, Drawn::Over);
    }

    /// Draws the `area` of `from` at `x` and `y`. The skin itself hides what is
    /// behind it even where it says otherwise, as in the game, and what is worn
    /// over it doesn't.
    fn draw(&mut self, from: &Picture, area: Area, (x, y): (u32, u32), how: Drawn) {
        let (left, top, width, height) = area;
        for row in 0..height {
            for column in 0..width {
                let [red, green, blue, alpha] = from.pixel(left + column, top + row);
                let at = (((y + row) * self.width + x + column) * 4) as usize;
                let below = &mut self.pixels[at..][..4];
                let alpha = match how {
                    Drawn::Skin => 255,
                    Drawn::Over => u32::from(alpha),
                };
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
enum Drawn {
    Skin,
    /// Worn over it.
    Over,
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

    /// The skin as one of today, which the game turns an old one into before it
    /// draws it. The left arm and leg of an old one are the right ones, each of
    /// their sides mirrored.
    fn whole(&self) -> Cow<'_, Picture> {
        let old = &self.0;
        if old.height == HEIGHT {
            return Cow::Borrowed(old);
        }
        let mut whole = Picture::blank(WIDTH, HEIGHT);
        whole.pixels[..old.pixels.len()].copy_from_slice(&old.pixels);
        for (from, to) in [((0, 16), (16, 48)), ((40, 16), (32, 48))] {
            whole.copy_limb(from, to);
        }
        // Old skins filled what is over the head without meaning it, so it only
        // counts if some of their right half is clear.
        if old.area((32, 0, 32, 32)).all(|[.., alpha]| alpha >= 128) {
            whole.clear((32, 0, 32, 16));
        }
        Cow::Owned(whole)
    }

    /// The face with what is worn over it.
    pub fn head(&self) -> Picture {
        let mut head = Picture::blank(HEAD, HEAD);
        head.draw_head(&self.whole(), (0, 0), Side::Front);
        head
    }

    /// The whole player, [`FIGURE`] pixels, with the cape when seen from behind.
    pub fn figure(&self, model: SkinModel, side: Side, cape: Option<&CapeImage>) -> Picture {
        let mut figure = Picture::blank(FIGURE.0, FIGURE.1);
        let skin = &*self.whole();
        figure.draw_head(skin, (4, 0), side);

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
        // Each part with where the skin has what is worn over it.
        for (area, worn, at) in [
            ((body, 20, 8, 12), (body, 36), (4, 8)),
            ((right_arm, 20, arm, 12), (right_arm, 36), (right_arm_at, 8)),
            ((right_leg, 20, 4, 12), (right_leg, 36), (right_leg_at, 20)),
            (
                (left_arm, 52, arm, 12),
                (left_arm + 16, 52),
                (left_arm_at, 8),
            ),
            (
                (left_leg, 52, 4, 12),
                (left_leg - 16, 52),
                (left_leg_at, 20),
            ),
        ] {
            let (_, _, width, height) = area;
            figure.draw(skin, area, at, Drawn::Skin);
            figure.draw(skin, (worn.0, worn.1, width, height), at, Drawn::Over);
        }
        if let (Side::Back, Some(CapeImage(cape))) = (side, cape) {
            figure.draw(cape, (1, 1, 10, 16), (3, 8), Drawn::Over);
        }
        figure
    }
}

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
    use image::DynamicImage;

    use super::*;

    /// A PNG of these measures whose pixels are what `color` says.
    pub fn png(width: u32, height: u32, color: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let mut picture = Picture::blank(width, height);
        for y in 0..height {
            for x in 0..width {
                picture.set(x, y, color(x, y));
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
    fn a_skin_can_have_any_kind_of_pixels() {
        let skins = [
            DynamicImage::new_luma8(64, 64),
            DynamicImage::new_luma_a16(64, 64),
            DynamicImage::new_rgb8(64, 64),
            DynamicImage::new_rgba16(64, 64),
        ];
        for skin in skins {
            let mut file = Cursor::new(Vec::new());
            skin.write_to(&mut file, image::ImageFormat::Png).unwrap();
            let read = SkinImage::read(file.get_ref()).unwrap();
            let expected = [0, 0, 0, if skin.color().has_alpha() { 0 } else { 255 }];
            assert_eq!(read.0.pixel(5, 5), expected);
        }
    }

    /// The pixels are the skin's id at the account, so the API has to read the
    /// same ones.
    #[test]
    fn a_color_of_16_bits_is_cut_to_8_as_the_api_does() {
        let color = image::Rgba([0x12ff, 0x7f80, 0xff00, 0xfeff]);
        let deep = image::ImageBuffer::from_pixel(64, 64, color);
        let mut file = Cursor::new(Vec::new());
        let deep = DynamicImage::ImageRgba16(deep);
        deep.write_to(&mut file, image::ImageFormat::Png).unwrap();
        let read = SkinImage::read(file.get_ref()).unwrap();
        assert_eq!(read.0.pixel(5, 5), [0x12, 0x7f, 0xff, 0xfe]);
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

    /// Fails unless `part` of the figure is, pixel for pixel, the area of the
    /// skin that starts at `left` and `top`.
    #[track_caller]
    fn shows(figure: &Picture, part: Area, (left, top): (u8, u8)) {
        let (_, _, width, _) = part;
        let expected = |at: usize| {
            let (x, y) = (at as u32 % width, at as u32 / width);
            by_place(u32::from(left) + x, u32::from(top) + y)
        };
        for (at, pixel) in figure.area(part).enumerate() {
            assert_eq!(pixel, expected(at), "{part:?}, pixel {at}");
        }
    }

    #[test]
    fn everything_worn_over_the_skin_is_taken_from_its_place() {
        use {Side::*, SkinModel::*};
        let skin = SkinImage::read(&png(64, 64, by_place)).unwrap();
        // The hat, the jacket, both sleeves and both trouser legs.
        let front = skin.figure(Classic, Front, None);
        shows(&front, (4, 0, 8, 8), (40, 8));
        shows(&front, (4, 8, 8, 12), (20, 36));
        shows(&front, (0, 8, 4, 12), (44, 36));
        shows(&front, (12, 8, 4, 12), (52, 52));
        shows(&front, (4, 20, 4, 12), (4, 36));
        shows(&front, (8, 20, 4, 12), (4, 52));
        let back = skin.figure(Classic, Back, None);
        shows(&back, (4, 0, 8, 8), (56, 8));
        shows(&back, (4, 8, 8, 12), (32, 36));
        shows(&back, (12, 8, 4, 12), (52, 36));
        shows(&back, (0, 8, 4, 12), (60, 52));
        shows(&back, (8, 20, 4, 12), (12, 36));
        shows(&back, (4, 20, 4, 12), (12, 52));
    }

    /// The columns of the skin that a row of the figure shows.
    fn columns(figure: &Picture, x: u32, y: u32, width: u32) -> Vec<u8> {
        figure.area((x, y, width, 1)).map(|[x, ..]| x).collect()
    }

    #[test]
    fn an_old_skin_has_the_left_limbs_that_the_game_makes() {
        use {Side::*, SkinModel::*};
        let old = SkinImage::read(&png(64, 32, by_place)).unwrap();
        for (model, side, x, y, expected) in [
            (Classic, Front, 12, 8, [47, 46, 45, 44].as_slice()),
            (Classic, Front, 8, 20, &[7, 6, 5, 4]),
            (Classic, Back, 0, 8, &[55, 54, 53, 52]),
            (Classic, Back, 4, 20, &[15, 14, 13, 12]),
            // The game mirrors four pixels and then draws three, of which one
            // is of the arm's inner side from behind.
            (Slim, Front, 12, 8, &[47, 46, 45]),
            (Slim, Back, 1, 8, &[40, 55, 54]),
        ] {
            let figure = old.figure(model, side, None);
            let shown = columns(&figure, x, y, expected.len() as u32);
            assert_eq!(shown, expected, "{model:?} {side:?} {x} {y}");
            assert_eq!(figure.pixel(x, y)[1], 20);
        }
        assert_eq!(old.0.height, 32, "it stays what it was");
    }

    #[test]
    fn an_old_skin_wears_its_hat_when_any_of_its_right_half_is_clear() {
        let hat = |is_clear: fn(u32, u32) -> bool| {
            let file = png(64, 32, |x, y| match is_clear(x, y) {
                true => [0; 4],
                false => by_place(x, y),
            });
            let skin = SkinImage::read(&file).unwrap();
            let seen = |side| skin.figure(SkinModel::Classic, side, None).pixel(4, 0)[0];
            assert_eq!(skin.head().pixel(0, 0)[0], seen(Side::Front));
            [seen(Side::Front), seen(Side::Back)]
        };
        // The corner that no part of a player uses.
        assert_eq!(hat(|x, y| x >= 56 && y >= 16), [40, 56]);
        assert_eq!(hat(|x, _| x < 32), [0, 0], "the head itself is clear");
        assert_eq!(hat(|_, _| false), [8, 24]);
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
