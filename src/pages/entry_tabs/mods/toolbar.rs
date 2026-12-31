//! The bars over the list: the search with what is done with all mods, and what
//! is done with the selected ones.

use gpui::{
    Anchor, AnyElement, App, Context, FontWeight, InteractiveElement as _, IntoElement as _,
    ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{Icon, h_flex, input::Input, menu::DropdownMenu as _, tooltip::Tooltip};
use quadrant_core::modpacks::items::{PackItem, RulesChange};

use super::{ModsTab, Shown, from_disk};
use crate::{
    app,
    assets::MdIcon,
    i18n::{t, t_count},
    ops,
    pages::modpacks::menu::entry,
    theme::{self, Colors, Tone},
    widgets::{self, Button, Round},
};

impl ModsTab {
    pub(super) fn toolbar(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.selection.is_some() {
            return self.selection_bar(cx);
        }
        let changeable = self.is_changeable();
        let bar = h_flex().flex_wrap().gap_2().px_4().pb_4();
        bar.child(self.search_field(cx))
            .when(changeable, |this| {
                this.when(!self.rows.is_empty(), |this| {
                    this.child(self.updates_button(cx)).child(
                        widgets::pill_button("select", Tone::Control, t("select"), None, cx)
                            .debug_selector(|| "select".into())
                            .map(widgets::disabled_when(!self.is_selectable()))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.selection = Some(Vec::new());
                                cx.notify();
                            })),
                    )
                })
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
            .aria_label(t("findMod"))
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
    fn add_button(&self, cx: &mut Context<Self>) -> gpui::Div {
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
                let (search, disk) = (name.clone(), name.clone());
                menu.item(entry(
                    "add-search",
                    "addModsSearch",
                    MdIcon::Search,
                    move |window, cx| app::add_mods(search.clone(), window, cx),
                ))
                .item(entry(
                    "add-disk",
                    "addModsFromDisk",
                    MdIcon::Computer,
                    move |window, cx| from_disk::pick(disk.clone(), window, cx),
                ))
            });
        let name = self.name.clone();
        let add = widgets::pill_button("add-mods", Tone::Positive, t("addMods"), None, cx)
            .debug_selector(|| "add-mods".into())
            .icon(Icon::new(MdIcon::Add).size_5())
            .pr_3()
            .rounded_r(px(0.))
            .on_click(move |_, window, cx| app::add_mods(name.clone(), window, cx));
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
        let all = every.iter().all(|item| selection.contains(item));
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
        let button = |name: &'static str, label, icon: Option<MdIcon>, cx: &App| {
            widgets::small_pill_button(name, Tone::Control, label, None, cx)
                .debug_selector(move || name.into())
                .when_some(icon, |this, icon| this.icon(Icon::new(icon).size_4()))
        };
        let select_all = button(
            "select-all",
            t(if all {
                "selectNone"
            } else {
                "installedContentSelectAll"
            }),
            None,
            cx,
        )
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
            t(if on { "turnOn" } else { "turnOff" }),
            None,
            cx,
        )
        .map(widgets::disabled_when(frozen || switched.is_empty()))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.switch(switched.clone(), on, window, cx);
        }));
        let updated = listed.clone();
        let update = button("selected-update", t("update"), Some(MdIcon::Update), cx)
            .map(widgets::disabled_when(listed.is_empty() || locked))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.open_updates(Some(updated.clone()), cx);
            }));
        let no_items = listed.is_empty();
        let lock = button(
            "selected-lock",
            t(if locked { "allowUpdates" } else { "noUpdates" }),
            Some(MdIcon::Lock),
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
        let delete =
            widgets::small_pill_button("selected-delete", Tone::Destructive, t("delete"), None, cx)
                .debug_selector(|| "selected-delete".into())
                .icon(Icon::new(MdIcon::Delete).size_4())
                .map(widgets::disabled_when(frozen || nothing))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.delete(deleted.clone(), window, cx);
                }));
        let done =
            widgets::small_pill_button("selected-done", Tone::Primary, t("missingDone"), None, cx)
                .debug_selector(|| "selected-done".into())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.selection = None;
                    cx.notify();
                }));
        h_flex()
            .debug_selector(|| "selection-bar".into())
            .flex_wrap()
            .gap_2()
            .px_4()
            .pb_4()
            .child(
                div()
                    .mr_auto()
                    .pr_2()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(count),
            )
            .children([select_all, switch, update, lock, delete, done])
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
