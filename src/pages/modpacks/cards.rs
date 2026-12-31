//! What the list shows of each modpack: the applied one in a large card, any
//! other in a short row. Pressing a row opens its Details, and what is rarely
//! done with a pack is in its ⋯ menu.

use std::{cell::RefCell, collections::HashSet, rc::Rc, sync::Arc};

use gpui::accesskit::Role;
use gpui::{
    Anchor, AnyElement, App, AppContext as _, ClickEvent, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, MouseButton, ParentElement as _, Pixels, SharedString,
    Stateful, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px,
    rems,
};
use gpui_component::{Icon, h_flex, menu::DropdownMenu as _, v_flex};
use quadrant_core::{
    account::quadrant_sync::Modpack,
    models::{CloudLink, InstalledModpack, LocalModpack, NO_VERSION},
};

use super::{
    Pack,
    cloud::{CloudList, CloudPack},
    form,
    install::Installer,
    list::ModpackList,
    menu,
    op::Op,
    prism::PrismMenus,
    sync_panel::{self, unreadable_cloud},
};
use crate::{
    assets::MdIcon,
    i18n::{describe, t, t_with},
    local_packs::LocalPacks,
    motion::{self, CardId},
    ops::{InFlight, op_button, start},
    pages::{
        dialog_choice,
        pack_ui::{self, Badge, changeable, facts, local_facts, muted, unreadable_notice},
    },
    snackbar::{self, SnackbarKind},
    theme::{self, Colors, Tone},
    widgets::{self, Button, Glow},
};

/// A pack's Details were asked for.
pub enum OpenMods {
    Local(Arc<LocalModpack>),
    Cloud(Rc<InstalledModpack>, CloudLink),
}

pub struct Cards {
    cloud: Entity<CloudList>,
    installer: Entity<Installer>,
    pub(super) prism: Entity<PrismMenus>,
    /// The cards that were on screen in the last frame that drew the list.
    /// `None` until it is drawn again after other views covered it.
    drawn: Rc<RefCell<Option<HashSet<CardId>>>>,
}

impl Cards {
    pub fn new(cloud: Entity<CloudList>, installer: Entity<Installer>, cx: &mut App) -> Self {
        Self {
            prism: cx.new(PrismMenus::new),
            cloud,
            installer,
            drawn: Rc::default(),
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

    /// The card of `pack`, if it was on screen.
    pub fn seen(&self, pack: &Pack, cx: &Context<ModpackList>) -> Option<CardId> {
        let drawn = self.drawn.borrow();
        drawn.as_ref()?.get(&card_id(pack, cx)).cloned()
    }

    /// The card of `pack`, which its page grows out of and shrinks back into.
    fn opening(
        &self,
        pack: &Pack,
        draw: impl Fn(&mut Context<ModpackList>) -> AnyElement,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let id = card_id(pack, cx);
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
        self.opening(pack, draw, cx)
    }

    /// The large card of the applied `pack`.
    pub fn applied(&self, place: usize, pack: &Pack, cx: &mut Context<ModpackList>) -> AnyElement {
        let (modpack, cloud) = match pack {
            Modpack::Local(local) => (local, None),
            Modpack::Both(local, cloud) => (local, Some(cloud)),
            Modpack::Cloud(_) => unreachable!("only a local modpack is applied"),
        };
        self.opening(pack, |cx| self.large(place, modpack, cloud, cx), cx)
    }

    fn large(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        cx: &mut Context<ModpackList>,
    ) -> AnyElement {
        let runs = match self.prism.read(cx).running(&modpack.name) {
            Some(instances) => t_with("runsInMinecraftAndPrism", &[("instances", &instances)]),
            None => t("runsInMinecraft"),
        };
        let mods = {
            let modpack = modpack.clone();
            widgets::pill_button("see-mods", Tone::Primary, t("seeMods"), None, cx)
                .debug_selector(|| "see-mods".into())
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenMods::Local(modpack.clone()))))
        };
        let runs_in = changeable(modpack)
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
            op_button(button, Op::Share(modpack.name.clone()), start, cx)
        };
        let stop = {
            let button =
                widgets::pill_button("stop-using", Tone::Neutral, t("stopUsing"), None, cx)
                    .debug_selector(|| "stop-using".into());
            op_button(button, Op::Clear, start, cx)
        };
        let badges = [Badge::Applied.element()]
            .into_iter()
            .chain(cloud.map(|cloud| sync_badge(modpack, cloud)));
        let card = v_flex()
            .p_5()
            .gap_1()
            .rounded((theme::radius_card().to_pixels(theme::rem()) - OUTLINE).max(px(0.)))
            .map(theme::card)
            .child(pack_ui::about(
                &modpack.name,
                local_facts(modpack),
                badges,
                [runs].into_iter().chain(bound_line(&modpack.name, cx)),
            ))
            .children(self.download(modpack, cx))
            .children(notices(modpack, cloud))
            .children(play_activity(&modpack.name, cx).map(|line| div().pt_3().child(line)))
            .child(
                h_flex()
                    .flex_wrap()
                    .pt_3()
                    .gap_2()
                    .children(play_button(place, &modpack.name, cx))
                    .child(mods)
                    .children(self.newer_copy(place, modpack, cloud, cx))
                    .children(self.first_sync(place, modpack, cloud, cx))
                    .children(runs_in)
                    .child(share)
                    .child(stop)
                    .child(self.local_menu(place, modpack, cloud, true, cx)),
            );
        // Around the card, so as not to cover the edges a theme gives it.
        div()
            .debug_selector(|| "applied-pack".into())
            .grid()
            .rounded(theme::radius_card())
            .border(OUTLINE)
            .border_color(theme::palette().positive)
            .child(card)
            .into_any_element()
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
        let buttons = buttons()
            .children(self.newer_copy(place, modpack, cloud, cx))
            .children(self.first_sync(place, modpack, cloud, cx))
            .children(play_button(place, &modpack.name, cx))
            .child(self.apply(place, modpack, cx))
            .child(self.local_menu(place, modpack, cloud, false, cx));
        let badge = cloud.map(|cloud| sync_badge(modpack, cloud));
        let prism = self.prism.read(cx).applied_line(&modpack.name);
        let about = about(&modpack.name, badge, local_facts(modpack))
            .children(prism.map(muted))
            .children(bound_line(&modpack.name, cx).map(muted));
        let open = modpack.clone();
        row(place, id("pack", &modpack.name), about, buttons)
            .map(|row| {
                opens(row, &modpack.name, cx, move || {
                    OpenMods::Local(open.clone())
                })
            })
            .children(self.download(modpack, cx))
            .children(play_activity(&modpack.name, cx))
            .children(notices(modpack, cloud))
            .into_any_element()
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
            let mods = Some(coming.mods.len());
            facts(coming.mod_loader, &coming.version, mods)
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
        let row = row(place, id("pack", &modpack.name), about, buttons());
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
    fn offers_first_sync(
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

    /// The ⋯ menu of a modpack on this computer, without what its row or, if
    /// it is `applied`, its card has as a button.
    fn local_menu(
        &self,
        place: usize,
        modpack: &Arc<LocalModpack>,
        cloud: Option<&CloudPack>,
        applied: bool,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let name = &modpack.name;
        let first_sync = self.offers_first_sync(modpack, cloud, cx);
        let busy = InFlight::<Op>::is_any(cx, |op| match op {
            Op::Update { from: running, .. } | Op::Export { name: running, .. } => running == name,
            Op::Delete(running) => running == name,
            Op::Share(running) => !applied && running == name,
            Op::Sync { modpack, .. } => !first_sync && modpack.name == *name,
            _ => false,
        });
        let button = menu::button(id("more", name), Tone::Neutral, Some(name), busy, cx)
            .debug_selector(move || format!("more-{place}"));
        let list = cx.entity();
        let modpack = modpack.clone();
        let syncs = !first_sync && self.cloud.read(cx).account().is_some();
        button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, cx| {
            let broken = !changeable(&modpack);
            #[cfg(feature = "launcher")]
            let menu = instance_entries(menu, &modpack.name, broken, cx);
            #[cfg(not(feature = "launcher"))]
            let _ = &cx;
            menu.when(!applied, |menu| {
                let (list, modpack) = (list.clone(), modpack.clone());
                menu.item(menu::entry("menu-details", "details", MdIcon::Info, {
                    move |_, cx| {
                        let open = OpenMods::Local(as_it_is_now(&modpack, cx));
                        list.update(cx, |_, cx| cx.emit(open));
                    }
                }))
            })
            .item({
                let modpack = modpack.clone();
                menu::entry(
                    "menu-edit",
                    "editModpack",
                    MdIcon::Edit,
                    move |window, cx| form::edit(as_it_is_now(&modpack, cx), window, cx),
                )
                .disabled(broken)
            })
            .when(syncs, |menu| {
                let modpack = modpack.clone();
                let sync = menu::entry("menu-sync", "syncNow", MdIcon::Sync, move |_, cx| {
                    let op = Op::Sync {
                        modpack: as_it_is_now(&modpack, cx),
                        overwrite: false,
                    };
                    InFlight::start(op, cx);
                });
                menu.item(sync.disabled(broken))
            })
            .when(!applied, |menu| {
                let op = Op::Share(modpack.name.clone());
                let share = menu::entry("menu-share", "share", MdIcon::Share, move |_, cx| {
                    InFlight::start(op.clone(), cx);
                });
                menu.item(share.disabled(broken))
            })
            .item({
                let name = modpack.name.clone();
                menu::entry("menu-export", "export", MdIcon::Archive, move |_, cx| {
                    export(name.clone(), cx)
                })
            })
            .separator()
            .item({
                let name = modpack.name.clone();
                menu::danger_entry("menu-delete", "deleteFromComputer", move |window, cx| {
                    let title = t_with("confirmDeleteModpack", &[("name", &name)]);
                    let text = t("confirmDeleteModpackText");
                    Op::Delete(name.clone()).confirm(title, text, t("delete"), window, cx)
                })
            })
        })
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
        let row = row(place, id("cloud", &record.modpack_id), about, buttons)
            .children(unreadable_cloud(pack));
        match open {
            Some((modpack, link)) => opens(row, &record.name, cx, move || {
                OpenMods::Cloud(modpack.clone(), link.clone())
            })
            .into_any_element(),
            None => row.into_any_element(),
        }
    }

    fn cloud_menu(
        &self,
        place: usize,
        pack: &CloudPack,
        cx: &mut Context<ModpackList>,
    ) -> impl IntoElement + use<> {
        let record = &pack.record;
        let busy = InFlight::<Op>::is_any(cx, |op| match op {
            Op::ShareRaw(running) => running.name == record.name,
            Op::DeleteSynced(running) => *running == record.modpack_id,
            Op::Invite { modpack_id, .. } => *modpack_id == record.modpack_id,
            _ => false,
        });
        let id = id("cloud-more", &record.modpack_id);
        let button = menu::button(id, Tone::Neutral, Some(&record.name), busy, cx)
            .debug_selector(move || format!("more-{place}"));
        let list = cx.entity();
        let pack = pack.clone();
        button.dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
            let record = pack.record.clone();
            menu.when_some(pack.manifest.as_ref().ok(), |menu, modpack| {
                let (list, link) = (list.clone(), record.link());
                let (opened, shared) = (modpack.clone(), modpack.clone());
                menu.item(menu::entry("menu-details", "details", MdIcon::Info, {
                    move |_, cx| {
                        let open = OpenMods::Cloud(opened.clone(), link.clone());
                        list.update(cx, |_, cx| cx.emit(open));
                    }
                }))
                // The op holds every mod, so it is only made by the press.
                .item(menu::entry("menu-share", "share", MdIcon::Share, {
                    move |_, cx| {
                        InFlight::start(Op::ShareRaw(Box::new((*shared).clone())), cx);
                    }
                }))
            })
            .item(menu::entry("menu-invite", "invite", MdIcon::PersonAdd, {
                let id = record.modpack_id.clone();
                move |window, cx| sync_panel::ask_invite(id.clone(), window, cx)
            }))
            .separator()
            .item(menu::danger_entry(
                "menu-delete-synced",
                "deleteFromSync",
                move |window, cx| sync_panel::ask_delete(&record, window, cx),
            ))
        })
    }
}

/// The button that plays the modpack with an instance, while the launcher is
/// shown.
fn play_button(place: usize, name: &str, cx: &mut App) -> Option<Button> {
    #[cfg(feature = "launcher")]
    return crate::launcher::is_shown(cx)
        .then(|| crate::instances::play::modpack_button(&format!("pack-{place}"), name, cx));
    #[cfg(not(feature = "launcher"))]
    {
        let _ = (place, name, cx);
        None
    }
}

/// Which instance the modpack is always played with, if one is.
fn bound_line(name: &str, cx: &mut App) -> Option<SharedString> {
    #[cfg(feature = "launcher")]
    {
        let instances = crate::instances::Instances::global(cx);
        let info = instances.read(cx).played_with(name)?;
        if !info.instance.is_bound_to(name) {
            return None;
        }
        Some(t_with("modpackBoundTo", &[("name", &info.instance.name)]))
    }
    #[cfg(not(feature = "launcher"))]
    {
        let _ = (name, cx);
        None
    }
}

/// The menu entries for the instance the modpack is played with, while the
/// launcher is shown. A `broken` one says no game that an instance could have.
#[cfg(feature = "launcher")]
fn instance_entries(
    menu: gpui_component::menu::PopupMenu,
    pack: &str,
    broken: bool,
    cx: &mut App,
) -> gpui_component::menu::PopupMenu {
    use crate::{
        instances::{Instances, Op},
        pages::{ChooseFor, choose_instance},
    };
    if !crate::launcher::is_shown(cx) {
        return menu;
    }
    let instances = Instances::global(cx);
    let is_bound = instances.read(cx).played_with(pack);
    let is_bound = is_bound.is_some_and(|info| info.instance.is_bound_to(pack));
    let choose = |purpose| {
        let pack = pack.to_string();
        move |window: &mut gpui::Window, cx: &mut App| {
            choose_instance(pack.clone(), purpose, window, cx)
        }
    };
    let play = menu::entry(
        "menu-play-with",
        "playWithInstance",
        MdIcon::PlayArrow,
        choose(ChooseFor::Play),
    );
    let bind = menu::entry(
        "menu-bind",
        "bindModpack",
        MdIcon::SportsEsports,
        choose(ChooseFor::Bind),
    );
    menu.item(play.disabled(broken))
        .item(bind.disabled(broken))
        .when(is_bound, |menu| {
            let pack = pack.to_string();
            menu.item(menu::entry(
                "menu-unbind",
                "unbindModpack",
                MdIcon::Close,
                move |_, cx| {
                    let pack = pack.clone();
                    InFlight::start(Op::Bind { pack, to: None }, cx);
                },
            ))
        })
        .separator()
}

/// What the game or the install that [`play_button`] started does now.
fn play_activity(name: &str, cx: &mut App) -> Option<AnyElement> {
    #[cfg(feature = "launcher")]
    return crate::instances::play::modpack_activity(name, cx);
    #[cfg(not(feature = "launcher"))]
    {
        let _ = (name, cx);
        None
    }
}

/// How thick the line around the applied modpack's card is.
const OUTLINE: Pixels = px(2.);

fn card_id(pack: &Pack, cx: &Context<ModpackList>) -> CardId {
    let item = match pack {
        Modpack::Local(local) | Modpack::Both(local, _) => id("pack", &local.name),
        Modpack::Cloud(cloud) => id("cloud", &cloud.record.modpack_id),
    };
    CardId::of(item, cx)
}

/// The id of a pack's `part`. It stays the pack's when the rows change places.
fn id(part: &str, pack: &str) -> SharedString {
    format!("{part}:{pack}").into()
}

/// `modpack` as it was read last. A menu keeps the one it was opened with.
fn as_it_is_now(modpack: &Arc<LocalModpack>, cx: &mut App) -> Arc<LocalModpack> {
    let packs = LocalPacks::global(cx);
    packs
        .read(cx)
        .named(&modpack.name)
        .unwrap_or(modpack)
        .clone()
}

/// Whether `modpack` is a folder without a manifest, as a download makes it
/// before anything else.
fn is_arriving(modpack: &LocalModpack) -> bool {
    modpack.version == NO_VERSION && modpack.mods.is_empty() && modpack.manifest_error.is_none()
}

/// The facts of the copy in Quadrant Sync.
fn cloud_facts(pack: &CloudPack) -> String {
    let record = &pack.record;
    let mods = pack.manifest.as_ref().ok().map(|pack| pack.mods.len());
    facts(record.mod_loader, &record.minecraft_version, mods)
}

/// Whether the copy in Quadrant Sync was synced after `modpack` was, as the
/// host decides when it is told of a push. A modpack that never was only has
/// the same name.
fn is_newer(cloud: &CloudPack, modpack: &LocalModpack) -> bool {
    let synced = modpack.synced_at();
    synced.is_some_and(|synced| cloud.record.synced_at().timestamp() > synced.timestamp())
}

fn sync_badge(modpack: &LocalModpack, cloud: &CloudPack) -> Div {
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

/// A pack's row: what it is, then its buttons, which move below that where
/// both don't fit side by side.
fn row(place: usize, id: SharedString, about: Div, buttons: Div) -> Stateful<Div> {
    v_flex()
        .id(id)
        .debug_selector(move || format!("pack-{place}"))
        .py_3()
        .pl_5()
        .pr_3()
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

/// Has a press on `row`, or Enter on it, open the Details of the pack `name`.
fn opens(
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

/// A row's buttons. A press between them isn't one on the row.
fn buttons() -> Div {
    h_flex()
        .flex_wrap()
        .gap_2()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// A row's name with its badge, over the facts.
fn about(name: &str, badge: Option<Div>, facts: String) -> Div {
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

/// Why `modpack` can't be changed, or its copy in Quadrant Sync can't be
/// installed.
fn notices(modpack: &LocalModpack, cloud: Option<&CloudPack>) -> Vec<AnyElement> {
    let local = unreadable_notice(modpack).map(IntoElement::into_any_element);
    let cloud = cloud.and_then(unreadable_cloud);
    let cloud = cloud.map(IntoElement::into_any_element);
    local.into_iter().chain(cloud).collect()
}

/// Asks where to save the export of the modpack `name`, then exports there.
fn export(name: String, cx: &mut App) {
    let folder = dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_default();
    let chosen = cx.prompt_for_new_path(&folder, Some(&format!("{name}.quadrantExport.zip")));
    cx.spawn(async move |cx| match dialog_choice(chosen.await) {
        Ok(Some(to)) => {
            cx.update(|cx| InFlight::start(Op::Export { name, to }, cx));
        }
        Ok(None) => {}
        Err(error) => cx.update(|cx| {
            snackbar::show(cx, SnackbarKind::Error, describe(error));
        }),
    })
    .detach();
}
