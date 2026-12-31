//! How the page looks: the picked skin from both sides, with what can be done
//! to it, beside the library and the player's capes.

use gpui::{
    Anchor, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Rgba, SharedString, StatefulInteractiveElement as _, Styled as _, Window,
    accesskit::Role, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    Icon, h_flex, menu::DropdownMenu as _, scroll::ScrollableElement as _, v_flex,
};
use quadrant_core::account::minecraft::{
    skin_image::{FIGURE, SkinModel},
    skins::SkinChange,
};

use super::{
    Back, Change, Figures, Kept, Op, SkinsPage, Worn, account, delete, is_busy, open_folder, rename,
};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    loadable::Loadable,
    ops::{InFlight, opener},
    pages::{
        modpacks::menu::{button as menu_button, danger_entry, entry},
        muted,
        search::controls::option_chip,
    },
    prefs::Prefs,
    theme::{self, Colors, Tone},
    widgets::{self, Round},
};

/// How wide the skins are drawn, in rems. They are twice as high.
const SMALL_WIDTH: f32 = 3.;
const LARGE_WIDTH: f32 = 6.5;

fn heading(label: &str) -> Div {
    widgets::heading(t(label))
        .px_1()
        .text_lg()
        .font_weight(FontWeight::EXTRA_BOLD)
}

fn figure(picture: &super::Picture, width: f32) -> impl IntoElement {
    let height = width * (FIGURE.1 / FIGURE.0) as f32;
    picture.element().w(rems(width)).h(rems(height))
}

/// A round sign in an upper corner of a tile.
fn mark(icon: MdIcon, fill: Rgba, color: Rgba) -> Div {
    div()
        .absolute()
        .top_2()
        .rounded_full()
        .bg(fill)
        .p_0p5()
        .child(Icon::new(icon).size_3().text_color(color))
}

impl SkinsPage {
    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let back =
            widgets::round_button("back", Tone::Control, MdIcon::ArrowBack, Round::Toolbar, cx)
                .debug_selector(|| "back".into())
                .accessibility_label(t("backToAccount"))
                .tooltip(t("backToAccount"))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(Back)));
        let label = t("skinAdd");
        let add = widgets::wide_button("skin-add", Tone::Positive, label, MdIcon::Add, cx)
            .debug_selector(|| "skin-add".into());
        let adds = |op: &Op| matches!(op, Op::Add(_));
        let add = opener(add, adds, |page: &mut Self, _, cx| page.add(cx), cx);
        let id = self.id;
        let knows = self.wardrobe().is_some();
        let has_skin = self.wardrobe().is_some_and(|worn| worn.look.skin.is_some());
        let changes = InFlight::<Op>::is_any(cx, Op::changes_look);
        let takes_off = InFlight::<Op>::is_any(cx, |op| matches!(op, Op::TakeOff(_)));
        let more = menu_button("skins-more", Tone::Control, None, takes_off, cx)
            .debug_selector(|| "skins-more".into())
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                menu.when(knows, |menu| {
                    let press = move |_: &mut Window, cx: &mut gpui::App| {
                        InFlight::start(Op::TakeOff(id), cx);
                    };
                    let reset = entry("skins-menu-reset", "skinReset", MdIcon::Refresh, press);
                    menu.item(reset.disabled(!has_skin || changes))
                })
                .item(entry(
                    "skins-menu-folder",
                    "skinsOpenFolder",
                    MdIcon::Folder,
                    |_, cx| open_folder(cx),
                ))
            });
        widgets::panel().w_full().p_4().child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap_3()
                .child(back)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(rems(12.))
                        .child(
                            widgets::heading(Prefs::hide(&self.name, cx))
                                .text_xl()
                                .font_weight(FontWeight::EXTRA_BOLD),
                        )
                        .child(muted(t("skinsHint"))),
                )
                .child(h_flex().gap_2().child(add).child(more)),
        )
    }

    /// The skin that is looked at, from both sides.
    fn render_shown(&self, figures: &Figures, cx: &mut Context<Self>) -> Div {
        let skin = figures.skin.clone();
        let is_busy = is_busy(&skin)(cx);
        let is_worn = self.worn_file() == Some(&skin.file);
        let is_synced = self.is_synced(&skin);
        let arms = |id: &'static str, label, model| {
            let is_model = skin.model == model;
            let file = skin.file.clone();
            option_chip(id, t(label), None, is_model, is_busy)
                .debug_selector(move || id.into())
                .when(!is_model && !is_busy, |this| {
                    this.on_click(cx.listener(move |_, _, _, cx| {
                        let file = file.clone();
                        let change = SkinChange {
                            model: Some(model),
                            ..SkinChange::default()
                        };
                        InFlight::start(Op::Change { file, change }, cx);
                    }))
                })
        };
        let arms = h_flex()
            .flex_wrap()
            .justify_center()
            .gap_2()
            .child(arms("skin-wide", "skinWide", SkinModel::Classic))
            .child(arms("skin-slim", "skinSlim", SkinModel::Slim));
        let more = menu_button("skin-more", Tone::Control, Some(skin.name()), is_busy, cx)
            .debug_selector(|| "skin-more".into())
            .dropdown_menu_with_anchor(Anchor::TopRight, {
                let skin = skin.clone();
                move |menu, _, _| {
                    let (renamed, deleted) = (skin.clone(), skin.clone());
                    menu.item(entry(
                        "skin-menu-rename",
                        "rename",
                        MdIcon::Edit,
                        move |window, cx| rename(&renamed, window, cx),
                    ))
                    .separator()
                    .item(danger_entry(
                        "skin-menu-delete",
                        "delete",
                        move |window, cx| delete(&deleted, is_worn, is_synced, window, cx),
                    ))
                }
            });
        v_flex()
            .w_full()
            .gap_3()
            .items_center()
            .child(
                h_flex()
                    .gap_4()
                    .child(figure(&figures.front, LARGE_WIDTH))
                    .child(figure(&figures.back, LARGE_WIDTH)),
            )
            .child(
                h_flex()
                    .max_w_full()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::BOLD)
                            .child(skin.name().to_string()),
                    )
                    .child(more),
            )
            .child(arms)
    }

    /// Puts on what is picked, or says why that can't be done now.
    fn render_change(&self, cx: &mut Context<Self>) -> Div {
        let place = v_flex().w_full().gap_3().items_center().text_center();
        match &self.worn {
            Worn::Reading => place
                .child(widgets::spinner())
                .child(muted(t("skinsReading"))),
            Worn::Locked => {
                let id = self.id;
                let unlock = widgets::small_pill_button(
                    "skins-unlock",
                    Tone::Primary,
                    t("minecraftUnlock"),
                    None,
                    cx,
                )
                .debug_selector(|| "skins-unlock".into());
                let unlocks = move |op: &account::Op| matches!(op, account::Op::Unlock(other, _) if *other == id);
                let ask = |page: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                    page.unlock(window, cx)
                };
                place
                    .child(muted(t("minecraftLocked")))
                    .child(opener(unlock, unlocks, ask, cx))
            }
            Worn::Failed(why) => place.child(muted(why.clone())).child(
                widgets::small_pill_button(
                    "skins-try-again",
                    Tone::Primary,
                    t("tryAgain"),
                    None,
                    cx,
                )
                .debug_selector(|| "skins-try-again".into())
                .on_click(cx.listener(|page, _, _, cx| page.ask(cx))),
            ),
            Worn::Known(wardrobe) => {
                let label = match self.change() {
                    Change::Nothing => None,
                    Change::Skin => Some("skinUse"),
                    Change::Cape => Some("capeUse"),
                    Change::NoCape => Some("capeTakeOff"),
                };
                let changes = InFlight::<Op>::is_any(cx, Op::changes_look);
                let nothing = match (&self.figures, &wardrobe.look.skin) {
                    (Some(_), _) => "skinWorn",
                    (None, None) => "skinWornDefault",
                    (None, Some(_)) => "skinPick",
                };
                place
                    .when(wardrobe.is_paused, |this| {
                        this.child(
                            div()
                                .debug_selector(|| "skins-paused".into())
                                .child(widgets::warning_note(t("errorMinecraftTooManyChanges"))),
                        )
                    })
                    .map(|this| match label {
                        Some(label) => this.child(
                            widgets::small_pill_button(
                                "skin-use",
                                Tone::Positive,
                                t(label),
                                None,
                                cx,
                            )
                            .debug_selector(|| "skin-use".into())
                            .loading(changes)
                            .on_click(cx.listener(|page, _, _, cx| page.wear(cx))),
                        ),
                        None => this.child(muted(t(nothing))),
                    })
            }
        }
    }

    fn render_tile(&self, index: usize, kept: &Kept, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        let file = kept.skin.file.clone();
        let is_worn = self.worn_file() == Some(&file);
        let is_shown = self
            .figures
            .as_ref()
            .is_some_and(|figures| figures.skin.file == file);
        let named = [("name", kept.skin.name())];
        let label: SharedString = if is_worn {
            t_with("skinWornNamed", &named)
        } else {
            kept.skin.name().to_string().into()
        };
        let is_synced = self.is_synced(&kept.skin);
        let label = if is_synced {
            t_with("skinSyncedNamed", &[("name", &label)])
        } else {
            label
        };
        let outline = match (is_worn, is_shown) {
            (true, _) => p.positive,
            (_, true) => p.primary,
            _ => p.card,
        };
        let tile = v_flex()
            .id(("skin", index))
            .debug_selector(move || format!("skin-{index}"))
            .role(Role::Button)
            .aria_label(label)
            .relative()
            .w(rems(7.75))
            .p_2()
            .gap_2()
            .items_center()
            .tab_index(0)
            .focus_visible(|this| this.bg(p.card_hover))
            .cursor_pointer()
            .rounded(theme::radius_card())
            .border_2()
            .border_color(outline)
            .on_click(cx.listener(move |page, _, _, cx| page.pick(file.clone(), cx)));
        let colors = Colors::new(p.card, p.card_hover, p.text);
        widgets::glow(tile, colors)
            .child(figure(&kept.figure, SMALL_WIDTH))
            .child(
                div()
                    .w_full()
                    .truncate()
                    .text_center()
                    .text_sm()
                    .font_weight(FontWeight::BOLD)
                    .child(kept.skin.name().to_string()),
            )
            .when(is_synced, |this| {
                let mark = mark(MdIcon::Cloud, p.synced_badge_fill, p.synced_badge_text);
                let selector = format!("skin-synced-{index}");
                this.child(mark.left_2().debug_selector(move || selector))
            })
            .when(is_worn, |this| {
                this.child(mark(MdIcon::Check, p.positive, p.on_positive).right_2())
            })
    }

    fn render_library(&self, cx: &mut Context<Self>) -> Div {
        let body = match &self.library {
            Loadable::Idle | Loadable::Loading => {
                h_flex().p_4().justify_center().child(widgets::spinner())
            }
            Loadable::Failed(error) => {
                let failed = div().px_1().text_color(theme::palette().text_danger);
                failed.child(error.clone())
            }
            Loadable::Ready(library) if library.is_empty() => muted(t("skinsNone")).px_1(),
            Loadable::Ready(library) => {
                let tiles = library.iter().enumerate();
                let tiles: Vec<_> = tiles
                    .map(|(index, kept)| self.render_tile(index, kept, cx).into_any_element())
                    .collect();
                h_flex().flex_wrap().items_start().gap_2p5().children(tiles)
            }
        };
        v_flex()
            .w_full()
            .gap_3()
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .justify_between()
                    .gap_2()
                    .child(heading("skins"))
                    .children(self.render_count().map(|count| count.px_1())),
            )
            .children(self.render_sync_failed(cx))
            .child(body)
    }

    /// The capes, once Minecraft told whether there are some.
    fn render_capes(&self, cx: &mut Context<Self>) -> Option<Div> {
        let wardrobe = self.wardrobe()?;
        let shown = self.shown_cape();
        let chip = |index: usize, label: SharedString, cape: Option<String>| {
            let selector = format!("cape-{index}");
            option_chip(
                ("cape", index),
                label,
                None,
                shown == cape.as_deref(),
                false,
            )
            .debug_selector(move || selector)
            .on_click(cx.listener(move |page, _, _, cx| page.pick_cape(cape.clone(), cx)))
        };
        let capes = &wardrobe.look.capes;
        let chips: Vec<_> = capes
            .iter()
            .enumerate()
            .map(|(index, cape)| chip(index + 1, cape.name.clone().into(), Some(cape.id.clone())))
            .collect();
        let none = (!chips.is_empty()).then(|| chip(0, t("capeNone"), None));
        Some(
            v_flex()
                .w_full()
                .gap_3()
                .child(heading("cape"))
                .when(chips.is_empty(), |this| {
                    this.child(muted(t("capesNone")).px_1())
                })
                .child(h_flex().flex_wrap().gap_2().children(none).children(chips)),
        )
    }
}

impl Render for SkinsPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self
            .figures
            .as_ref()
            .map(|figures| self.render_shown(figures, cx));
        let syncing = self.figures.as_ref();
        let syncing = syncing.and_then(|figures| self.render_syncing(&figures.skin, cx));
        let header = self.render_header(cx).into_any_element();
        let look = widgets::panel()
            .debug_selector(|| "skins-look".into())
            .flex_none()
            .w(rems(17.))
            .p_4()
            .flex()
            .flex_col()
            .gap_4()
            .children(shown)
            .child(self.render_change(cx))
            .children(syncing);
        let choice = widgets::panel()
            .debug_selector(|| "skins-choice".into())
            .flex_1()
            .min_w(rems(18.))
            .p_4()
            .flex()
            .flex_col()
            .gap_5()
            .child(self.render_library(cx))
            .children(self.render_capes(cx));
        div()
            .id("skins-page")
            .debug_selector(|| "skins-page".into())
            .size_full()
            .overflow_y_scrollbar()
            .child(
                v_flex()
                    .w_full()
                    .px_4()
                    .pt_2()
                    .pb_5()
                    .gap_3()
                    .child(header)
                    .child(
                        h_flex()
                            .w_full()
                            .flex_wrap()
                            .items_start()
                            .gap_3()
                            .child(look)
                            .child(choice),
                    ),
            )
    }
}
