//! The icons that Quadrant draws itself: a block of some material, seen from a
//! corner above, or flat blocks in some colors.
//!
//! Each material is a pattern of eight by eight made here. None of it is taken
//! from Minecraft, whose own pictures nobody else may give away.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use gpui::{RenderImage, Rgba, hsla};
use smallvec::smallvec;

/// How many pixels a side of an icon has.
const SIDE: u32 = 128;

/// What a drawn icon shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Drawn {
    /// Flat blocks: the hue of the ground, and how far each is from the one
    /// before, in degrees.
    Flat { hue: u32, step: u32 },
    /// A block on a ground of this hue.
    Block { material: Material, hue: u32 },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Material {
    Meadow,
    Stone,
    Planks,
    Ore,
    Bricks,
    Sand,
    Ice,
    Leaves,
    Lamp,
    Log,
    Crystal,
    Snow,
}

use Material::*;

const MATERIALS: [Material; 12] = [
    Meadow, Stone, Planks, Ore, Bricks, Sand, Ice, Leaves, Lamp, Log, Crystal, Snow,
];

/// Those that can be chosen in place of the one that goes with the name. Their
/// places are what is saved, so new ones go to the end.
const CHOICES: [Drawn; 17] = [
    Drawn::Flat { hue: 150, step: 14 },
    Drawn::Flat { hue: 28, step: 19 },
    Drawn::Flat { hue: 320, step: 24 },
    Drawn::Flat { hue: 265, step: 29 },
    Drawn::Flat { hue: 90, step: 34 },
    block(Meadow, 205),
    block(Stone, 220),
    block(Planks, 150),
    block(Ore, 260),
    block(Bricks, 190),
    block(Sand, 200),
    block(Ice, 235),
    block(Leaves, 40),
    block(Lamp, 270),
    block(Log, 100),
    block(Crystal, 170),
    block(Snow, 215),
];

/// How many there are to choose from.
pub const TO_CHOOSE: u8 = CHOICES.len() as u8;

const fn block(material: Material, hue: u32) -> Drawn {
    Drawn::Block { material, hue }
}

impl Drawn {
    pub fn chosen(number: u8) -> Self {
        CHOICES[usize::from(number) % CHOICES.len()]
    }

    /// The one that goes with `name`. Only so many are made that each is worth
    /// keeping.
    pub fn of_name(name: &str) -> Self {
        const HUES: u32 = 12;
        let sum = name
            .trim()
            .chars()
            .fold(0u32, |sum, char| (sum * 31 + char as u32) % 65_521);
        let kinds = MATERIALS.len() as u32;
        // Names that only end in another number get another ground too.
        let hue = (sum * 5 + sum / kinds) % HUES * (360 / HUES);
        block(MATERIALS[(sum % kinds) as usize], hue)
    }

    /// The color behind the block.
    pub fn ground(self) -> Rgba {
        let (Self::Flat { hue, .. } | Self::Block { hue, .. }) = self;
        color(hue, 45, 30)
    }

    pub fn picture(self) -> Arc<RenderImage> {
        static DRAWN: LazyLock<Mutex<HashMap<Drawn, Arc<RenderImage>>>> =
            LazyLock::new(Mutex::default);
        let mut drawn = DRAWN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let picture = drawn.entry(self).or_insert_with(|| {
            let picture = match self {
                Self::Flat { hue, step } => flat(self.ground(), hue, step),
                Self::Block { material, .. } => cube(self.ground(), material),
            };
            Arc::new(RenderImage::new(smallvec![image::Frame::new(picture)]))
        });
        picture.clone()
    }
}

fn color(hue: u32, saturation: u32, lightness: u32) -> Rgba {
    let part = |percent: u32| percent as f32 / 100.;
    let hue = (hue % 360) as f32 / 360.;
    hsla(hue, part(saturation), part(lightness), 1.).into()
}

/// In the order in which gpui has them.
fn pixel(color: Rgba) -> image::Rgba<u8> {
    let byte = |part: f32| (part.clamp(0., 1.) * 255.).round() as u8;
    image::Rgba([byte(color.b), byte(color.g), byte(color.r), 255])
}

/// Where each flat block is on a ground of eight by eight, and how large.
const FLAT: [[u32; 4]; 6] = [
    [1, 1, 2, 2],
    [4, 0, 3, 2],
    [0, 4, 3, 3],
    [4, 3, 2, 3],
    [6, 5, 2, 2],
    [3, 6, 2, 2],
];

fn flat(ground: Rgba, hue: u32, step: u32) -> image::RgbaImage {
    const DOT: u32 = SIDE / 8;
    let mut picture = image::RgbaImage::from_pixel(SIDE, SIDE, pixel(ground));
    for (number, [left, top, width, height]) in (0..).zip(FLAT) {
        let block = pixel(color(hue + number * step, 45 + number * 4, 36 + number * 6));
        for y in top * DOT..(top + height) * DOT {
            for x in left * DOT..(left + width) * DOT {
                picture.put_pixel(x, y, block);
            }
        }
    }
    picture
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    Top,
    Left,
    Right,
}

/// Half as wide as the block, half as high as its top, and as high as its sides.
const HALF: f32 = 46.;
const RISE: f32 = 23.;
const HEIGHT: f32 = 48.;

/// What is seen of the block at this point: which face, and where on it from 0
/// to 1.
fn hit(x: f32, y: f32) -> Option<(Face, f32, f32)> {
    let middle = SIDE as f32 / 2.;
    let start = middle - RISE - HEIGHT / 2.;
    let (x, y) = ((x - middle) / HALF, y - start);
    let is_on = |part: f32| (0.0..1.0).contains(&part);
    let (over, along) = (x, y / RISE);
    let (u, v) = ((along + over) / 2., (along - over) / 2.);
    if is_on(u) && is_on(v) {
        return Some((Face::Top, u, v));
    }
    let edge = RISE * (2. - x.abs());
    let down = (y - edge) / HEIGHT;
    if !is_on(down) || x.abs() >= 1. {
        return None;
    }
    Some(match x < 0. {
        true => (Face::Left, x + 1., down),
        false => (Face::Right, x, down),
    })
}

fn cube(ground: Rgba, material: Material) -> image::RgbaImage {
    /// Points in a pixel each way, which smooth the edges.
    const POINTS: u32 = 3;
    let lit = |x: f32, y: f32| {
        let Some((face, u, v)) = hit(x, y) else {
            return ground;
        };
        let texel = material.at(face, (u * 8.) as u32, (v * 8.) as u32);
        let light = match face {
            Face::Top => 1.,
            Face::Left => 0.8,
            Face::Right => 0.6,
        };
        Rgba {
            r: texel.r * light,
            g: texel.g * light,
            b: texel.b * light,
            a: 1.,
        }
    };
    image::RgbaImage::from_fn(SIDE, SIDE, |x, y| {
        let mut sum = Rgba::default();
        for point in 0..POINTS * POINTS {
            let within = |part: u32| (part as f32 + 0.5) / POINTS as f32;
            let color = lit(
                x as f32 + within(point % POINTS),
                y as f32 + within(point / POINTS),
            );
            sum.r += color.r;
            sum.g += color.g;
            sum.b += color.b;
        }
        let count = (POINTS * POINTS) as f32;
        pixel(Rgba {
            r: sum.r / count,
            g: sum.g / count,
            b: sum.b / count,
            a: 1.,
        })
    })
}

/// A number below `below` that is always the same for these and looks like
/// chance.
fn speckle(x: u32, y: u32, seed: u32, below: u32) -> u32 {
    let mut mixed = (x + 1) * 374_761 + (y + 1) * 668_265 + (seed + 1) * 2_147_483;
    mixed = (mixed ^ (mixed >> 13)).wrapping_mul(1_274_126_177);
    (mixed ^ (mixed >> 16)) % below
}

impl Material {
    /// The color at this place of a face, from its top left.
    fn at(self, face: Face, x: u32, y: u32) -> Rgba {
        let seed = self as u32 * 3 + face as u32;
        let speck = |below| speckle(x, y, seed, below);
        let is_top = face == Face::Top;
        match self {
            // The grass hangs over the earth by one or two.
            Meadow if is_top || y < 1 + speckle(x, 0, seed, 2) => color(96, 48, 40 + speck(4) * 4),
            Meadow => color(26, 38, 28 + speck(4) * 4),
            Stone => match (x / 2 + y / 3 + speck(2)) % 4 {
                0 => color(215, 7, 44),
                1 => color(215, 6, 56),
                _ => color(215, 6, 50),
            },
            Planks => {
                let (board, along) = if is_top { (x, y) } else { (y, x) };
                let is_gap = board % 4 == 3;
                let is_end = along == board / 4 * 4 + 1;
                match is_gap || is_end {
                    true => color(30, 45, 33),
                    false => color(33, 48, 52 + speckle(board, along / 3, seed, 3) * 3),
                }
            }
            Ore => {
                let vein = [
                    (1, 2),
                    (2, 1),
                    (2, 2),
                    (5, 1),
                    (6, 2),
                    (3, 5),
                    (4, 5),
                    (4, 6),
                    (6, 5),
                ];
                match vein.contains(&(x, y)) {
                    true => color(174, 68, 52 + speck(3) * 9),
                    false => color(225, 9, 34 + speck(3) * 4),
                }
            }
            Bricks => {
                let row = y / 2;
                let is_mortar = y % 2 == 1 && !is_top || (x + row % 2 * 2) % 4 == 3;
                let is_line = is_top && y % 4 == 3;
                match is_mortar || is_line {
                    true => color(20, 18, 62),
                    false => color(10, 50, 42 + speckle(x / 4, row, seed, 3) * 5),
                }
            }
            Sand => {
                let ripple = (y * 2 + x + speckle(x / 3, y, seed, 2)) % 6;
                match ripple == 0 {
                    true => color(40, 45, 62),
                    false => color(44, 56, 70 + speck(3) * 3),
                }
            }
            Ice => {
                let is_shine = (x + y) % 7 == 2 || (x + y) % 7 == 3 && speck(3) == 0;
                match is_shine {
                    true => color(200, 85, 88),
                    false => color(204, 72, 68 + speck(3) * 3),
                }
            }
            Leaves => match speck(6) {
                0 => color(350, 62, 64),
                1 => color(130, 42, 20),
                other => color(125, 40, 24 + other * 4),
            },
            Lamp => {
                let edge = x.min(y).min(7 - x).min(7 - y);
                match edge {
                    0 => color(28, 28, 26 + speck(2) * 4),
                    1 => color(36, 88, 54),
                    2 => color(44, 95, 66),
                    _ => color(50, 100, 82),
                }
            }
            Log if is_top => {
                let edge = x.min(y).min(7 - x).min(7 - y);
                match edge {
                    0 => color(25, 32, 26),
                    1 | 3 => color(36, 46, 64),
                    _ => color(33, 42, 54),
                }
            }
            Log => match speckle(x, y / 3, seed, 4) {
                0 => color(25, 30, 20),
                other => color(26, 32, 25 + other * 3),
            },
            Crystal => {
                let facet = (x + 2 * y) / 4 + (2 * x + 7 - y) / 5;
                color(282, 58, 46 + facet % 4 * 10)
            }
            Snow if is_top || y < 3 + speckle(x, 0, seed, 2) => color(205, 40, 92 + speck(3) * 3),
            Snow => color(215, 14, 42 + speck(4) * 4),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn a_name_always_has_the_same_icon_and_most_names_have_others() {
        assert_eq!(Drawn::of_name("Alpha Pack"), Drawn::of_name(" Alpha Pack "));
        let names = (0..400).map(|number| Drawn::of_name(&format!("Pack {number}")));
        assert!(names.collect::<HashSet<_>>().len() > 100);
    }

    #[test]
    fn every_drawn_icon_is_on_its_ground_and_like_no_other() {
        let mut pictures = HashSet::new();
        for number in 0..TO_CHOOSE {
            let drawn = Drawn::chosen(number);
            let picture = drawn.picture();
            assert_eq!(picture.size(0).width.0, SIDE as i32);
            let bytes = picture.as_bytes(0).unwrap();
            let at = |x: usize, y: usize| &bytes[(y * SIDE as usize + x) * 4..][..4];
            assert_eq!(at(0, 0), at(127, 127));
            assert_ne!(at(0, 0), at(64, 70), "{drawn:?}");
            pictures.insert(bytes.to_vec());
        }
        assert_eq!(pictures.len(), usize::from(TO_CHOOSE));
    }

    /// Each stays what it was when it was chosen.
    #[test]
    fn the_first_choices_keep_their_numbers() {
        assert_eq!(Drawn::chosen(2), Drawn::Flat { hue: 320, step: 24 });
        assert_eq!(Drawn::chosen(5), block(Meadow, 205));
        assert_eq!(Drawn::chosen(16), block(Snow, 215));
    }
}
