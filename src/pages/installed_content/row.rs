//! A game's heading and a pack's row, with their menus.

use gpui::accesskit::{Role, Toggled};
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, ElementId, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, SharedString, Stateful, StatefulInteractiveElement as _,
    Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    h_flex,
    menu::{PopupMenu, PopupMenuItem},
    v_flex,
};
use quadrant_core::{
    content::{ContentFile, ContentLocation, ContentLocationKind},
    loose::LooseFile,
    models::{ModSource, ModType, PrereleaseChoice},
};

use super::{
    InstalledContentPage, changelog,
    known::can_update,
    model::{SectionFiles, SectionRef, format_date, format_size, location_title},
    op::{Op, RuleChange},
    versions,
};
use crate::{
    assets::MdIcon,
    i18n::t,
    ops::InFlight,
    pages::{
        mod_ui::{mod_icon, release_badge, source_label},
        modpacks::menu,
        pack_ui::muted,
    },
    prefs::Prefs,
    theme::{self, Colors, Tone},
    web,
    widgets::{self, Button, Round},
};

/// What an entry of a menu does.
type Press = Box<dyn Fn(&mut Window, &mut App)>;

impl InstalledContentPage {
    pub(super) fn render_game(
        &self,
        game: &ContentLocation,
        count: usize,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let p = theme::palette();
        let is_open = !self.shown.is_folded(&game.id);
        let whose = match game.kind {
            ContentLocationKind::Minecraft => None,
            ContentLocationKind::Prism => Some(t("prismLauncher")),
            #[cfg(feature = "launcher")]
            ContentLocationKind::Instance => Some(t("packsInQuadrant")),
        };
        #[cfg(feature = "launcher")]
        let state = super::is_playing(&game.id, cx).then(|| t("packsGameBusy"));
        #[cfg(not(feature = "launcher"))]
        let state = None;
        let count = SharedString::from(count.to_string());
        let facts = [Some(count), whose, state].into_iter().flatten();
        let facts = facts.map(String::from).collect::<Vec<_>>().join(" · ");
        let title = location_title(game);
        let id = game.id.clone();
        let heading = h_flex()
            .id(ElementId::Name(format!("game:{id}").into()))
            .debug_selector(|| format!("game-{id}"))
            .role(Role::Button)
            .aria_label(title.clone())
            .aria_expanded(is_open)
            .tab_index(0)
            .focus_visible(|this| this.bg(p.control))
            .flex_1()
            .min_w_0()
            .h_8()
            .px_2()
            .gap_2()
            .rounded(theme::radius(0.5))
            .cursor_pointer()
            .child(widgets::fold_arrow("arrow", is_open, rems(1.25)))
            .child(
                widgets::heading(title)
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::EXTRA_BOLD),
            )
            .child(muted(facts).flex_none())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_game(id.clone(), cx)));
        let menu = self.render_game_menu(game, cx);
        h_flex().px_5().gap_2().child(heading).child(menu)
    }

    fn render_game_menu(
        &self,
        game: &ContentLocation,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let (page, id) = (cx.entity(), game.id.clone());
        let button_id = ElementId::Name(format!("game-menu:{id}").into());
        menu::button(
            button_id,
            Tone::Control,
            Some(&location_title(game)),
            false,
            cx,
        )
        .size_8()
        .debug_selector(|| format!("game-menu-{id}"))
        .with_menu(move |menu, _, _| {
            let folder = |menu: PopupMenu, mod_type, name, label| {
                let section = SectionRef {
                    location: id.clone(),
                    mod_type,
                };
                let open = move |_: &mut _, cx: &mut App| Self::open_folder(section.clone(), cx);
                menu.item(menu::entry(name, label, MdIcon::Folder, open))
            };
            let (page, chosen) = (page.clone(), id.clone());
            let menu = menu.item(menu::entry(
                "choose-game",
                "installedContentSelectAll",
                MdIcon::Check,
                move |_, cx| page.update(cx, |this, cx| this.choose_all(Some(&chosen), cx)),
            ));
            let menu = folder(
                menu,
                ModType::ResourcePack,
                "open-packs",
                "packsOpenResourcePacks",
            );
            folder(
                menu,
                ModType::ShaderPack,
                "open-shaders",
                "packsOpenShaders",
            )
        })
    }

    pub(super) fn render_pack(
        &self,
        section: SectionRef,
        file: &ContentFile,
        is_roomy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::palette();
        let known = self.known.of(&section, &file.file_name);
        let project = known.and_then(|known| known.project.as_ref());
        let name = self.name_of(&section, &file.file_name);
        let icon = project.map_or("", |project| &project.icon_url);
        let round = Prefs::global(cx).clip_icons;
        let is_chosen = self
            .selection
            .as_ref()
            .map(|chosen| chosen.contains(&section, &file.file_name));
        let heading = h_flex()
            .min_w_0()
            .gap_2()
            .child(
                div()
                    .debug_selector(|| format!("name-{}", file.file_name))
                    .min_w_0()
                    .truncate()
                    .text_lg()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(name.clone()),
            )
            .children(badges(section.mod_type, file, known).map(|badge| badge.flex_none()));
        let about = h_flex()
            .flex_1()
            .min_w_0()
            .gap_3()
            .when(!file.is_on, |this| this.opacity(0.6))
            .child(mod_icon(icon, &name, rems(2.75), round))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(heading)
                    .child(muted(facts(file, known)).truncate()),
            );
        let id = format!(
            "{}|{:?}|{}",
            section.location, section.mod_type, file.file_name
        );
        let row = h_flex()
            .id(ElementId::Name(id.into()))
            .debug_selector(|| format!("file-{}", file.file_name))
            .h(rems(4.))
            .px_3()
            .gap_3()
            .rounded(theme::radius_card())
            .border_2()
            .border_color(if is_chosen == Some(true) {
                p.primary.into()
            } else {
                gpui::transparent_black()
            })
            .map(theme::card);
        match is_chosen {
            Some(is_chosen) => self.choosable(row, about, is_chosen, name, section, file, cx),
            None => {
                let main = self.main_button(&section, file, known, is_roomy, cx);
                let switch = Self::render_switch(&section, file, name.clone(), cx);
                let menu = self.pack_menu(&section, file, &name, cx);
                row.child(about)
                    .children(main)
                    .child(switch)
                    .child(menu)
                    .into_any_element()
            }
        }
    }

    /// The row while several packs are being chosen, all of which ticks it.
    #[expect(clippy::too_many_arguments)]
    fn choosable(
        &self,
        row: Stateful<Div>,
        about: Div,
        is_chosen: bool,
        name: String,
        section: SectionRef,
        file: &ContentFile,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::palette();
        let state = match is_chosen {
            true => Toggled::True,
            false => Toggled::False,
        };
        let row = row
            .role(Role::CheckBox)
            .aria_label(name)
            .aria_toggled(state)
            .tab_index(0)
            .cursor_pointer()
            .focus_visible(|this| this.bg(p.card_hover));
        let file_name = file.file_name.clone();
        widgets::glow(row, Colors::new(p.card, p.card_hover, p.text))
            .child(widgets::checkbox("tick", is_chosen))
            .child(about)
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                let closes_a_menu = this.closes_a_menu && !matches!(event, ClickEvent::Keyboard(_));
                if let Some(selection) = this.selection.as_mut().filter(|_| !closes_a_menu) {
                    selection.toggle(&section, &file_name);
                    cx.notify();
                }
            }))
            .into_any_element()
    }

    /// What is done with a pack most often: updating it when it can be, and
    /// else copying it to another game.
    fn main_button(
        &self,
        section: &SectionRef,
        file: &ContentFile,
        known: Option<&LooseFile>,
        is_roomy: bool,
        cx: &mut Context<Self>,
    ) -> Option<Button> {
        let id = |what: &str| {
            let SectionRef { location, mod_type } = section;
            ElementId::Name(format!("{what}:{location}|{mod_type:?}|{}", file.file_name).into())
        };
        let runs = |wanted: fn(&Op) -> bool, cx: &mut App| {
            let ops = InFlight::<Op>::global(cx);
            ops.read(cx)
                .any(|op| wanted(op) && op.is_about(section, &file.file_name))
        };
        let update = known.filter(|known| known.update.is_some() && !file.is_of_modpack);
        if let Some(known) = update {
            if !can_update(known) {
                let url = known.project.as_ref()?.url.clone();
                let label = t("missingOpenPage");
                let button =
                    widgets::wide_button(id("page"), Tone::Neutral, label, MdIcon::OpenInNew, cx);
                return Some(button.on_click(move |_, _, cx| web::open_external(&url, cx)));
            }
            let is_running = runs(|op| matches!(op, Op::Update(_)), cx);
            let held = Self::is_held(&section.location, cx);
            let op = Op::Update(vec![(section.clone(), known.clone())]);
            let button = widgets::wide_button(
                id("update"),
                Tone::Positive,
                t("update"),
                MdIcon::Update,
                cx,
            )
            .debug_selector(|| format!("update-{}", file.file_name))
            .loading(is_running)
            .map(widgets::disabled_when(held && !is_running))
            .on_click(move |_, _, cx| {
                InFlight::start(op.clone(), cx);
            });
            return Some(button);
        }
        if self.listed().len() < 2 {
            return None;
        }
        let is_running = runs(|op| matches!(op, Op::Copy(_)), cx);
        let files = SectionFiles::one(section, &file.file_name);
        let button = copy_button(id("copy"), Tone::Neutral, is_roomy, cx)
            .debug_selector(|| format!("copy-{}", file.file_name))
            .loading(is_running)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.copy(vec![files.clone()], window, cx);
            }));
        Some(button)
    }

    fn render_switch(
        section: &SectionRef,
        file: &ContentFile,
        name: String,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let file_name = &file.file_name;
        // It goes over at once and comes back if that fails.
        let running = InFlight::<Op>::global(cx);
        let goes = running.read(cx).iter().find_map(|op| match op {
            Op::Switch { on, .. } if op.is_about(section, file_name) => Some(*on),
            _ => None,
        });
        let is_on = goes.unwrap_or(file.is_on);
        let held = goes.is_some() || Self::is_held(&section.location, cx);
        let op = Op::Switch {
            files: vec![SectionFiles::one(section, file_name)],
            on: !is_on,
        };
        let SectionRef { location, mod_type } = section;
        let id = format!("switch:{location}|{mod_type:?}|{file_name}");
        widgets::setting_switch(ElementId::Name(id.into()), is_on)
            .debug_selector(|| format!("switch-{file_name}"))
            .role(Role::Switch)
            .aria_label(name)
            .aria_toggled(is_on.into())
            .when(!held, |this| {
                this.tab_index(0).on_click(move |_, _, cx| {
                    InFlight::start(op.clone(), cx);
                })
            })
            .when(held, |this| this.cursor_default().opacity(0.6))
    }

    fn pack_menu(
        &self,
        section: &SectionRef,
        file: &ContentFile,
        name: &str,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let ops = InFlight::<Op>::global(cx);
        // The main button and the switch show the others.
        let is_busy = ops.read(cx).any(|op| {
            let is_its = matches!(op, Op::Rule { .. } | Op::Delete(_));
            is_its && op.is_about(section, &file.file_name)
        });
        let id = format!(
            "menu:{}|{:?}|{}",
            section.location, section.mod_type, file.file_name
        );
        let (page, section, file) = (cx.entity(), section.clone(), file.clone());
        menu::button(
            ElementId::Name(id.into()),
            Tone::Neutral,
            Some(name),
            is_busy,
            cx,
        )
        .debug_selector(|| format!("menu-{}", file.file_name))
        .with_menu(move |menu, _, cx| {
            let held = Self::is_held(&section.location, cx);
            let entries = page.update(cx, |this, cx| {
                this.pack_entries(&section, &file, held, cx.entity())
            });
            let menu = entries.into_iter().fold(menu, PopupMenu::item);
            if file.is_of_modpack {
                return menu;
            }
            let (page, files) = (page.clone(), SectionFiles::one(&section, &file.file_name));
            let delete = move |window: &mut Window, cx: &mut App| {
                let files = vec![files.clone()];
                page.update(cx, |this, cx| this.ask_delete(files, window, cx));
            };
            menu.separator()
                .item(menu::danger_entry("delete", "packDelete", delete).disabled(held))
        })
    }

    /// What the menu of a pack has besides deleting it.
    fn pack_entries(
        &self,
        section: &SectionRef,
        file: &ContentFile,
        held: bool,
        page: gpui::Entity<Self>,
    ) -> Vec<PopupMenuItem> {
        let mut entries = Vec::new();
        let mut add = |name, label, icon, is_disabled: bool, press: Press| {
            entries.push(menu::entry(name, label, icon, press).disabled(is_disabled));
        };
        let start = |op: Op| -> Press {
            Box::new(move |_, cx| {
                InFlight::start(op.clone(), cx);
            })
        };
        let known = self.known.of(section, &file.file_name);
        let known = known.and_then(|known| Some((known, known.project.as_ref()?)));
        // Otherwise the button beside it does this.
        let has_update = known.is_some_and(|(known, _)| known.update.is_some());
        let has_update = has_update && !file.is_of_modpack;
        if has_update && self.listed().len() > 1 {
            let files = vec![SectionFiles::one(section, &file.file_name)];
            let copy = move |window: &mut Window, cx: &mut App| {
                page.update(cx, |this, cx| this.copy(files.clone(), window, cx));
            };
            add(
                "copy",
                "packCopyTo",
                MdIcon::ContentCopy,
                false,
                Box::new(copy),
            );
        }
        if let Some((known, project)) = known {
            let minecraft = self.minecraft_of(&section.location).map(str::to_string);
            let (of, installed) = (section.clone(), known.clone());
            let change = move |window: &mut Window, cx: &mut App| {
                versions::open(of.clone(), installed.clone(), minecraft.clone(), window, cx);
            };
            if !file.is_of_modpack {
                add(
                    "change-version",
                    "changeVersion",
                    MdIcon::Update,
                    held,
                    Box::new(change),
                );
            }
            let offered = known.update.as_ref().map(|update| &update.file_id);
            if let Some(file_id) = offered.or(known.file_id.as_ref()) {
                let (project, file_id) = (project.clone(), file_id.clone());
                let read = move |window: &mut Window, cx: &mut App| {
                    changelog::open(&project, file_id.clone(), window, cx);
                };
                add(
                    "whats-new",
                    "whatsNew",
                    MdIcon::Description,
                    false,
                    Box::new(read),
                );
            }
        }
        if let Some((known, _)) = known.filter(|_| !file.is_of_modpack) {
            let rule = |change| {
                let files = vec![(section.clone(), known.clone())];
                start(Op::Rule { files, change })
            };
            let rules = known.rules;
            if rules.locked {
                let unlock = rule(RuleChange::Lock(false));
                add("unlock", "packUnlock", MdIcon::LockOpen, false, unlock);
            } else {
                let lock = rule(RuleChange::Lock(true));
                add("lock", "packLock", MdIcon::Lock, false, lock);
                let offers = rules.prereleases.allows(self.prereleases);
                let change = rule(RuleChange::Prereleases(if !offers == self.prereleases {
                    PrereleaseChoice::AsInSettings
                } else if offers {
                    PrereleaseChoice::Never
                } else {
                    PrereleaseChoice::Always
                }));
                let label = match offers {
                    true => "packNoPrereleases",
                    false => "packPrereleases",
                };
                add("prereleases", label, MdIcon::Build, false, change);
            }
        }
        let (of, file_name) = (section.clone(), file.file_name.clone());
        let show = move |_: &mut Window, cx: &mut App| {
            Self::show_file(of.clone(), file_name.clone(), cx);
        };
        add(
            "show-file",
            "showFile",
            MdIcon::Folder,
            false,
            Box::new(show),
        );
        if let Some((_, project)) = known.filter(|(_, project)| !project.url.is_empty()) {
            let label = match project.source {
                ModSource::CurseForge => "openOnCurseForge",
                _ => "openOnModrinth",
            };
            let url = project.url.clone();
            let open = move |_: &mut Window, cx: &mut App| web::open_external(&url, cx);
            add("open-page", label, MdIcon::OpenInNew, false, Box::new(open));
        }
        entries
    }
}

/// What sets the pack apart: its kind, and that it is the modpack's, is off, gets
/// no updates, or has one that isn't finished.
fn badges(
    mod_type: ModType,
    file: &ContentFile,
    known: Option<&LooseFile>,
) -> impl Iterator<Item = Div> {
    let p = theme::palette();
    let plain = |label, icon| widgets::badge(t(label), icon, p.control, p.text_soft);
    let kind = match mod_type {
        ModType::ShaderPack => "packKindShader",
        _ => "packKindResourcePack",
    };
    let is_locked = known.is_some_and(|known| known.rules.locked);
    let update = known.and_then(|known| known.update.as_ref());
    [
        Some(plain(kind, None)),
        file.is_of_modpack.then(|| {
            plain("packOfModpack", Some(MdIcon::Extension)).debug_selector(|| "of-modpack".into())
        }),
        (!file.is_on).then(|| plain("packOff", None)),
        is_locked.then(|| plain("packLocked", Some(MdIcon::Lock))),
        update.and_then(|update| release_badge(update.release_type)),
    ]
    .into_iter()
    .flatten()
}

/// The version, the size and the website, as far as they are known, or how old
/// the file is.
fn facts(file: &ContentFile, known: Option<&LooseFile>) -> String {
    let size = match file.is_directory {
        true => t("installedContentFolderEntry").to_string(),
        false => format_size(file.size),
    };
    let facts = match known {
        None => vec![
            Some(size),
            Some(file.modified)
                .filter(|modified| *modified != 0)
                .and_then(format_date),
        ],
        Some(LooseFile { project: None, .. }) => {
            vec![Some(size), Some(t("packNowhere").to_string())]
        }
        Some(LooseFile {
            project: Some(project),
            version,
            update,
            ..
        }) => {
            let version = match (version, update) {
                (Some(old), Some(new)) => Some(format!("{old} → {}", new.version)),
                (None, Some(new)) => Some(format!("→ {}", new.version)),
                (version, None) => version.clone(),
            };
            let site = source_label(&project.source).to_string();
            vec![version, Some(size), Some(site)]
        }
    };
    let facts: Vec<_> = facts.into_iter().flatten().collect();
    facts.join(" · ")
}

/// What copies packs to other games, without its words where there is no room for
/// them.
pub(super) fn copy_button(id: ElementId, tone: Tone, is_roomy: bool, cx: &App) -> Button {
    let (label, icon) = (t("packCopyTo"), MdIcon::ContentCopy);
    if is_roomy {
        return widgets::wide_button(id, tone, label, icon, cx);
    }
    widgets::round_button(id, tone, icon, Round::Toolbar, cx)
        .tooltip(label.clone())
        .accessibility_label(label)
}
