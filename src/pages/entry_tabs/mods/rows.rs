//! The list of mods, resource packs and shaders: which rows there are and how
//! one is drawn.

use std::{
    cmp::Reverse,
    path::{Path, PathBuf},
    rc::Rc,
};

use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    accesskit::{Role, Toggled},
    div,
    prelude::FluentBuilder as _,
    px, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    models::{
        ContentKind, FileInPack, InstalledMod, LocalModpack, ModState, Note, PrereleaseChoice,
        search_for,
    },
    modpacks::{items::PackItem, needs::PackNeeds},
};

use super::{ModsTab, New, menu, text};
use crate::{
    assets::MdIcon,
    i18n::{t, t_count, t_with},
    mod_catalog::ModCatalog,
    motion,
    pages::{
        content_words::{self, kind_of, place_of},
        heart,
        mod_cards::Query,
        mod_ui::{ModCard, Offer, mod_icon, source_label},
        notes, pack_ui,
    },
    prefs::Prefs,
    theme::{self, Colors, Tone},
    widgets::{self, Joins},
};

/// A mod, a resource pack or a shader of the modpack as its row shows it.
pub struct ModRow {
    pub item: PackItem,
    /// `None` for a mod.
    pub kind: Option<ContentKind>,
    /// What tells its parts from those of the other rows.
    pub key: SharedString,
    /// None for a file that nobody listed.
    pub listed: Option<Listed>,
    pub name: SharedString,
    pub state: State,
    /// What the user wrote about it.
    pub note: Note,
    /// The note and the tags for the search, in lower case.
    pub sought: String,
    /// What its jar says, unless that wasn't read yet.
    pub jar: Option<Jar>,
}

pub struct Listed {
    pub entry: InstalledMod,
    /// The mod as its provider knows it, once that answered.
    pub card: ModCard,
}

#[derive(Clone, Copy)]
pub struct State {
    pub is_off: bool,
    pub locked: bool,
    pub prereleases: PrereleaseChoice,
}

#[derive(Clone)]
pub enum Jar {
    /// Its file isn't in the folder.
    Missing,
    There {
        version: Option<SharedString>,
        path: PathBuf,
    },
}

impl ModRow {
    pub fn file(&self) -> Option<&PathBuf> {
        match &self.jar {
            Some(Jar::There { path, .. }) => Some(path),
            Some(Jar::Missing) | None => None,
        }
    }

    pub fn is_missing(&self) -> bool {
        matches!(self.jar, Some(Jar::Missing))
    }

    /// The note of the row, where a tag in it can't be pressed.
    pub(super) fn written(&self, cx: &App) -> Option<Div> {
        notes::in_row(&self.key, &self.note, None, cx)
    }

    fn is_found_by(&self, query: &Query) -> bool {
        if query.tag().is_some_and(|tag| self.note.has_tag(tag)) {
            return true;
        }
        let text = match &self.item {
            PackItem::File(name) => format!("{}\n{name}", self.name),
            PackItem::Mod { .. } => String::new(),
        };
        let card = self.listed.as_ref().map(|listed| &listed.card);
        let sought = match query.tag() {
            Some(_) => "",
            None => &self.sought,
        };
        query.finds_beside(sought, &text, card)
    }

    /// "0.6.13 · Modrinth", or nothing before the jar was read, so that no
    /// part of it moves another. A pack that nobody listed says what it is,
    /// since those are all under one heading.
    fn facts(&self) -> SharedString {
        let version = match &self.jar {
            None => return SharedString::default(),
            Some(Jar::Missing) => None,
            Some(Jar::There { version, .. }) => version.clone(),
        };
        let source = match &self.listed {
            Some(listed) => source_label(&listed.entry.source),
            None => t("onlyHere"),
        };
        let kind = self.kind.filter(|_| self.listed.is_none());
        let kind = kind.map(content_words::kind_name);
        let facts = [
            kind.unwrap_or_default(),
            version.unwrap_or_default(),
            source,
        ];
        let facts: Vec<_> = facts.iter().filter(|fact| !fact.is_empty()).collect();
        let facts: Vec<&str> = facts.into_iter().map(|fact| fact.as_ref()).collect();
        facts.join(" · ").into()
    }
}

/// A part of the list, from the top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    /// The head of the page.
    Top,
    /// The search and the buttons, or what stands in their place.
    Bar,
    Frozen,
    Missing(usize),
    /// What the game at this place of `absent` doesn't have.
    Absent(usize),
    Sync,
    /// Over the listed ones of a kind.
    Head {
        kind: Option<ContentKind>,
        /// How many the search finds.
        count: usize,
        /// `None` while something is searched for, since what is found is shown.
        folded: Option<bool>,
    },
    /// The row at this place.
    Mod(usize),
    /// Over the files that nobody listed.
    UnlistedHead,
    Nothing,
    NoMatch,
    /// Of the updates.
    Update(super::updates::Part),
}

/// Whether `pack` still has `item`.
pub fn has(pack: &LocalModpack, item: &PackItem) -> bool {
    match item {
        PackItem::Mod { .. } => pack.mods.iter().any(|entry| PackItem::of(entry) == *item),
        PackItem::File(name) => pack.unlisted.iter().any(|jar| jar.name == *name),
    }
}

/// The rows of `pack`: what it lists by its kind, the most downloaded first, as
/// the modpack has it written down, and then the other files by name.
pub fn rows(pack: Option<&LocalModpack>, needs: Option<&PackNeeds>, cx: &mut App) -> Vec<ModRow> {
    let Some(pack) = pack else {
        return Vec::new();
    };
    let catalog = ModCatalog::global(cx);
    let catalog = catalog.read(cx);
    let jar = |item: &PackItem| {
        let needs = needs?;
        let there = |version, path: &Path| Jar::There {
            version,
            path: path.to_path_buf(),
        };
        let of_mod = needs.jar_of(item).map(|jar| {
            let version = jar.version;
            let version = version.map(|version| text::short_version(version, &pack.version));
            there(version, jar.path)
        });
        let of_pack = || Some(there(None, needs.pack_of(item)?));
        Some(of_mod.or_else(of_pack).unwrap_or(Jar::Missing))
    };
    let mut entries: Vec<_> = pack.mods.iter().collect();
    entries.sort_by_key(|entry| (place_of(kind_of(entry)), Reverse(entry.download_count)));
    let listed = entries.into_iter().map(|entry| {
        let mut card = ModCard::installed(entry, Offer::Nothing);
        card.project = catalog.record(&card.project).clone();
        let ModState {
            is_off,
            locked,
            prereleases,
            ..
        } = pack.state_of(entry);
        let item = PackItem::of(entry);
        let jar = jar(&item);
        let named = |name: &str| (!name.trim().is_empty()).then(|| name.to_string());
        let name = named(&card.project.name)
            .or_else(|| Some(needs?.jar_of(&item)?.name.to_string()))
            .unwrap_or_else(|| entry.id.clone());
        let note = pack.notes.of(entry).cloned().unwrap_or_default();
        ModRow {
            kind: kind_of(entry),
            key: format!("{:?}-{}", entry.source, entry.id).into(),
            name: name.into(),
            state: State {
                is_off,
                locked,
                prereleases,
            },
            sought: format!("{}\n{}", note.tags.join("\n"), note.text).to_lowercase(),
            note,
            jar,
            item,
            listed: Some(Listed {
                entry: entry.clone(),
                card,
            }),
        }
    });
    let mut files: Vec<_> = pack.unlisted.iter().collect();
    files.sort_by_key(|file| place_of(ContentKind::of(file.mod_type)));
    let unlisted = files.into_iter().map(|file| {
        let item = PackItem::File(file.name.clone());
        let name = FileInPack::read(&file.name).map(|file| file.name);
        ModRow {
            kind: ContentKind::of(file.mod_type),
            key: file.name.clone().into(),
            name: name.unwrap_or_else(|| file.name.clone()).into(),
            state: State {
                is_off: file.is_off,
                locked: false,
                prereleases: PrereleaseChoice::default(),
            },
            note: Note::default(),
            sought: String::new(),
            // One that was added since the jars were read isn't missing.
            jar: jar(&item).filter(|jar| matches!(jar, Jar::There { .. })),
            item,
            listed: None,
        }
    });
    listed.chain(unlisted).collect()
}

impl ModsTab {
    pub(super) fn query(&self, cx: &App) -> Query {
        Query::new(self.search.read(cx).value())
    }

    /// The places of the rows the search finds.
    pub(super) fn found(&self, cx: &App) -> Vec<usize> {
        let query = self.query(cx);
        let rows = self.rows.iter().enumerate();
        rows.filter(|(_, row)| row.is_found_by(&query))
            .map(|(place, _)| place)
            .collect()
    }

    pub(super) fn mod_parts(&self, cx: &App) -> Vec<Part> {
        let Some(pack) = &self.pack else {
            return Vec::new();
        };
        let mut parts = Vec::new();
        if self.sync_panel.is_some() {
            parts.push(Part::Sync);
        }
        if self.is_played(cx) {
            parts.push(Part::Frozen);
        }
        if self.missing > 0 {
            parts.push(Part::Missing(self.missing));
        }
        parts.extend((0..self.absent.len()).map(Part::Absent));
        let found = self.found(cx);
        match (self.rows.is_empty(), found.is_empty()) {
            // The page says why there are none.
            (true, _) if !pack_ui::changeable(pack) => {}
            (true, _) => parts.push(Part::Nothing),
            (false, true) => parts.push(Part::NoMatch),
            (false, false) => {
                // The unlisted ones are last.
                let is_listed = |place: &usize| self.rows[*place].listed.is_some();
                let listed = found.partition_point(is_listed);
                let kind = |place: &usize| self.rows[*place].kind;
                let has_heads = self
                    .rows
                    .iter()
                    .any(|row| row.listed.is_some() && row.kind.is_some());
                let searches = !self.search.read(cx).value().trim().is_empty();
                let folded = &Prefs::global(cx).folded_content;
                for of_kind in found[..listed].chunk_by(|a, b| kind(a) == kind(b)) {
                    let (kind, count) = (kind(&of_kind[0]), of_kind.len());
                    let folder = folder_of(kind);
                    let can_fold = has_heads && !searches;
                    let folded = can_fold.then(|| folded.iter().any(|it| it == folder));
                    parts.extend(has_heads.then_some(Part::Head {
                        kind,
                        count,
                        folded,
                    }));
                    if folded != Some(true) {
                        parts.extend(of_kind.iter().map(|&place| Part::Mod(place)));
                    }
                }
                if listed < found.len() {
                    parts.push(Part::UnlistedHead);
                }
                parts.extend(found[listed..].iter().map(|&place| Part::Mod(place)));
            }
        }
        parts
    }

    /// The part of the list at `ix`, in its slice of the panel that the rows
    /// sit on.
    pub(super) fn render_part(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(part) = self.parts.get(ix).copied() else {
            return div().into_any_element();
        };
        let before = ix.checked_sub(1).and_then(|ix| self.parts.get(ix));
        let after = self.parts.get(ix + 1);
        let content = match part {
            Part::Top => return div().children(self.top.clone()).into_any_element(),
            // It is at the top of the screen, and here is its place.
            Part::Bar if self.bar.is_held => return self.bar.space().into_any_element(),
            Part::Bar => return self.render_bar(cx),
            Part::Mod(place) => self.render_mod(place, cx),
            Part::Head {
                kind,
                count,
                folded,
            } => render_head(kind, count, folded, cx),
            Part::UnlistedHead => self.render_unlisted_head(cx),
            Part::Update(part) => {
                let slice = self.render_update_part(part, cx);
                let slice = in_panel(slice, before, &Part::Update(part), after);
                return self.come(slice, New::Updates);
            }
            Part::Frozen => widgets::note(t(self.while_playing())),
            Part::Missing(count) => self.render_missing(count, cx),
            Part::Absent(place) => match self.absent.get(place) {
                Some(absent) => widgets::note_of_names(content_words::absent(absent))
                    .debug_selector(|| "absent-content".into()),
                None => div(),
            },
            Part::Sync => return above(div().children(self.sync_panel.clone())),
            Part::Nothing => {
                let empty =
                    widgets::empty_state(MdIcon::Extension, t("noModsYet"), t("noModsYetHint"))
                        .child(self.add_button(cx).mt_5());
                return self.come(div().pl_6().pr_8().child(empty), New::Mods);
            }
            Part::NoMatch => self.render_no_match(cx),
        };
        self.come(in_panel(content, before, &part, after), New::Mods)
    }

    fn come(&self, part: Div, new: New) -> AnyElement {
        let placed = self.coming.place(part, |came| *came == new);
        placed.into_any_element()
    }

    /// Says that files are missing, with the button that gets them.
    fn render_missing(&self, count: usize, cx: &mut Context<Self>) -> Div {
        let get = widgets::small_pill_button("get-missing", Tone::Control, t("getThem"), None, cx)
            .debug_selector(|| "get-missing".into())
            .on_click(cx.listener(|this, _, window, cx| this.get_missing(window, cx)));
        let text = widgets::note(t_count("modsMissingFiles", count, &[]));
        widgets::note_with(text, Some(get)).debug_selector(|| "missing-files".into())
    }

    fn render_no_match(&self, cx: &mut Context<Self>) -> Div {
        let query = self.search.read(cx).value();
        v_flex()
            .debug_selector(|| "no-matching-mods".into())
            .items_center()
            .px_5()
            .py_12()
            .gap_4()
            .text_color(theme::palette().text_soft)
            .font_weight(FontWeight::EXTRA_BOLD)
            .child(t_with(
                if self.has_packs() {
                    "noMatchingFiles"
                } else {
                    "noMatchingMods"
                },
                &[("query", query.trim())],
            ))
            .child(
                widgets::pill_button("clear-search", Tone::Control, t("clearSearch"), None, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.clear_search(window, cx))),
            )
    }

    fn render_mod(&self, place: usize, cx: &mut Context<Self>) -> Div {
        let row = &self.rows[place];
        let selecting = self.selection.as_ref();
        let is_selected = selecting.is_some_and(|selection| selection.contains(&row.item));
        let tick = selecting.is_some().then(|| {
            let item = row.item.clone();
            widgets::checkbox(id("tick", row), is_selected)
                .debug_selector({
                    let name = row.name.clone();
                    move || format!("tick-{name}")
                })
                .role(Role::CheckBox)
                .aria_label(row.name.clone())
                .aria_toggled(Toggled::from(is_selected))
                .tab_index(0)
                .focus_visible(|this| this.bg(theme::palette().primary))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle(item.clone(), cx);
                }))
        });
        let line = self
            .proposed_name(row)
            .map(|name| t_with("jarIs", &[("name", &name)]));
        let liked = row.listed.as_ref().map(|it| it.card.project.clone());
        let heart = liked.and_then(|it| heart::in_row(id("heart", row), vec![it], cx));
        let find: notes::Find = {
            let tab = cx.weak_entity();
            Rc::new(move |tag, window, cx| {
                let _ = tab.update(cx, |tab, cx| {
                    let search = &tab.search;
                    search.update(cx, |search, cx| {
                        search.set_value(search_for(tag), window, cx)
                    });
                });
            })
        };
        // While mods are selected a press on a row is one on its tick.
        let find = selecting.is_none().then_some(&find);
        let note = notes::in_row(&row.key, &row.note, find, cx);
        let card = row_card(row, is_selected)
            .when(selecting.is_some(), |this| {
                let item = row.item.clone();
                this.cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(item.clone(), cx)))
            })
            .children(tick)
            .child(self.render_about(row, self.is_on(row), self.badges(row, cx), line, note, cx))
            .children(self.render_proposals(row, cx))
            .children(heart)
            .child(self.render_switch(row, cx))
            .child(menu::button(self, row, cx));
        div().child(card)
    }

    /// The icon, the name with `badges`, and under it what is known of the
    /// file or `line`. Fainter for what is off.
    pub(super) fn render_about(
        &self,
        row: &ModRow,
        is_on: bool,
        badges: Vec<Div>,
        line: Option<SharedString>,
        note: Option<Div>,
        cx: &App,
    ) -> impl IntoElement + use<> {
        let p = theme::palette();
        let url = row
            .listed
            .as_ref()
            .map(|it| it.card.project.mod_icon_url.as_str());
        let icon = mod_icon(
            url.unwrap_or_default(),
            &row.name,
            rems(2.75),
            Prefs::global(cx).clip_icons,
        );
        let about = h_flex()
            .flex_1()
            .min_w_0()
            .gap_3()
            .child(div().flex_none().child(icon))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .min_w_0()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .child(row.name.clone()),
                            )
                            .children(badges.into_iter().map(|badge| badge.flex_none())),
                    )
                    .child(
                        div()
                            .min_h_5()
                            .truncate()
                            .text_sm()
                            .text_color(p.text_muted)
                            .child(line.unwrap_or_else(|| row.facts())),
                    )
                    .children(note),
            );
        motion::gliding(about, id("about", row), f32::from(is_on), |about, on| {
            about.opacity(0.55 + 0.45 * on.clamp(0., 1.))
        })
    }

    /// How far a new file of `item` is.
    pub(super) fn download_badge(&self, item: &PackItem, cx: &App) -> Option<Div> {
        let p = theme::palette();
        let percent = self.download(item, cx)?;
        Some(widgets::badge(
            format!("{percent}%"),
            Some(MdIcon::FileDownload),
            p.uploaded_pill_fill,
            p.uploaded_pill_text,
        ))
    }

    fn badges(&self, row: &ModRow, cx: &App) -> Vec<Div> {
        let p = theme::palette();
        let mut badges = Vec::new();
        if let Some(download) = self.download_badge(&row.item, cx) {
            badges.push(download);
        } else if row.is_missing() {
            badges.push(widgets::badge(
                t("fileMissing"),
                None,
                p.warning_fill,
                p.warning_text,
            ));
        } else if self.updates.offers(&row.item) {
            badges.push(widgets::badge(
                t("update"),
                None,
                p.uploaded_pill_fill,
                p.uploaded_pill_text,
            ));
        }
        if row.state.locked {
            badges.push(locked_badge());
        }
        if !self.is_on(row) {
            badges.push(widgets::badge(t("modIsOff"), None, p.control, p.text_soft));
        }
        badges
    }

    fn render_switch(&self, row: &ModRow, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let is_on = self.is_on(row);
        let still = row.is_missing() || self.is_frozen(cx) || self.is_busy(&row.item, cx);
        let turning = self.switching.goes(&row.item).is_some();
        let p = theme::palette();
        let name = row.name.clone();
        let item = row.item.clone();
        div()
            .id(id("switch", row))
            .debug_selector(move || format!("switch-{name}"))
            .role(Role::Switch)
            .aria_label(row.name.clone())
            .aria_toggled(Toggled::from(is_on))
            .flex_none()
            .p(px(3.))
            .rounded(theme::radius_pill())
            .when(!still, |this| {
                this.tab_index(0)
                    .focus_visible(|this| this.bg(p.primary))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.switch(vec![item.clone()], !is_on, window, cx);
                    }))
            })
            .child(
                widgets::setting_switch(id("track", row), is_on)
                    .when(still && !turning, |this| this.opacity(0.5).cursor_default()),
            )
    }

    pub(super) fn toggle(&mut self, item: PackItem, cx: &mut Context<Self>) {
        if let Some(selection) = &mut self.selection {
            match selection.iter().position(|it| *it == item) {
                Some(place) => drop(selection.remove(place)),
                None => selection.push(item),
            }
            cx.notify();
        }
    }
}

/// The folder that the files of `kind` are in.
fn folder_of(kind: Option<ContentKind>) -> &'static str {
    kind.map_or("mods", ContentKind::folder)
}

/// Over the `count` listed ones of `kind`. A press folds them, unless `folded`
/// is `None`.
fn render_head(
    kind: Option<ContentKind>,
    count: usize,
    folded: Option<bool>,
    cx: &mut Context<ModsTab>,
) -> Div {
    let p = theme::palette();
    let (folder, title) = (folder_of(kind), content_words::heading(kind));
    let head = h_flex()
        .id(SharedString::from(format!("head-{folder}")))
        .debug_selector(move || format!("head-{folder}"))
        .flex_1()
        .min_w_0()
        .h_8()
        .px_2()
        .gap_2()
        .rounded(theme::radius(0.5))
        .font_weight(FontWeight::EXTRA_BOLD)
        .text_color(p.text_soft)
        .when_some(folded, |this, folded| {
            this.role(Role::Button)
                .aria_label(title.clone())
                .aria_expanded(!folded)
                .tab_index(0)
                .focus_visible(|this| this.bg(p.control))
                .cursor_pointer()
                .on_click(cx.listener(move |_, _, _, cx| Prefs::fold_content(folder, !folded, cx)))
                .child(widgets::fold_arrow("arrow", !folded, rems(1.25)))
        })
        .child(title)
        .child(div().text_color(p.text_muted).child(count.to_string()));
    h_flex().pt_1().child(head)
}

/// "No updates", with a lock.
pub(super) fn locked_badge() -> Div {
    let p = theme::palette();
    widgets::badge(t("noUpdates"), Some(MdIcon::Lock), p.control, p.text_soft)
}

/// The id of a `part` of `row`.
pub(super) fn id(part: &str, row: &ModRow) -> gpui::ElementId {
    gpui::ElementId::Name(format!("{part}-{}", row.key).into())
}

/// The box of a row, which lights up under the pointer where a press on it does
/// something.
pub(super) fn row_card(row: &ModRow, is_selected: bool) -> widgets::Glow {
    let p = theme::palette();
    let name = row.name.clone();
    let card = h_flex()
        .id(id("row", row))
        .debug_selector(move || format!("mod-{name}"))
        .w_full()
        .min_w_0()
        .gap_3()
        .pl_3()
        .pr_2()
        .py_2()
        .rounded(theme::radius_tile())
        .border_2()
        .border_color(match is_selected {
            true => p.primary.into(),
            false => gpui::transparent_black(),
        })
        .map(theme::card);
    widgets::glow(card, Colors::new(p.card, p.card, p.text)).around_buttons()
}

/// What stands above the rows, or in their place.
fn above(content: impl IntoElement) -> AnyElement {
    div().pl_6().pr_8().pb_4().child(content).into_any_element()
}

/// The panel `part` belongs to, by number.
fn panel_of(part: &Part) -> Option<usize> {
    match part {
        Part::Mod(_) | Part::Head { .. } | Part::UnlistedHead | Part::NoMatch => Some(0),
        Part::Frozen | Part::Missing(_) | Part::Absent(_) => Some(0),
        Part::Update(part) => part.panel(),
        Part::Top | Part::Bar | Part::Sync | Part::Nothing => None,
    }
}

/// Whether `part` is a strip across the top of its panel.
fn is_note(part: &Part) -> bool {
    matches!(
        part,
        Part::Frozen
            | Part::Missing(_)
            | Part::Absent(_)
            | Part::Update(super::updates::Part::Unchecked)
    )
}

/// `content` in its slice of the panel that `part` belongs to, with the panel's
/// top where it is the first in it and the bottom where it is the last.
fn in_panel(content: Div, before: Option<&Part>, part: &Part, after: Option<&Part>) -> Div {
    let panel = panel_of(part);
    if panel.is_none() {
        return div().pl_6().pr_8().pb_4().child(content);
    }
    let is_first = before.and_then(panel_of) != panel;
    let is_last = after.and_then(panel_of) != panel;
    let slice = div()
        .bg(theme::palette().surface)
        .when(is_first, |this| this.rounded_t(theme::radius_card()))
        .when(is_last, |this| this.pb_3().rounded_b(theme::radius_card()));
    let slice = if is_note(part) {
        let joins = match is_first {
            true => Joins::Top(theme::radius_card().into()),
            false => Joins::Neither,
        };
        let strip = widgets::strip([content], joins);
        slice.children(strip.map(|strip| {
            strip.px_5().when(!is_first, |this| {
                this.border_t_1().border_color(theme::palette().rule)
            })
        }))
    } else {
        let is_under_edge = is_first || before.is_some_and(is_note);
        slice
            .px_3()
            .when(!is_last, |this| this.pb_2())
            .when(is_under_edge, |this| this.pt_3())
            .child(content)
    };
    div()
        .pl_6()
        .pr_8()
        .when(is_last, |this| this.pb_4())
        .child(slice)
}
