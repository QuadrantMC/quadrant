//! The picture of a modpack or a Minecraft in the list and on its page.
//!
//! The user can choose one. Without that it is the first that there is of the
//! picture from the modpack's website, the icons of its mods, the picture of the
//! world that was played last, and a drawn one that goes with the name.

mod drawn;

#[cfg(feature = "launcher")]
use std::path::PathBuf;
use std::sync::Arc;

use gpui::{
    App, Context, Div, Img, IntoElement, ObjectFit, ParentElement as _, Rems, RenderOnce,
    SharedString, Styled as _, StyledImage as _, Window, div, img, prelude::FluentBuilder as _,
    relative, rems, white,
};
#[cfg(feature = "launcher")]
use gpui::{AppContext as _, Entity, Global};
#[cfg(feature = "launcher")]
use quadrant_core::events::{HostEvent, InstanceChange, InstanceEvent};
use quadrant_core::{
    entries::{
        EntryKey,
        icons::{EntryIcon, Icon},
        pictures,
    },
    models::InstalledMod,
    providers::Project,
};

use self::drawn::Drawn;
pub use self::drawn::TO_CHOOSE;
use crate::{
    arrangement::Arrangement,
    local_packs::LocalPacks,
    mod_catalog::ModCatalog,
    motion::{self, FADE},
    remote_images, theme,
};
#[cfg(feature = "launcher")]
use crate::{
    events::HostEvents,
    instances::{Instances, entries::Entry},
    launcher,
    local_images::{Filling, LocalImages, Source},
};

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

/// How many mods are in the icon made of them.
const MODS: usize = 4;
/// How many of the most downloaded mods are looked at for that.
const LOOKED_AT: usize = 12;

/// The pictures that an entry has by itself.
#[derive(Clone, Default)]
pub struct Own {
    /// The addresses of the icons of its mods. None if there are too few.
    mods: Option<[SharedString; MODS]>,
    #[cfg(feature = "launcher")]
    world: Option<PathBuf>,
}

impl Own {
    pub fn of(key: &EntryKey, cx: &mut App) -> Self {
        let packs = LocalPacks::global(cx);
        let pack = match key {
            EntryKey::Pack(name) => packs.read(cx).named(name).cloned(),
            EntryKey::Own(_) => None,
        };
        let own = pack.map_or_else(Self::default, |pack| Self::of_mods(&pack.mods, cx));
        #[cfg(feature = "launcher")]
        let own = Self {
            world: last_world(key, cx),
            ..own
        };
        own
    }

    /// Of a modpack with these mods, the most downloaded first.
    pub fn of_mods(mods: &[InstalledMod], cx: &mut App) -> Self {
        if mods.len() < MODS {
            return Self::default();
        }
        let mut first: Vec<_> = mods.iter().collect();
        first.sort_by_key(|of| std::cmp::Reverse(of.download_count));
        first.truncate(LOOKED_AT);
        let first: Vec<_> = first.into_iter().map(|of| Arc::new(of.into())).collect();
        let catalog = ModCatalog::global(cx);
        catalog.update(cx, |catalog, cx| {
            let most = first.iter().take(MODS).map(Arc::as_ref);
            catalog.want(most.filter(|of: &&Project| of.mod_icon_url.is_empty()), cx);
        });
        let catalog = catalog.read(cx);
        let mut icons: Vec<SharedString> = Vec::new();
        for of in &first {
            let icon = match of.mod_icon_url.as_str() {
                "" => &catalog.record(of).mod_icon_url,
                icon => icon,
            };
            let is_new = icons.iter().all(|known| known != icon);
            if is_new && icons.len() < MODS && remote_images::can_load(icon) {
                icons.push(icon.to_string().into());
            }
        }
        Self {
            mods: icons.try_into().ok(),
            #[cfg(feature = "launcher")]
            world: None,
        }
    }

    fn has(&self, icon: &Icon) -> bool {
        match icon {
            Icon::Mods => self.mods.is_some(),
            #[cfg(feature = "launcher")]
            Icon::World => self.world.is_some(),
            #[cfg(not(feature = "launcher"))]
            Icon::World => false,
            Icon::Name | Icon::Look(_) | Icon::Picture(_) => true,
        }
    }

    /// Those that there are, the one that is shown first before the others.
    pub fn icons(&self) -> impl Iterator<Item = Icon> {
        let icons = [Icon::Mods, Icon::World, Icon::Name].into_iter();
        icons.filter(|icon| self.has(icon))
    }
}

/// The picture of the world played last with the entry `key`.
#[cfg(feature = "launcher")]
fn last_world(key: &EntryKey, cx: &mut App) -> Option<PathBuf> {
    if !launcher::is_shown(cx) {
        return None;
    }
    let instances = Instances::global(cx);
    let instances = instances.read(cx);
    let id = match key {
        EntryKey::Own(id) => Some(id.clone()),
        EntryKey::Pack(name) => match instances.entry_for(name) {
            Entry::Pack(entry) => entry.plays,
            Entry::Own(id) => Some(id),
        },
    };
    instances.get(&id?)?.world_picture.clone()
}

/// The pictures of worlds that icons show.
#[cfg(feature = "launcher")]
fn worlds(cx: &mut App) -> Entity<LocalImages> {
    struct Worlds(Entity<LocalImages>);
    impl Global for Worlds {}

    if let Some(worlds) = cx.try_global::<Worlds>() {
        return worlds.0.clone();
    }
    // There is one of each entry, so none has to go. The game's own are 64
    // pixels.
    let worlds = cx.new(|cx| LocalImages::new(128, usize::MAX, cx));
    let events = HostEvents::global(cx);
    let refreshed = worlds.downgrade();
    cx.subscribe(&events, move |_, event: &HostEvent, cx| {
        // The game makes a new picture of a world it leaves.
        if let HostEvent::Instance(InstanceEvent {
            change: InstanceChange::Ended(_),
            ..
        }) = event
        {
            let _ = refreshed.update(cx, |worlds, cx| worlds.refresh(cx));
        }
    })
    .detach();
    cx.set_global(Worlds(worlds.clone()));
    worlds
}

/// The icon of the entry `key`, which is called `name`.
pub fn entry_icon(key: &EntryKey, name: &str, size: Size, cx: &mut App) -> Div {
    let arrangement = Arrangement::global(cx);
    let icon = arrangement.read(cx).icon(key).clone();
    // The providers aren't asked about the mods of one that shows no mods.
    let own = match (&icon.chosen, &icon.website) {
        (Some(Icon::Mods | Icon::World), _) | (None, None) => Own::of(key, cx),
        _ => Own::default(),
    };
    icon_of(&icon, name, &own, size, cx)
}

/// `icon` as it looks on something called `name` that has `own`.
pub fn icon_of(icon: &EntryIcon, name: &str, own: &Own, size: Size, cx: &mut App) -> Div {
    let whole = div().relative().flex_none().size(size.length());
    let drawn = Drawn::of_name(name);
    let chosen = icon.chosen.as_ref().filter(|icon| own.has(icon)).cloned();
    let shown = match (chosen, &icon.website) {
        (Some(chosen), _) => chosen,
        (None, Some(address)) => {
            return whole.child(remote_images::img(address, over(drawn, size)));
        }
        (None, None) => {
            let best = own.icons().next().unwrap_or(Icon::Name);
            if !matches!(best, Icon::World) {
                return whole.child(OfMods {
                    mods: own.mods.clone(),
                    drawn,
                    size,
                });
            }
            best
        }
    };
    match shown {
        Icon::Picture(kept) => {
            let folder = Arrangement::global(cx).read(cx).pictures().clone();
            match pictures::path(&folder, &kept) {
                Some(path) => whole.child(remote_images::file(path, over(drawn, size))),
                None => whole.child(over(drawn, size)(None, 0.)),
            }
        }
        Icon::Mods => whole.child(OfMods {
            mods: own.mods.clone(),
            drawn,
            size,
        }),
        Icon::World => of_world(whole.child(over(drawn, size)(None, 0.)), own, size, cx),
        Icon::Name => whole.child(over(drawn, size)(None, 0.)),
        Icon::Look(number) => whole.child(over(Drawn::chosen(number), size)(None, 0.)),
    }
}

/// Draws a picture that comes in over `drawn`.
fn over(drawn: Drawn, size: Size) -> impl FnOnce(Option<Img>, f32) -> Div + 'static {
    move |picture, share| {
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
                this.child(fit(img(drawn.picture())).opacity(1. - share))
            })
            .children(picture.map(|picture| fit(picture).opacity(share)))
    }
}

/// The picture of the last world over `whole`, which stands in for it.
#[cfg(feature = "launcher")]
fn of_world(whole: Div, own: &Own, size: Size, cx: &mut App) -> Div {
    let Some(file) = own.world.clone() else {
        return whole;
    };
    let id = SharedString::from(format!("world-icon-{}", file.display()));
    let image = worlds(cx).update(cx, |worlds, cx| worlds.get(&Source::File(file), cx));
    whole.child(Filling {
        id,
        image,
        corners: size.corners().into(),
        fit: ObjectFit::Cover,
    })
}

#[cfg(not(feature = "launcher"))]
fn of_world(whole: Div, _: &Own, _: Size, _: &mut App) -> Div {
    whole
}

/// The icons of some mods, two by two, which come in over the drawn icon once
/// they are known.
#[derive(IntoElement)]
struct OfMods {
    mods: Option<[SharedString; MODS]>,
    drawn: Drawn,
    size: Size,
}

impl RenderOnce for OfMods {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        /// How far the icons are from the edge and from each other, as shares of
        /// the whole.
        const EDGE: f32 = 0.12;
        const GAP: f32 = 0.07;
        const SIDE: f32 = (1. - 2. * EDGE - GAP) / 2.;

        let Self { mods, drawn, size } = self;
        let share = motion::arrived("icon-of-mods", mods.is_some(), FADE, window, cx);
        let whole = over(drawn, size)(None, share);
        let Some(mods) = mods else { return whole };
        let icons = (0..).zip(mods).map(|(number, address)| {
            let place = |along: u8| relative(EDGE + f32::from(along) * (SIDE + GAP));
            let corners = theme::radius(match size {
                Size::Row => 0.25,
                Size::Large => 0.375,
            });
            let draw = move |icon: Option<Img>, share: f32| {
                let fit = move |icon: Img| icon.absolute().size_full().rounded(corners);
                div()
                    .size_full()
                    .rounded(corners)
                    .bg(white().opacity(0.14 * (1. - share)))
                    .children(icon.map(|icon| fit(icon).opacity(share)))
            };
            div()
                .absolute()
                .left(place(number % 2))
                .top(place(number / 2))
                .size(relative(SIDE))
                .child(remote_images::img(&address, draw))
        });
        whole.child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .rounded(size.corners())
                .bg(drawn.ground())
                .opacity(share)
                .children(icons),
        )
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

/// Has `cx` drawn again when an icon it shows may be another.
pub fn follow<T: 'static>(cx: &mut Context<T>) {
    let catalog = ModCatalog::global(cx);
    cx.observe(&catalog, |_, _, cx| cx.notify()).detach();
    #[cfg(feature = "launcher")]
    {
        let worlds = worlds(cx);
        cx.observe(&worlds, |_, _, cx| cx.notify()).detach();
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::ModSource;

    use super::*;

    fn sample(number: i64, icon: &str) -> InstalledMod {
        let mut of: InstalledMod = serde_json::from_value(serde_json::json!({
            "id": format!("mod-{number}"),
            "source": ModSource::Modrinth,
            "downloadUrl": "",
            "sha1": "",
        }))
        .unwrap();
        of.download_count = number;
        of.mod_icon_url = icon.to_string();
        of
    }

    fn at(name: &str) -> String {
        format!("https://cdn.modrinth.com/data/{name}/icon.png")
    }

    #[gpui::test]
    fn four_of_the_most_downloaded_mods_make_the_icon(cx: &mut gpui::TestAppContext) {
        cx.update(|cx| {
            let mut mods: Vec<_> = (0..6).map(|n| sample(n, &at(&n.to_string()))).collect();
            // The same picture again, and one that Quadrant doesn't load.
            mods.push(sample(9, &at("5")));
            mods.push(sample(8, "https://example.com/icon.png"));
            let own = Own::of_mods(&mods, cx);
            let icons = own.mods.clone().unwrap().map(|icon| icon.to_string());
            assert_eq!(icons, ["5", "4", "3", "2"].map(at));
            let names: Vec<_> = own.icons().collect();
            assert_eq!(names, [Icon::Mods, Icon::Name]);

            let own = Own::of_mods(&mods[..3], cx);
            assert_eq!(own.icons().collect::<Vec<_>>(), [Icon::Name]);
        });
    }

    #[cfg(feature = "launcher")]
    #[test]
    fn a_world_comes_before_the_drawn_icon_and_after_the_mods() {
        let mut own = Own {
            world: Some("icon.png".into()),
            ..Own::default()
        };
        assert_eq!(own.icons().collect::<Vec<_>>(), [Icon::World, Icon::Name]);
        own.mods = Some(Default::default());
        assert_eq!(own.icons().next(), Some(Icon::Mods));
    }
}
