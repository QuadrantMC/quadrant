//! The picture of a modpack or a Minecraft in the list and on its page.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
};

use gpui::{
    App, Div, Img, IntoElement, ObjectFit, ParentElement as _, Rems, RenderImage, Styled as _,
    StyledImage as _, div, hsla, img, prelude::FluentBuilder as _, rems,
};
use quadrant_core::entries::{
    EntryKey,
    icons::{EntryIcon, Icon},
    pictures,
};
use smallvec::smallvec;

use crate::{arrangement::Arrangement, remote_images, theme};

/// How large an icon is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Row,
    /// On the large card and on a page of its own.
    Large,
}

impl Size {
    fn length(self) -> Rems {
        match self {
            Self::Row => rems(2.75),
            Self::Large => rems(4.),
        }
    }

    fn corners(self) -> Rems {
        theme::radius(match self {
            Self::Row => 0.8125,
            Self::Large => 1.125,
        })
    }
}

/// The colors a drawn icon has: the hue of its ground, and how far each block is
/// from the one before, in degrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Look {
    hue: u32,
    step: u32,
}

/// Those that can be chosen in place of the one that goes with the name.
const LOOKS: [Look; 5] = [
    Look { hue: 150, step: 14 },
    Look { hue: 28, step: 19 },
    Look { hue: 320, step: 24 },
    Look { hue: 265, step: 29 },
    Look { hue: 90, step: 34 },
];

/// How many there are to choose from.
pub const LOOKS_TO_CHOOSE: u8 = LOOKS.len() as u8;

impl Look {
    /// The one that goes with `name`. Only so many are made that each is worth
    /// keeping.
    fn of_name(name: &str) -> Self {
        const HUES: u32 = 24;
        let sum = name
            .trim()
            .chars()
            .fold(0u32, |sum, char| (sum * 31 + char as u32) % 65_521);
        Self {
            hue: sum % HUES * (360 / HUES),
            step: 9,
        }
    }
}

/// The icon of the entry `key`, which is called `name`.
pub fn entry_icon(key: &EntryKey, name: &str, size: Size, cx: &mut App) -> Div {
    let arrangement = Arrangement::global(cx);
    let icon = arrangement.read(cx).icon(key).clone();
    icon_of(&icon, name, size, cx)
}

/// `icon` as it looks on something called `name`.
pub fn icon_of(icon: &EntryIcon, name: &str, size: Size, cx: &mut App) -> Div {
    let look = match &icon.chosen {
        Some(Icon::Look(number)) => LOOKS[usize::from(*number) % LOOKS.len()],
        _ => Look::of_name(name),
    };
    let draw = move |picture: Option<Img>, share: f32| {
        let fit = move |picture: Img| {
            picture
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(size.corners())
                .object_fit(ObjectFit::Cover)
        };
        div()
            .relative()
            .size_full()
            // A picture may be see-through, so what stands in for it goes.
            .when(share < 1., |this| {
                this.child(fit(img(drawn(look))).opacity(1. - share))
            })
            .children(picture.map(|picture| fit(picture).opacity(share)))
    };
    let whole = div().flex_none().size(size.length());
    let folder = Arrangement::global(cx).read(cx).pictures().clone();
    match (&icon.chosen, &icon.website) {
        (Some(Icon::Picture(name)), _) => match pictures::path(&folder, name) {
            Some(path) => whole.child(remote_images::file(path, draw)),
            None => whole.child(draw(None, 0.)),
        },
        (None, Some(address)) => whole.child(remote_images::img(address, draw)),
        _ => whole.child(draw(None, 0.)),
    }
}

/// `about` beside the icon of what it is about.
pub fn beside(icon: impl IntoElement, about: Div, size: Size) -> Div {
    let gap = match size {
        Size::Row => rems(0.75),
        Size::Large => rems(1.),
    };
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(gap)
        .child(icon)
        .child(about.flex_1().min_w_0())
}

/// Blocks on a ground of eight by eight: where each is and how large.
const BLOCKS: [[u32; 4]; 6] = [
    [1, 1, 2, 2],
    [4, 0, 3, 2],
    [0, 4, 3, 3],
    [4, 3, 2, 3],
    [6, 5, 2, 2],
    [3, 6, 2, 2],
];

/// How many pixels a side of a block has at least, so that its edges stay sharp
/// on the large card of a screen with small pixels.
const DOT: u32 = 16;

fn drawn(look: Look) -> Arc<RenderImage> {
    static DRAWN: LazyLock<Mutex<HashMap<Look, Arc<RenderImage>>>> = LazyLock::new(Mutex::default);
    let mut drawn = DRAWN
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    drawn.entry(look).or_insert_with(|| draw(look)).clone()
}

fn draw(look: Look) -> Arc<RenderImage> {
    let color = |hue: u32, saturation: u32, lightness: u32| {
        let part = |percent: u32| percent as f32 / 100.;
        let color = hsla(
            (hue % 360) as f32 / 360.,
            part(saturation),
            part(lightness),
            1.,
        );
        let color = gpui::Rgba::from(color);
        let byte = |part: f32| (part * 255.).round() as u8;
        // The order in which gpui has them.
        image::Rgba([byte(color.b), byte(color.g), byte(color.r), 255])
    };
    let mut picture = image::RgbaImage::from_pixel(8 * DOT, 8 * DOT, color(look.hue, 45, 30));
    for (number, [left, top, width, height]) in (0..).zip(BLOCKS) {
        let block = color(
            look.hue + number * look.step,
            45 + number * 4,
            36 + number * 6,
        );
        for y in top * DOT..(top + height) * DOT {
            for x in left * DOT..(left + width) * DOT {
                picture.put_pixel(x, y, block);
            }
        }
    }
    Arc::new(RenderImage::new(smallvec![image::Frame::new(picture)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_always_has_the_same_colors_and_most_names_have_others() {
        assert_eq!(Look::of_name("Alpha Pack"), Look::of_name(" Alpha Pack "));
        let names = (0..200).map(|number| Look::of_name(&format!("Pack {number}")));
        let looks: std::collections::HashSet<_> = names.collect();
        assert_eq!(looks.len(), 24);
    }

    #[test]
    fn a_drawn_icon_has_its_blocks_on_its_ground() {
        let picture = drawn(LOOKS[0]);
        assert_eq!(picture.size(0).width.0, 128);
        let bytes = picture.as_bytes(0).unwrap();
        let at = |x: usize, y: usize| &bytes[(y * 128 + x) * 4..][..4];
        assert_eq!(at(0, 0), at(127, 127), "the ground");
        assert_ne!(at(0, 0), at(16, 16), "a block");
    }
}
