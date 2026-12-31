//! The bars over the list: the search with what is done with all mods, and what
//! is done with the selected ones.

use gpui::{
    Anchor, AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, accesskit::Toggled,
    div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, h_flex, input::Input, menu::DropdownMenu as _, tooltip::Tooltip};
use quadrant_core::modpacks::items::{PackItem, RulesChange};

use super::{ModsTab, Shown};
use crate::{
    app,
    assets::MdIcon,
    i18n::{t, t_count},
    ops,
    pages::{Target, add_files, modpacks::menu::entry, search::logic::ContentType},
    theme::{self, Colors, Tone},
    widgets::{self, Button, Round},
};

impl ModsTab {
    pub(super) fn toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.selection.is_some() {
            return self.selection_bar(cx);
        }
        // What there is to do without mods is in the empty list.
        if self.rows.is_empty() {
            return div().into_any_element();
        }
        let bar = h_flex().flex_wrap().gap_2().pl_6().pr_8().pb_4();
        bar.child(self.search_field(cx))
            .when(self.is_changeable(), |this| {
                let select = widgets::pill_button("select", Tone::Control, t("select"), None, cx)
                    .debug_selector(|| "select".into())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.selection = Some(Vec::new());
                        cx.notify();
                    }));
                this.child(self.updates_button(cx))
                    .child(select)
                    .child(self.add_button(cx))
            })
            .into_any_element()
    }

    fn search_field(&self, cx: &mut Context<Self>) -> gpui::Div {
        let p = theme::palette();
        let is_empty = self.search.read(cx).value().is_empty();
        let clear = Colors {
            hover_label: p.text_bright,
            ..Colors::new(p.control_hover.alpha(0.), p.control_hover, p.text_muted)
        };
        let input = Input::new(&self.search)
            .appearance(false)
            .aria_label(self.search_name())
            .prefix(Icon::new(MdIcon::Search).size_4().text_color(p.text_muted))
            .when(!is_empty, |this| {
                this.suffix(
                    div()
                        .id("clear-find")
                        .flex()
                        .items_center()
                        .justify_center()
                        .size_7()
                        .rounded(theme::radius_pill())
                        .cursor_pointer()
                        .map(|this| widgets::glow(this, clear))
                        .tooltip(|window, cx| Tooltip::new(t("clearSearch")).build(window, cx))
                        .child(Icon::new(MdIcon::Close).size_4())
                        .on_click(cx.listener(|this, _, window, cx| this.clear_search(window, cx))),
                )
            })
            .h_10()
            .pl_3p5()
            .pr_2()
            .rounded(theme::radius_pill())
            .map(theme::field)
            .text_sm()
            .font_weight(FontWeight::BOLD);
        div().flex_1().flex_basis(rems(11.)).min_w_0().child(input)
    }

    /// Empties the search field and leaves the cursor in it.
    pub(super) fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| {
            search.set_value(String::new(), window, cx);
            search.focus(window, cx);
        });
    }

    fn updates_button(&self, cx: &mut Context<Self>) -> Button {
        let label = match self.updates.count() {
            0 => t("updates"),
            count => t_count("updatesFound", count, &[]),
        };
        let icon = Icon::new(MdIcon::Update).size_5();
        widgets::pill_button("updates", Tone::Control, label, None, cx)
            .debug_selector(|| "updates".into())
            .icon(icon)
            .on_click(cx.listener(|this, _, _, cx| this.open_updates(None, cx)))
    }

    /// The main thing to do here, with the other way to do it beside it.
    pub(super) fn add_button(&self, cx: &mut Context<Self>) -> gpui::Div {
        let name = self.name.clone();
        let more = widgets::filled("add-from", Tone::Positive, cx)
            .debug_selector(|| "add-from".into())
            .h_10()
            .px_2()
            .rounded_l(px(0.))
            .child(Icon::new(MdIcon::ExpandMore).size_5())
            .accessibility_label(t("addModsFrom"))
            .tooltip(t("addModsFrom"))
            .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                let disk = name.clone();
                let search = [
                    ("add-search", "addModsSearch", ContentType::Mods),
                    ("add-packs", "addPacksSearch", ContentType::ResourcePacks),
                    ("add-shaders", "addShadersSearch", ContentType::Shaders),
                ];
                let menu = search.into_iter().fold(menu, |menu, (id, label, content)| {
                    let name = name.clone();
                    menu.item(entry(id, label, MdIcon::Search, move |window, cx| {
                        app::add_to(name.clone(), content, window, cx);
                    }))
                });
                menu.item(entry(
                    "add-disk",
                    "addModsFromDisk",
                    MdIcon::Computer,
                    move |window, cx| {
                        let target = Target::of_modpack(&disk, cx);
                        add_files::choose(Some(target), window, cx);
                    },
                ))
            });
        let name = self.name.clone();
        let add = widgets::pill_button("add-mods", Tone::Positive, t("addMods"), None, cx)
            .debug_selector(|| "add-mods".into())
            .icon(Icon::new(MdIcon::Add).size_5())
            .pr_3()
            .rounded_r(px(0.))
            .on_click(move |_, window, cx| {
                app::add_to(name.clone(), ContentType::Mods, window, cx)
            });
        h_flex().flex_none().gap(px(1.)).child(add).child(more)
    }

    fn selection_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let selection = self.selection.clone().unwrap_or_default();
        let picked: Vec<_> = selection.iter().filter_map(|item| self.row(item)).collect();
        let found = self.found(cx);
        let every: Vec<_> = found
            .iter()
            .map(|&place| self.rows[place].item.clone())
            .collect();
        let all = !every.is_empty() && every.iter().all(|item| selection.contains(item));
        let frozen = self.is_frozen(cx) || picked.iter().any(|row| self.is_busy(&row.item, cx));
        let nothing = picked.is_empty();
        let on = !picked.iter().any(|row| self.is_on(row));
        let listed: Vec<PackItem> = picked
            .iter()
            .filter(|row| row.listed.is_some())
            .map(|row| row.item.clone())
            .collect();
        let locked = !listed.is_empty()
            && picked
                .iter()
                .all(|row| row.listed.is_none() || row.state.locked);
        let count = t_count("modsSelected", picked.len(), &[]);
        let button = |name: &'static str, tone, label, cx: &App| {
            widgets::small_pill_button(name, tone, label, None, cx)
                .debug_selector(move || name.into())
        };
        let state = match (all, picked.is_empty()) {
            (true, _) => Toggled::True,
            (false, true) => Toggled::False,
            (false, false) => Toggled::Mixed,
        };
        // Over the ticks of the rows.
        let select_all = widgets::tick_row("select-all", t("installedContentSelectAll"), state)
            .debug_selector(|| "select-all".into())
            .w_auto()
            .h_10()
            .ml(rems(1.2))
            .child(div().font_weight(FontWeight::EXTRA_BOLD).child(count))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.selection = Some(if all { Vec::new() } else { every.clone() });
                cx.notify();
            }));
        let switched: Vec<_> = picked
            .iter()
            .filter(|row| self.is_on(row) != on && !row.is_missing())
            .map(|row| row.item.clone())
            .collect();
        let switch = button(
            "selected-switch",
            Tone::Control,
            t(if on { "turnOn" } else { "turnOff" }),
            cx,
        )
        .map(widgets::disabled_when(frozen || switched.is_empty()))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.switch(switched.clone(), on, window, cx);
        }));
        let updated = listed.clone();
        let update = button("selected-update", Tone::Control, t("update"), cx)
            .map(widgets::disabled_when(listed.is_empty() || locked))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_updates(Some(updated.clone()), cx);
            }));
        let no_items = listed.is_empty();
        let lock = button(
            "selected-lock",
            Tone::Control,
            t(if locked { "allowUpdates" } else { "noUpdates" }),
            cx,
        )
        .map(widgets::disabled_when(no_items))
        .on_click(cx.listener(move |this, _, _, cx| {
            let rules = RulesChange {
                locked: Some(!locked),
                ..RulesChange::default()
            };
            this.set_rules(listed.clone(), rules, cx);
        }));
        let deleted = selection.clone();
        let delete = button("selected-delete", Tone::Destructive, t("delete"), cx)
            .map(widgets::disabled_when(frozen || nothing))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.delete(deleted.clone(), window, cx);
            }));
        let done = button("selected-done", Tone::Primary, t("missingDone"), cx).on_click(
            cx.listener(|this, _, _, cx| {
                this.selection = None;
                cx.notify();
            }),
        );
        h_flex()
            .debug_selector(|| "selection-bar".into())
            .items_start()
            .gap_2()
            .pl_6()
            .pr_8()
            .pb_4()
            .child(select_all)
            .child(
                h_flex()
                    .flex_1()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .children([switch, update, lock, delete, done]),
            )
            .into_any_element()
    }

    /// The bar over what is more than the list of mods.
    pub(super) fn inside_bar(
        &self,
        title: gpui::SharedString,
        about: gpui::SharedString,
        action: Option<Button>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let back = widgets::round_button(
            "back-to-mods",
            Tone::Control,
            MdIcon::ArrowBack,
            Round::Toolbar,
            cx,
        )
        .debug_selector(|| "back-to-mods".into())
        .accessibility_label(t("backToMods"))
        .tooltip(t("backToMods"))
        .on_click(cx.listener(|this, _, _, cx| this.show(Shown::Mods, cx)));
        h_flex()
            .mx_4()
            .mb_4()
            .p_4()
            .gap_4()
            .rounded(theme::radius_card())
            .bg(theme::palette().surface)
            .child(back)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        widgets::heading(title)
                            .truncate()
                            .text_xl()
                            .font_weight(FontWeight::EXTRA_BOLD),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_sm()
                            .text_color(theme::palette().text_muted)
                            .child(about),
                    ),
            )
            .children(action)
            .into_any_element()
    }

    pub(super) fn uploads_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        self.inside_bar(t("uploadUnknownMods"), self.name.clone().into(), None, cx)
    }

    /// The button that installs the ticked updates.
    pub(super) fn update_button(&self, cx: &mut Context<Self>) -> Button {
        let name = self.name.clone();
        let count = self.updates.ticked().count();
        let label = match count {
            0 => t("update"),
            _ => t_count("updateCount", count, &[]),
        };
        let frozen = self.is_frozen(cx);
        let button = widgets::pill_button("update-ticked", Tone::Positive, label, None, cx)
            .debug_selector(|| "update-ticked".into())
            .icon(Icon::new(MdIcon::Update).size_5());
        let runs = move |op: &super::PackOp| {
            op.modpack == name && matches!(op.change, super::Change::Update(_))
        };
        ops::opener(button, runs, |this, _, cx| this.update_ticked(cx), cx)
            .map(widgets::disabled_when(count == 0 || frozen))
    }
}
