//! What stands over the list: the search and the buttons for all packs, or for
//! the ticked ones, and the kinds of pack.

use gpui::{
    App, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, h_flex, input::Input, menu::PopupMenu};

use super::{
    InstalledContentPage,
    model::{Row, SectionFiles, SectionRef, Selection, Tab},
    op::{Op, RuleChange},
    places,
    row::copy_button,
};
use crate::{
    app,
    assets::MdIcon,
    i18n::{t, t_count, t_with},
    ops::InFlight,
    pages::{
        modpacks::menu,
        recently_deleted,
        search::{
            controls::{option_in, option_row},
            logic::ContentType,
        },
    },
    theme::{self, Tone},
    widgets,
};

impl InstalledContentPage {
    pub(super) fn render_bar(
        &self,
        is_roomy: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let bar = h_flex().flex_wrap().mx_8().mt_4().gap_2();
        match &self.selection {
            Some(selection) => self.render_selection(bar, selection, is_roomy, cx),
            None => self.render_toolbar(bar, cx),
        }
    }

    fn render_toolbar(&self, bar: gpui::Div, cx: &mut Context<Self>) -> gpui::Div {
        let ops = InFlight::<Op>::global(cx);
        let is_checking = ops.read(cx).any(|op| matches!(op, Op::Check(_)));
        let is_updating = ops.read(cx).any(|op| matches!(op, Op::Update(_)));
        let none = self.is_empty();
        let search = Input::new(&self.search).appearance(false);
        let search = theme::field(search.h_10().rounded(theme::radius_pill())).px_4();
        let update = match self.updates {
            0 => widgets::wide_button("check", Tone::Control, t("packsCheck"), MdIcon::Update, cx)
                .debug_selector(|| "check".into())
                .loading(is_checking)
                .map(widgets::disabled_when(none))
                .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
            count => widgets::wide_button(
                "update-all",
                Tone::Control,
                t_with("packsUpdateCount", &[("count", &count.to_string())]),
                MdIcon::Update,
                cx,
            )
            .debug_selector(|| "update-all".into())
            .loading(is_updating)
            .on_click(cx.listener(|this, _, _, cx| {
                let all = super::all_files(this.listed());
                InFlight::start(Op::Update(this.updates_of(&all)), cx);
            })),
        };
        let select = widgets::small_pill_button("select", Tone::Control, t("select"), None, cx)
            .debug_selector(|| "select".into())
            .map(widgets::disabled_when(none))
            .on_click(cx.listener(|this, _, _, cx| {
                this.selection = Some(Selection::default());
                cx.notify();
            }));
        bar.child(div().flex_1().flex_basis(rems(8.)).min_w_0().child(search))
            .child(update)
            .child(select)
            .child(self.render_add(cx))
            .child(self.render_more(is_checking && self.updates > 0, cx))
    }

    fn render_add(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = cx.entity();
        widgets::small_pill_button("add", Tone::Positive, t("packsAdd"), None, cx)
            .icon(Icon::new(MdIcon::Add).size_4())
            .debug_selector(|| "add".into())
            .with_menu(move |menu, _, cx| {
                let content = match page.read(cx).shown.tab {
                    Tab::Shaders => ContentType::Shaders,
                    Tab::All | Tab::ResourcePacks => ContentType::ResourcePacks,
                };
                let page = page.clone();
                menu.item(menu::entry(
                    "add-from-search",
                    "packsAddFromSearch",
                    MdIcon::Search,
                    move |window, cx| app::search_for(content, window, cx),
                ))
                .item(menu::entry(
                    "add-from-files",
                    "packsAddFromFiles",
                    MdIcon::Computer,
                    move |window, cx| {
                        page.update(cx, |this, cx| this.add_files(window, cx));
                    },
                ))
            })
    }

    fn render_more(&self, is_busy: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = cx.entity();
        menu::button("packs-menu", Tone::Control, None, is_busy, cx)
            .debug_selector(|| "packs-menu".into())
            .with_menu(move |menu, _, cx| {
                let (reload, check) = (page.clone(), page.clone());
                // Otherwise the button beside it does this.
                let checks = page.read(cx).updates > 0;
                menu.item(menu::entry(
                    "packs-reload",
                    "reload",
                    MdIcon::Refresh,
                    move |_, cx| reload.update(cx, |this, cx| this.reload(cx)),
                ))
                .when(checks, |menu| {
                    let press = move |_: &mut _, cx: &mut App| {
                        check.update(cx, |this, cx| this.check(cx));
                    };
                    menu.item(menu::entry(
                        "packs-check",
                        "packsCheck",
                        MdIcon::Update,
                        press,
                    ))
                })
                .item(menu::entry(
                    "packs-deleted",
                    "recentlyDeleted",
                    MdIcon::Delete,
                    recently_deleted::open,
                ))
            })
    }

    fn render_selection(
        &self,
        bar: gpui::Div,
        selection: &Selection,
        is_roomy: bool,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let files = selection.groups();
        let held = files
            .iter()
            .any(|group| Self::is_held(&group.section.location, cx));
        let none = selection.is_empty();
        let button = |id: &'static str, tone, label, icon, cx: &App| {
            let button = match is_roomy {
                true => widgets::wide_button(id, tone, t(label), icon, cx),
                false => widgets::small_pill_button(id, tone, t(label), None, cx),
            };
            button.debug_selector(move || id.into())
        };
        let has_updates = !self.updates_of(files).is_empty();
        let keeps_all = self.without_modpacks(files).is_empty();
        let chosen = |this: &Self| match &this.selection {
            Some(selection) => selection.groups().to_vec(),
            None => Vec::new(),
        };
        let update = has_updates.then(|| {
            button(
                "update-chosen",
                Tone::Positive,
                "update",
                MdIcon::Update,
                cx,
            )
            .map(widgets::disabled_when(held))
            .on_click(cx.listener(move |this, _, _, cx| {
                let files = this.updates_of(&chosen(this));
                InFlight::start(Op::Update(files), cx);
            }))
        });
        let copy = (self.listed().len() > 1).then(|| {
            copy_button("copy-chosen".into(), Tone::Control, is_roomy, cx)
                .debug_selector(|| "copy-chosen".into())
                .map(widgets::disabled_when(none))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let files = chosen(this);
                    this.copy(files, window, cx);
                }))
        });
        let delete = button(
            "delete-chosen",
            Tone::DestructiveControl,
            "delete",
            MdIcon::Delete,
            cx,
        )
        .map(widgets::disabled_when(keeps_all || held))
        .on_click(cx.listener(move |this, _, window, cx| {
            let files = chosen(this);
            this.ask_delete(files, window, cx);
        }));
        let done = widgets::small_pill_button("done", Tone::Primary, t("packsDone"), None, cx)
            .debug_selector(|| "done".into())
            .on_click(cx.listener(|this, _, _, cx| {
                this.back(cx);
            }));
        bar.child(
            div()
                .h_10()
                .flex()
                .items_center()
                .flex_1()
                .pl_2()
                .min_w_0()
                .whitespace_nowrap()
                .font_weight(FontWeight::EXTRA_BOLD)
                .child(div().debug_selector(|| "chosen-count".into()).child(t_with(
                    "packsChosen",
                    &[("count", &selection.count().to_string())],
                ))),
        )
        .children(update)
        .children(copy)
        .child(delete)
        .child(self.render_chosen_menu(none, held, cx))
        .child(done)
    }

    fn render_chosen_menu(
        &self,
        none: bool,
        held: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let page = cx.entity();
        menu::button("chosen-menu", Tone::Control, None, false, cx)
            .debug_selector(|| "chosen-menu".into())
            .with_menu(move |menu, _, cx| {
                let this = page.read(cx);
                let files = match &this.selection {
                    Some(selection) => selection.groups().to_vec(),
                    None => Vec::new(),
                };
                let known = this.known_of(&files);
                let all = page.clone();
                let menu = menu.item(menu::entry(
                    "choose-all",
                    "installedContentSelectAll",
                    MdIcon::Check,
                    move |_, cx| all.update(cx, |this, cx| this.choose_all(None, cx)),
                ));
                let switch = |menu: PopupMenu, on: bool| {
                    let files = files.clone();
                    let (name, label) = switch_entry(on);
                    let press = move |_: &mut _, cx: &mut App| {
                        let files = files.clone();
                        InFlight::start(Op::Switch { files, on }, cx);
                    };
                    let entry = menu::entry(name, label, MdIcon::PowerSettingsNew, press);
                    menu.item(entry.disabled(none || held))
                };
                let menu = switch(switch(menu, false), true);
                let lock = move |_: &mut _, cx: &mut App| {
                    let op = Op::Rule {
                        files: known.clone(),
                        change: RuleChange::Lock(true),
                    };
                    InFlight::start(op, cx);
                };
                let nobody = this.known_of(&files).is_empty();
                menu.item(menu::entry("lock", "packLock", MdIcon::Lock, lock).disabled(nobody))
            })
    }

    /// Ticks every pack that is listed, or those of one location, folded or
    /// not.
    pub(super) fn choose_all(&mut self, location: Option<&str>, cx: &mut Context<Self>) {
        let everywhere = super::Shown {
            tab: self.shown.tab,
            search: self.shown.search.clone(),
            folded: Default::default(),
        };
        let mut selection = self.selection.take().unwrap_or_default();
        for row in super::rows(self.listed(), &everywhere, &self.known) {
            if let Row::Pack {
                location: at,
                section,
                file,
            } = row
            {
                let game = &self.listed()[at];
                if location.is_none_or(|id| game.id == id) {
                    let section = &game.sections[section];
                    let name = section.files[file].file_name.clone();
                    selection.add(&SectionRef::new(game, section), [name]);
                }
            }
        }
        self.selection = Some(selection);
        cx.notify();
    }

    /// Asks where to, then copies there.
    pub(super) fn copy(
        &mut self,
        files: Vec<SectionFiles>,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        let title = match &files[..] {
            [only] if only.file_names.len() == 1 => {
                let name = self.name_of(&only.section, &only.file_names[0]);
                t_with("packCopyTitle", &[("name", &name)])
            }
            _ => t_count("packsCopyTitle", super::count_files(&files), &[]),
        };
        places::ask_copy(title, self.listed(), &files, window, cx);
    }

    /// Asks which files, then where to, and adds them there.
    fn add_files(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        places::ask_add(self.listed().to_vec(), window, cx);
    }

    pub(super) fn render_tabs(&self, window: &gpui::Window, cx: &mut Context<Self>) -> gpui::Div {
        let each = |index: usize, colors, raised| {
            let tab = Tab::ALL[index];
            let (name, icon) = match tab {
                Tab::All => ("packsAll", None),
                Tab::ResourcePacks => ("contentResourcePacks", Some(MdIcon::GridView)),
                Tab::Shaders => ("contentShaders", Some(MdIcon::WbSunny)),
            };
            option_in(name, t(name), icon, colors, raised)
                .debug_selector(move || name.into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.shown.tab = tab;
                    this.relist(cx);
                }))
        };
        let picked = Tab::ALL.iter().position(|tab| *tab == self.shown.tab);
        option_row(&self.ride, picked, Tab::ALL.len(), each, window, cx)
            .mx_8()
            .my_3()
    }
}

/// The name of the entry that turns packs on or off, and what the locales call
/// it.
fn switch_entry(on: bool) -> (&'static str, &'static str) {
    match on {
        true => ("turn-on", "turnOn"),
        false => ("turn-off", "turnOff"),
    }
}
