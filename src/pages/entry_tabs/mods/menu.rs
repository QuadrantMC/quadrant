//! The menu of a mod's row.

use gpui::{
    App, Context, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{Icon, menu::PopupMenuItem};
use quadrant_core::{models::PrereleaseChoice, modpacks::items::RulesChange};

use super::{ModsTab, changelog, rows::ModRow, versions};
use crate::{
    assets::MdIcon,
    i18n::{t, t_with},
    pages::{
        modpacks::menu::{self, danger_entry, entry},
        notes,
    },
    theme::{self, Tone},
    web,
};

/// What prereleases can be set to for one mod.
const PRERELEASES: [(PrereleaseChoice, &str, &str); 3] = [
    (
        PrereleaseChoice::AsInSettings,
        "prereleases-setting",
        "prereleasesAsInSettings",
    ),
    (
        PrereleaseChoice::Always,
        "prereleases-always",
        "prereleasesAlways",
    ),
    (
        PrereleaseChoice::Never,
        "prereleases-never",
        "prereleasesNever",
    ),
];

pub(super) fn button(
    tab: &ModsTab,
    row: &ModRow,
    cx: &mut Context<ModsTab>,
) -> impl IntoElement + use<> {
    let selector = format!("more-{}", row.name);
    let busy = tab.is_busy(&row.item, cx);
    let frozen = tab.is_frozen(cx);
    let changeable = tab.is_changeable();
    let item = row.item.clone();
    let file = row.file().cloned();
    let state = row.state;
    let listed = row.listed.as_ref();
    // What isn't in the modpack's list has nowhere to keep one.
    let has_note = listed.is_some() && changeable;
    let is_on_a_site = listed.is_some_and(|it| it.entry.source.site().is_some());
    let page = listed
        .map(|it| it.card.project.url.clone())
        .filter(|url| !url.trim().is_empty());
    let site: SharedString = match listed.and_then(|it| it.entry.source.site()) {
        Some(site) => t_with("openOnSite", &[("site", site.label())]),
        None => t("openInTheWeb"),
    };
    let setting = tab.updates.offers_prereleases();
    let tab = cx.entity().downgrade();
    let button = menu::button(
        SharedString::from(format!("more-{}", row.key)),
        Tone::Control,
        Some(&row.name),
        busy,
        cx,
    )
    .debug_selector(move || selector);
    button.with_menu(move |menu, window, cx| {
        let on_tab = |act: fn(
            &mut ModsTab,
            &quadrant_core::modpacks::items::PackItem,
            &mut Window,
            &mut Context<ModsTab>,
        )| {
            let (tab, item) = (tab.clone(), item.clone());
            move |window: &mut Window, cx: &mut App| {
                let _ = tab.update(cx, |tab, cx| act(tab, &item, window, cx));
            }
        };
        let menu = if is_on_a_site && changeable {
            let (tab, item) = (tab.clone(), item.clone());
            menu.item(
                entry(
                    "change-version",
                    "changeVersion",
                    MdIcon::History,
                    on_tab(versions::open),
                )
                .disabled(frozen),
            )
            .item(entry(
                "whats-new",
                "whatsNewMenu",
                MdIcon::Description,
                on_tab(changelog::open),
            ))
            .item(entry(
                "lock",
                if state.locked {
                    "allowUpdates"
                } else {
                    "dontOfferUpdates"
                },
                MdIcon::Lock,
                on_tab(|tab, item, _, cx| {
                    let locked = tab.row(item).is_some_and(|row| row.state.locked);
                    let rules = RulesChange {
                        locked: Some(!locked),
                        ..RulesChange::default()
                    };
                    tab.set_rules(vec![item.clone()], rules, cx);
                }),
            ))
            .submenu_with_icon(
                Some(Icon::new(MdIcon::Science)),
                t("prereleases"),
                window,
                cx,
                move |menu, _, _| {
                    PRERELEASES
                        .into_iter()
                        .fold(menu, |menu, (choice, name, label)| {
                            let (tab, item) = (tab.clone(), item.clone());
                            menu.item(
                                choice_entry(choice, name, label, setting)
                                    .checked(choice == state.prereleases)
                                    .on_click(move |_, _, cx| {
                                        let rules = RulesChange {
                                            prereleases: Some(choice),
                                            ..RulesChange::default()
                                        };
                                        let item = item.clone();
                                        let _ = tab.update(cx, |tab, cx| {
                                            tab.set_rules(vec![item], rules, cx)
                                        });
                                    }),
                            )
                        })
                },
            )
        } else {
            menu
        };
        let menu = menu.when(has_note, |menu| {
            menu.item(entry(
                "mod-note",
                "noteAndTagsMenu",
                MdIcon::Label,
                on_tab(|tab, item, window, cx| {
                    let Some(name) = tab.row(item).map(|row| row.name.clone()) else {
                        return;
                    };
                    notes::open(&tab.name.clone(), Some((item.clone(), name)), window, cx);
                }),
            ))
        });
        let shown = file.clone();
        let menu = menu.item(
            entry("show-file", "showFile", MdIcon::Folder, move |_, cx| {
                if let Some(file) = &shown {
                    cx.reveal_path(file);
                }
            })
            .disabled(file.is_none()),
        );
        let menu = match page.clone() {
            Some(page) => {
                let label = site.clone();
                menu.item(
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .debug_selector(|| "open-page".into())
                            .child(label.clone())
                    })
                    .accessibility_label(site.clone())
                    .icon(Icon::new(MdIcon::OpenInNew))
                    .on_click(move |_, _, cx| web::open_external(&page, cx)),
                )
            }
            None => menu,
        };
        menu.when(changeable, |menu| {
            menu.separator().item(
                danger_entry(
                    "delete-mod",
                    "deleteMenu",
                    on_tab(|tab, item, window, cx| tab.delete(vec![item.clone()], window, cx)),
                )
                .disabled(frozen),
            )
        })
    })
}

/// `choice` with what the setting says now, for the one that follows it.
fn choice_entry(
    choice: PrereleaseChoice,
    name: &'static str,
    label: &'static str,
    setting: bool,
) -> PopupMenuItem {
    let note = (choice == PrereleaseChoice::AsInSettings).then(|| {
        t(if setting {
            "prereleasesNowOn"
        } else {
            "prereleasesNowOff"
        })
    });
    PopupMenuItem::element(move |_, _| {
        div()
            .debug_selector(|| name.into())
            .child(t(label))
            .children(note.clone().map(|note| {
                div()
                    .text_size(rems(0.75))
                    .text_color(theme::palette().text_muted)
                    .child(note)
            }))
    })
    .accessibility_label(t(label))
}
