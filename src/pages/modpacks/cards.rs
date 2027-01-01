//! What the list shows of each modpack: the one on top in a large card, any
//! other in a short row. Pressing a row opens its Details, and what is rarely
//! done with a pack is in its ⋯ menu.
//!
//! What a card has only while the launcher is shown is in `entry_cards`, with
//! the cards of what has no modpack.

use std::{cell::RefCell, collections::HashSet, fmt, rc::Rc, sync::Arc};

use gpui::accesskit::Role;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
    rems,
};
use gpui_component::{Icon, h_flex, v_flex};
use quadrant_core::{
    account::quadrant_sync::Modpack,
    entries::{EntryKey, icons::EntryIcon},
    models::{CloudLink, InstalledModpack, LocalModpack, NO_VERSION, search_for},
};

use super::{
    Pack,
    cloud::{CloudList, CloudPack},
    install::Installer,
    list::ModpackList,
    menu::share,
    op::Op,
    prism::PrismMenus,
    sync_panel::unreadable_cloud,
};
#[cfg(feature = "launcher")]
use super::{entry::Tab, list::Shown};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    motion::{self, CardId},
    ops::{InFlight, op_button, opener, start},
    pages::{
        entry_icon::{Own, Size, beside, entry_icon, icon_of},
        notes,
        pack_ui::{self, Badge, changeable, facts, local_facts, muted, unreadable_notice},
    },
    theme::{self, Colors, Tone},
    widgets::{self, Button, Glow, Inside},
};

/// What a press on the list opens: a pack's mods, or a tab of an entry's page.
pub enum OpenMods {
    Local(Arc<LocalModpack>),
    Cloud(Rc<InstalledModpack>, CloudLink),
    #[cfg(feature = "launcher")]
    Entry(Shown, Tab),
}

/// Where the buttons of an entry are, which the tests call them after.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum At {
    /// In the row of the entry at this place in the list.
    Row(usize),
    /// On the large card.
    OnTop(usize),
    /// On the entry's own page.
    #[cfg(feature = "launcher")]
    Page,
}

impl At {
    /// What a button has that is not for something the user should do. The
    /// header of a page is as light as such a button on a card.
    pub fn quiet(self) -> Tone {
        match self {
            Self::Row(_) | Self::OnTop(_) => Tone::Neutral,
            #[cfg(feature = "launcher")]
            Self::Page => Tone::Control,
        }
    }
}

impl fmt::Display for At {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::Row(place) | Self::OnTop(place) => place.fmt(f),
            #[cfg(feature = "launcher")]
            Self::Page => f.write_str("open"),
        }
    }
}

/// What the card of a modpack says and does that depends on whether the
/// launcher is shown.
pub(super) struct Parts {
    pub facts: String,
    /// Where it is applied, and what else there is to say of it.
    pub lines: Vec<SharedString>,
    /// The button that plays it or puts it where it is played. The large card
    /// has none while the launcher is hidden.
    pub main: Option<AnyElement>,
    /// What its game or the install of it does.
    pub activity: Option<AnyElement>,
}

pub struct Cards {
    pub(super) cloud: Entity<CloudList>,
    installer: Entity<Installer>,
    pub(super) prism: Entity<PrismMenus>,
    /// The cards that were on screen in the last frame that drew the list.
    /// `None` until it is drawn again after other views covered it.
    drawn: Rc<RefCell<Option<HashSet<CardId>>>>,
    /// Says on the large card why its game crashed.
    #[cfg(feature = "launcher")]
    pub(super) crash: super::entry_cards::LastCrash,
}

impl Cards {
    pub fn new(cloud: Entity<CloudList>, installer: Entity<Installer>, cx: &mut App) -> Self {
        Self {
            prism: cx.new(PrismMenus::new),
            cloud,
            installer,
            drawn: Rc::default(),
            #[cfg(feature = "launcher")]
            crash: Default::default(),
        }
    }

    /// Forgets which cards were on screen, before they are drawn again.
    pub fn next_frame(&self) {
        *self.drawn.borrow_mut() = Some(HashSet::new());
    }

    /// Forgets that the cards were drawn, as other views covered them since.
    pub fn uncover(&self) {
        *self.drawn.borrow_mut() = None;
    }

    pub fn were_drawn(&self) -> bool {
        self.drawn.borrow().is_some()
    }

    /// The card of this [`card_item`], if it was on screen.
    pub fn seen(&self, item: SharedString, cx: &Context<ModpackList>) -> Option<CardId> {
        let drawn = self.drawn.borrow();
        drawn.as_ref()?.get(&CardId::of(item, cx)).cloned()
    }

    /// The card of `item`, which its page grows out of and shrinks back into.
    pub(super) fn opening(
        &self,
        item: SharedString,
        draw: impl Fn(&mut Context<ModpackList>) -> AnyElement,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let id = CardId::of(item, cx);
        let (placed, drawn) = (draw(cx), self.drawn.clone());
        let seen = id.clone();
        let card = motion::standing(
            &id,
            placed,
            || draw(cx),
            move || {
                if let Some(drawn) = &mut *drawn.borrow_mut() {
                    drawn.insert(seen);
                }
            },
        );
        div().mx_5().child(card).into_any_element()
    }

    /// The row of `pack`, whose parts `place` tells from the other rows'.
    pub fn row(&self, place: usize, pack: &Pack, cx: &mut Context<ModpackList>) -> AnyElement {
        let draw = |cx: &mut Context<ModpackList>| match pack {
            Modpack::Local(local) => self.local(place, local, None, cx),
            Modpack::Both(local, cloud) => self.local(place, local, Some(cloud), cx),
            Modpack::Cloud(cloud) => self.cloud_only(place, cloud, cx),
        };
        self.opening(card_item(pack), draw, cx)
    }

    /// The large card of `pack`, which is on this computer.
    pub fn on_top(&self, place: usize, pack: &Pack, cx: &mut Context<ModpackList>) -> AnyElement {
        let (modpack, cloud) = match pack {
            Modpack::Local(local) => (local, None),
            Modpack::Both(local, cloud) => (local, Some(cloud)),
            Modpack::Cloud(_) => unreachable!("only a local modpack is on top"),
        };
        self.opening(
            card_item(pack),
            |cx| self.large(place, modpack, cloud, cx),
            cx,
        )
    }

    fn large(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let at = At::OnTop(place);
        let parts = self.parts(at, modpack, cx);
        let is_shown = parts.main.is_some();
        let details = {
            let modpack = modpack.clone();
            widgets::pill_button("see-details", Tone::Primary, t("seeDetails"), None, cx)
                .debug_selector(|| "see-details".into())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenMods::Local(modpack.clone()))))
        };
        let runs_in = (!is_shown && changeable(modpack))
            .then(|| {
                let button = widgets::pill_button(
                    "change-where",
                    Tone::Neutral,
                    t("changeWhereItRuns"),
                    Some(MdIcon::ExpandMore),
                    cx,
                )
                .debug_selector(|| "change-where".into());
                PrismMenus::menu(&self.prism, modpack, button, Anchor::TopLeft, cx)
            })
            .flatten();
        let share = {
            let button =
                widgets::pill_button("share", Tone::Neutral, t("share"), Some(MdIcon::Share), cx)
                    .map(widgets::disabled_when(!changeable(modpack)));
            let (name, shared) = (modpack.name.clone(), modpack.clone());
            opener(
                button,
                move |op| matches!(op, Op::Share { name: running, .. } if *running == name),
                move |_, window, cx| share(&shared, window, cx),
                cx,
            )
        };
        let stop = (!is_shown).then(|| {
            let button =
                widgets::pill_button("stop-using", Tone::Neutral, t("stopUsing"), None, cx)
                    .debug_selector(|| "stop-using".into());
            op_button(button, Op::Clear, start, cx)
        });
        // While the launcher is shown a line says where it is applied.
        let badges = (!is_shown && modpack.is_applied)
            .then(|| Badge::Applied.element())
            .into_iter()
            .chain(cloud.map(|cloud| sync_badge(modpack, cloud)));
        let about = pack_ui::about(&modpack.name, parts.facts, badges, parts.lines)
            .children(self.tags(modpack, cx));
        let key = EntryKey::pack(&modpack.name);
        let icon = entry_icon(&key, &modpack.name, Size::Large, cx);
        let card = large_card()
            .child(beside(icon, about, Size::Large))
            .children(self.download(modpack, cx))
            .children(parts.activity.map(|line| div().pt_3().child(line)))
            .child(
                large_buttons()
                    .children(parts.main)
                    .child(details)
                    .children(self.newer_copy(place, modpack, cloud, cx))
                    .children(self.first_sync(place, modpack, cloud, cx))
                    .children(runs_in)
                    .child(share)
                    .children(stop)
                    .child(self.local_menu(at, modpack, cloud, cx)),
            )
            .children(large_notes(notices(modpack, cloud)));
        let open = modpack.clone();
        let card = opens(card.id("large-card"), &modpack.name, cx, move || {
            OpenMods::Local(open.clone())
        });
        outlined(if is_shown { "on-top" } else { "applied-pack" }, card)
    }

    fn parts(&self, at: At, modpack: &Arc<LocalModpack>, cx: &mut Context<ModpackList>) -> Parts {
        #[cfg(feature = "launcher")]
        if crate::launcher::is_shown(cx) {
            return self.shown_parts(at, modpack, cx);
        }
        let row = match at {
            At::Row(place) => Some(place),
            _ => None,
        };
        let prism = self.prism.read(cx);
        let line = match prism.running(&modpack.name) {
            Some(instances) if row.is_none() => Some(t_with(
                "runsInMinecraftAndPrism",
                &[("instances", &instances)],
            )),
            None if row.is_none() => Some(t("runsInMinecraft")),
            _ => prism.applied_line(&modpack.name),
        };
        let main = row.map(|place| self.apply(place, modpack, cx).into_any_element());
        Parts {
            facts: local_facts(modpack),
            lines: line.into_iter().collect(),
            main,
            activity: None,
        }
    }

    fn local(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        if is_arriving(modpack)
            && let Some(download) = self.download(modpack, cx)
        {
            return self.arriving(place, modpack, cloud, download, cx);
        }
        let at = At::Row(place);
        let parts = self.parts(at, modpack, cx);
        let buttons = buttons()
            .children(self.newer_copy(place, modpack, cloud, cx))
            .children(self.first_sync(place, modpack, cloud, cx))
            .children(parts.main)
            .child(self.local_menu(at, modpack, cloud, cx));
        let badge = cloud.map(|cloud| sync_badge(modpack, cloud));
        let about =
            about(&modpack.name, badge, parts.facts).children(parts.lines.into_iter().map(muted));
        let about = about.children(self.tags(modpack, cx));
        let about = with_icon(&EntryKey::pack(&modpack.name), &modpack.name, about, cx);
        let open = modpack.clone();
        pack_row(place, id("pack", &modpack.name), about, buttons)
            .map(|row| {
                opens(row, &modpack.name, cx, move || {
                    OpenMods::Local(open.clone())
                })
            })
            .children(self.download(modpack, cx))
            .children(parts.activity)
            .children(row_notes(notices(modpack, cloud)))
            .into_any_element()
    }

    /// The tags of `modpack`, each of which a press searches for.
    fn tags(&self, modpack: &LocalModpack, cx: &mut Context<ModpackList>) -> Option<Div> {
        let list = cx.weak_entity();
        let find: notes::Find = Rc::new(move |tag, window, cx| {
            let _ = list.update(cx, |list, cx| list.find(search_for(tag).into(), window, cx));
        });
        let tags = notes::tags(&modpack.name, &modpack.notes.pack.tags, Some(&find), cx)?;
        Some(tags.pt_1())
    }

    /// The row of a pack whose first download has only made its folder so far:
    /// what is known of it from where it comes, and nothing to do with it.
    fn arriving(
        &self,
        place: usize,
        modpack: &LocalModpack,
        cloud: Option<&CloudPack>,
        download: AnyElement,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let ops = InFlight::<Op>::global(cx);
        let install = ops.read(cx).iter().find_map(|op| match op {
            Op::Install {
                modpack: coming,
                link,
            } if coming.name == modpack.name => Some((coming, link)),
            _ => None,
        });
        let shared = install.map(|(coming, _)| {
            let content = Some(coming.mods.as_slice());
            facts(coming.mod_loader, &coming.version, content)
        });
        // One from a share code may only have the name of a synced one.
        let cloud = cloud.filter(|cloud| {
            install.is_none_or(|(_, link)| {
                let from = link.as_ref().map(|link| &link.modpack_id);
                from == Some(&cloud.record.modpack_id)
            })
        });
        let facts = cloud.map(cloud_facts).or(shared).unwrap_or_default();
        let badge = cloud.map(|_| widgets::synced_badge(t("badgeSynced")));
        let about = about(&modpack.name, badge, facts);
        let about = with_icon(&EntryKey::pack(&modpack.name), &modpack.name, about, cx);
        let row = pack_row(place, id("pack", &modpack.name), about, buttons());
        let open = cloud.and_then(|cloud| {
            let manifest = cloud.manifest.as_ref().ok()?.clone();
            Some((manifest, cloud.record.link()))
        });
        match open {
            Some((manifest, link)) => opens(row, &modpack.name, cx, move || {
                OpenMods::Cloud(manifest.clone(), link.clone())
            })
            .child(download)
            .into_any_element(),
            None => row.child(download).into_any_element(),
        }
    }

    /// How far `modpack`'s files are downloaded, while they are.
    fn download(&self, modpack: &LocalModpack, cx: &App) -> Option<AnyElement> {
        let progress = self.installer.read(cx).progress(&modpack.name, cx)?;
        let bar = widgets::progress_bar(
            id("downloading", &modpack.name),
            (progress * 100.).floor() as i32,
        );
        Some(
            div()
                .debug_selector(|| "downloading".into())
                .pt_1()
                .child(bar)
                .into_any_element(),
        )
    }

    /// Apply, which puts the modpack into the Minecraft folder, joined with
    /// the menu of everywhere else it can go.
    fn apply(
        &self,
        place: usize,
        modpack: &LocalModpack,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let elsewhere = changeable(modpack)
            .then(|| {
                let button = widgets::filled(id("apply-to", &modpack.name), Tone::Positive, cx)
                    .debug_selector(move || format!("apply-to-{place}"))
                    .h_10()
                    .px_2()
                    .rounded_l(px(0.))
                    .child(Icon::new(MdIcon::ExpandMore).size_5())
                    .accessibility_label(t_with("chooseWhereFor", &[("name", &modpack.name)]))
                    .tooltip(t("chooseWhere"));
                PrismMenus::menu(&self.prism, modpack, button, Anchor::TopRight, cx)
            })
            .flatten();
        let id = id("apply", &modpack.name);
        let apply = widgets::pill_button(id, Tone::Positive, t("apply"), None, cx)
            .debug_selector(move || format!("apply-{place}"))
            .when(elsewhere.is_some(), |this| this.pr_3().rounded_r(px(0.)));
        h_flex()
            .gap(px(1.))
            .child(op_button(apply, Op::Apply(modpack.name.clone()), start, cx))
            .children(elsewhere)
    }

    /// The button that takes the copy in Quadrant Sync over this one, while
    /// that one is newer.
    fn newer_copy(
        &self,
        place: usize,
        modpack: &LocalModpack,
        cloud: Option<&CloudPack>,
        cx: &mut App,
    ) -> Option<Button> {
        let cloud = cloud.filter(|cloud| is_newer(cloud, modpack))?;
        let manifest = cloud.manifest.as_ref().ok()?;
        let button = Installer::button(
            &self.installer,
            id("newer-copy", &modpack.name),
            t("getNewerCopy"),
            manifest.clone(),
            &modpack.name,
            Some(cloud.record.link()),
            cx,
        );
        Some(button.debug_selector(move || format!("newer-copy-{place}")))
    }

    /// Whether to offer putting `modpack` in Quadrant Sync, where the account
    /// doesn't have it yet. From then on its changes are synced by themselves.
    pub(super) fn offers_first_sync(
        &self,
        modpack: &LocalModpack,
        cloud: Option<&CloudPack>,
        cx: &App,
    ) -> bool {
        cloud.is_none() && changeable(modpack) && self.cloud.read(cx).knows_every_pack()
    }

    fn first_sync(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        cx: &mut Context<ModpackList>,
    ) -> Option<Button> {
        if !self.offers_first_sync(modpack, cloud, cx) {
            return None;
        }
        let id = id("first-sync", &modpack.name);
        let icon = Some(MdIcon::CloudUpload);
        let button = widgets::pill_button(id, Tone::Neutral, t("sync"), icon, cx)
            .debug_selector(move || format!("first-sync-{place}"));
        let op = Op::Sync {
            modpack: modpack.clone(),
            overwrite: false,
        };
        Some(op_button(button, op, start, cx))
    }

    /// The row of a Quadrant Sync pack that isn't installed here. One whose
    /// mods can't be read has no Details.
    fn cloud_only(
        &self,
        place: usize,
        pack: &CloudPack,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let record = &pack.record;
        let badge = widgets::badge(
            t("badgeCloud"),
            Some(MdIcon::Cloud),
            theme::palette().cloud_badge_fill,
            theme::palette().cloud_badge_text,
        );
        let manifest = pack.manifest.as_ref().ok();
        let facts = cloud_facts(pack);
        let download = manifest.map(|modpack| {
            Installer::button(
                &self.installer,
                id("cloud-download", &record.modpack_id),
                t("download"),
                modpack.clone(),
                &modpack.name,
                Some(record.link()),
                cx,
            )
            .debug_selector(|| "cloud-download".into())
        });
        let buttons = buttons()
            .children(download)
            .child(self.cloud_menu(place, pack, cx));
        let open = manifest.cloned().map(|modpack| (modpack, record.link()));
        let about = about(&record.name, Some(badge), facts);
        // Nothing is chosen for it before it is on this computer.
        let own = manifest.map(|modpack| Own::of_mods(&modpack.mods, cx));
        let own = own.unwrap_or_default();
        let icon = icon_of(&EntryIcon::default(), &record.name, &own, Size::Row, cx);
        let about = beside(icon, about, Size::Row);
        let row = pack_row(place, id("cloud", &record.modpack_id), about, buttons)
            .children(row_notes(unreadable_cloud(pack)));
        match open {
            Some((modpack, link)) => opens(row, &record.name, cx, move || {
                OpenMods::Cloud(modpack.clone(), link.clone())
            })
            .into_any_element(),
            None => row.into_any_element(),
        }
    }
}

/// How thick the line around the large card is.
const OUTLINE: Pixels = px(2.);

pub(super) fn large_card() -> Div {
    v_flex()
        .p_5()
        .gap_1()
        .rounded(large_corners())
        .map(theme::card)
}

/// Those of the line around it, less its width.
fn large_corners() -> Pixels {
    (theme::radius_card().to_pixels(theme::rem()) - OUTLINE).max(px(0.))
}

/// The buttons of a large card.
pub(super) fn large_buttons() -> Div {
    buttons().pt_3()
}

/// The large `card` with the line around it, which doesn't cover the edges that
/// a theme gives the card.
pub(super) fn outlined(name: &'static str, card: impl IntoElement) -> AnyElement {
    div()
        .debug_selector(move || name.into())
        // No wider than the panel, however long its words are.
        .grid()
        .grid_cols(1)
        .rounded(theme::radius_card())
        .border(OUTLINE)
        .border_color(theme::palette().positive)
        .child(card)
        .into_any_element()
}

/// What the card of `pack` is known by.
pub fn card_item(pack: &Pack) -> SharedString {
    match pack {
        Modpack::Local(local) | Modpack::Both(local, _) => id("pack", &local.name),
        Modpack::Cloud(cloud) => id("cloud", &cloud.record.modpack_id),
    }
}

/// The id of a pack's `part`. It stays the pack's when the rows change places.
pub(super) fn id(part: &str, pack: &str) -> SharedString {
    format!("{part}:{pack}").into()
}

/// Whether `modpack` is a folder without a manifest, as a download makes it
/// before anything else.
fn is_arriving(modpack: &LocalModpack) -> bool {
    modpack.version == NO_VERSION && modpack.mods.is_empty() && modpack.manifest_error.is_none()
}

/// The facts of the copy in Quadrant Sync.
fn cloud_facts(pack: &CloudPack) -> String {
    let record = &pack.record;
    let manifest = pack.manifest.as_ref().ok();
    let content = manifest.map(|pack| pack.mods.as_slice());
    facts(record.mod_loader, &record.minecraft_version, content)
}

/// Whether the copy in Quadrant Sync was synced after `modpack` was, as the
/// host decides when it is told of a push. A modpack that never was only has
/// the same name.
fn is_newer(cloud: &CloudPack, modpack: &LocalModpack) -> bool {
    let synced = modpack.synced_at();
    synced.is_some_and(|synced| cloud.record.synced_at().timestamp() > synced.timestamp())
}

pub(super) fn sync_badge(modpack: &LocalModpack, cloud: &CloudPack) -> Div {
    if !is_newer(cloud, modpack) {
        return widgets::synced_badge(t("badgeSynced"));
    }
    let p = theme::palette();
    let icon = Some(MdIcon::Cloud);
    let badge = widgets::badge(
        t("newerInSync"),
        icon,
        p.cloud_badge_fill,
        p.cloud_badge_text,
    );
    badge.debug_selector(|| "badge-newer".into())
}

fn pack_row(place: usize, id: SharedString, about: Div, buttons: Div) -> Stateful<Div> {
    row(id, about, buttons).debug_selector(move || format!("pack-{place}"))
}

/// An entry's row: what it is, then its buttons, which move below that where
/// both don't fit side by side.
pub(super) fn row(id: SharedString, about: Div, buttons: Div) -> Stateful<Div> {
    v_flex()
        .id(id)
        .p_3()
        .gap_2()
        .rounded(theme::radius_card())
        .map(theme::card)
        .child(
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap_x_3()
                .gap_y_2()
                .child(about.flex_1().flex_basis(rems(14.)).min_w_0())
                .child(buttons),
        )
}

/// Has a press on `row`, or on the large card, or Enter on it, open the Details
/// of the pack `name`.
pub(super) fn opens(
    row: Stateful<Div>,
    name: &str,
    cx: &mut Context<ModpackList>,
    open: impl Fn() -> OpenMods + 'static,
) -> Glow {
    let p = theme::palette();
    let row = row
        .role(Role::Button)
        .aria_label(name.to_string())
        .tab_index(0)
        .cursor_pointer()
        .focus_visible(|this| this.bg(p.card_hover));
    widgets::glow(row, Colors::new(p.card, p.card_hover, p.text))
        .around_buttons()
        .on_click(cx.listener(move |list, event: &ClickEvent, _, cx| {
            if matches!(event, ClickEvent::Keyboard(_)) || !list.closes_a_menu() {
                cx.emit(open());
            }
        }))
}

/// The buttons of a row or a card. A press between them isn't one on it.
pub(super) fn buttons() -> Div {
    h_flex()
        .flex_wrap()
        .gap_2()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// A row's name with its badge, over the facts.
pub(super) fn about(name: &str, badge: Option<Div>, facts: String) -> Div {
    let name = div()
        .min_w_0()
        .text_lg()
        .font_weight(FontWeight::EXTRA_BOLD)
        .child(name.to_string());
    let heading = h_flex()
        .flex_wrap()
        .gap_x_2()
        .items_center()
        .child(name)
        .children(badge);
    v_flex().child(heading).child(muted(facts))
}

/// `about` beside the icon of the entry `key` in its row.
pub(super) fn with_icon(key: &EntryKey, name: &str, about: Div, cx: &mut App) -> Div {
    beside(entry_icon(key, name, Size::Row, cx), about, Size::Row)
}

/// Why `modpack` can't be changed, or its copy in Quadrant Sync can't be
/// installed.
fn notices(modpack: &LocalModpack, cloud: Option<&CloudPack>) -> impl Iterator<Item = Div> {
    let cloud = cloud.and_then(unreadable_cloud);
    unreadable_notice(modpack).into_iter().chain(cloud)
}

/// `notes` across the bottom of a [`row`].
pub(super) fn row_notes(notes: impl IntoIterator<Item = Div>) -> Option<Div> {
    Some(widgets::strip_below(notes, Inside::all(0.75), theme::radius_card())?.mt_1())
}

/// `notes` across the bottom of a [`large_card`].
fn large_notes(notes: impl IntoIterator<Item = Div>) -> Option<Div> {
    Some(widgets::strip_below(notes, Inside::all(1.25), large_corners())?.mt_4())
}
