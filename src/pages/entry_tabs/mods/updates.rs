//! The updates of what a modpack lists: what a check found, which of them are
//! ticked, and what changed in each.

use std::collections::HashMap;

use futures::FutureExt as _;
use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    accesskit::{Role, Toggled},
    div,
    prelude::FluentBuilder as _,
    px,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{
    download::download_file_name,
    error::ErrorCode,
    install::plan::Wish,
    models::{LocalModpack, PrereleaseChoice},
    modpacks::items::{PackItem, RulesChange},
    providers::{Changelog, ProjectFile, Release, ReleaseType},
    settings::{MOD_PRERELEASES, SHOW_UNUPGRADEABLE_MODS},
};
use quadrant_host::{CheckedMod, UpdateOffer, user_facing};

use super::{
    ModsTab, Shown, changelog,
    op::{Change, PackOp},
    rows::{self, ModRow, locked_badge, row_card},
    text,
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    events::{HostEvents, SettingsChanged},
    i18n::{describe, t, t_count, t_with},
    loadable::Loadable,
    ops::{self, Ended, InFlight},
    pages::{
        mod_ui,
        settings::{self, Toggle},
    },
    theme::{self, Tone},
    web, widgets,
};

/// What the settings say about updates.
#[derive(Clone, Copy, Default)]
struct Settings {
    prereleases: bool,
    /// Whether the mods without an update are listed too.
    lists_all: bool,
}

pub(super) struct Updates {
    /// None before the first check.
    found: Option<Vec<CheckedMod>>,
    /// Why nothing at all could be checked.
    error: Option<SharedString>,
    /// What is being checked, with None for all mods.
    checking: Option<(Option<Vec<PackItem>>, Task<()>)>,
    settings: Settings,
    /// The mods they were opened for. Those are ticked, instead of the releases.
    wanted: Option<Vec<PackItem>>,
    /// What the user ticked or unticked.
    ticks: HashMap<PackItem, bool>,
    news: HashMap<PackItem, News>,
    /// Updates were installed, so once none is left there is nothing to do here.
    are_installed: bool,
}

/// What changed in one mod.
struct News {
    is_open: bool,
    /// How many parts of the text show.
    limit: usize,
    text: Loadable<Vec<Changelog>>,
    _task: Task<()>,
}

/// A part of the updates, from the top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Part {
    Prereleases,
    Checking,
    Failed,
    Unchecked,
    UpToDate,
    /// What was found for the mod at this place of the check.
    Offer(usize),
    Barred(usize),
    /// Locked, or without an update.
    Rest(usize),
}

impl Part {
    /// The panel it belongs to.
    pub fn panel(self) -> Option<usize> {
        match self {
            Self::Unchecked | Self::Offer(_) | Self::Barred(_) => Some(1),
            Self::Rest(_) => Some(2),
            _ => None,
        }
    }
}

fn release(checked: &CheckedMod) -> Option<&Release> {
    match &checked.offer {
        Ok(UpdateOffer::Available(release)) => Some(release),
        _ => None,
    }
}

/// Whether `checked` has no file for the modpack's version and loader, which is
/// an answer.
fn has_none(checked: &CheckedMod) -> bool {
    let error = checked.offer.as_ref().err();
    error.is_some_and(|error| error.downcast_ref::<ErrorCode>() == Some(&ErrorCode::NoVersion))
}

impl Updates {
    pub fn new(cx: &mut Context<ModsTab>) -> Self {
        cx.subscribe(
            &HostEvents::global(cx),
            |this, _, _: &SettingsChanged, cx| this.settings_changed(cx),
        )
        .detach();
        let ops = InFlight::<settings::Op>::follow(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<settings::Op>, cx| {
            if let settings::Op::Set(Toggle::ModPrereleases | Toggle::ShowUnupgradeableMods, _) =
                ended.op
            {
                this.settings_changed(cx);
            }
        })
        .detach();
        Self {
            found: None,
            error: None,
            checking: None,
            settings: Settings::default(),
            wanted: None,
            ticks: HashMap::new(),
            news: HashMap::new(),
            are_installed: false,
        }
    }

    fn found(&self) -> &[CheckedMod] {
        self.found.as_deref().unwrap_or_default()
    }

    fn of(&self, item: &PackItem) -> Option<&CheckedMod> {
        let mut found = self.found().iter();
        found.find(|checked| PackItem::of(&checked.entry) == *item)
    }

    /// Drops what was found for a file that `pack` doesn't have anymore.
    pub fn keep_due(&mut self, pack: &LocalModpack) {
        let Some(found) = &mut self.found else {
            return;
        };
        found.retain(|checked| {
            let item = PackItem::of(&checked.entry);
            let is_there = pack.mods.iter().any(|entry| {
                PackItem::of(entry) == item && entry.download_url == checked.entry.download_url
            });
            if !is_there {
                self.ticks.remove(&item);
                self.news.remove(&item);
            }
            is_there
        });
    }

    /// Whether everything that was offered is installed.
    pub fn is_through(&self) -> bool {
        self.are_installed && self.count() == 0
    }

    pub fn installed(&mut self) {
        self.are_installed = true;
    }

    pub fn were_checked(&self) -> bool {
        self.found.is_some() || self.checking.is_some()
    }

    #[cfg(test)]
    pub fn is_settled(&self) -> bool {
        self.found.is_some() && self.checking.is_none()
    }

    pub fn count(&self) -> usize {
        self.found().iter().filter_map(release).count()
    }

    pub fn offers(&self, item: &PackItem) -> bool {
        self.offered(item).is_some()
    }

    pub fn offered(&self, item: &PackItem) -> Option<&ProjectFile> {
        Some(&release(self.of(item)?)?.listed)
    }

    /// Whether the settings have prereleases offered.
    pub fn offers_prereleases(&self) -> bool {
        self.settings.prereleases
    }

    fn is_ticked(&self, item: &PackItem, release: &Release) -> bool {
        match (self.ticks.get(item), &self.wanted) {
            (Some(&ticked), _) => ticked,
            (None, Some(wanted)) => wanted.contains(item),
            (None, None) => release.listed.release_type == ReleaseType::Release,
        }
    }

    /// The updates to install.
    pub fn ticked(&self) -> impl Iterator<Item = (PackItem, Wish)> {
        self.found().iter().filter_map(|checked| {
            let item = PackItem::of(&checked.entry);
            let wish = checked.update()?;
            self.is_ticked(&item, release(checked)?)
                .then_some((item, wish))
        })
    }

    /// Takes the answer about `items`, or about all, into the modpack's order.
    fn take(&mut self, items: Option<&[PackItem]>, checked: Vec<CheckedMod>, pack: &LocalModpack) {
        self.error = None;
        let checked: Vec<_> = checked
            .into_iter()
            .map(|it| CheckedMod {
                offer: it.offer.map_err(user_facing),
                ..it
            })
            .collect();
        let mut known = match items {
            Some(items) => {
                let mut known = self.found.take().unwrap_or_default();
                known.retain(|it| !items.contains(&PackItem::of(&it.entry)));
                known
            }
            None => Vec::new(),
        };
        // What is new since the last file isn't what is new since this one.
        self.news.retain(|item, _| {
            let mut again = checked.iter().map(|it| PackItem::of(&it.entry));
            !again.any(|it| it == *item)
        });
        known.extend(checked);
        let place = |checked: &CheckedMod| {
            let item = PackItem::of(&checked.entry);
            pack.mods.iter().position(|it| PackItem::of(it) == item)
        };
        known.sort_by_key(place);
        self.found = Some(known);
        self.keep_due(pack);
    }
}

impl ModsTab {
    /// Reads what the settings say about updates, for the rows' menus before
    /// anything is checked.
    pub(super) fn read_update_settings(&self, cx: &mut Context<Self>) {
        let task = Backend::global(cx).run(cx, |host| async move {
            Ok(Settings {
                prereleases: host.setting(&MOD_PRERELEASES)?,
                lists_all: host.setting(&SHOW_UNUPGRADEABLE_MODS)?,
            })
        });
        cx.spawn(async move |this, cx| {
            let read = task.await;
            let _ = this.update(cx, |this, cx| match read {
                Ok(settings) => {
                    this.updates.settings = settings;
                    cx.notify();
                }
                Err(error) => log::warn!("Couldn't read the settings of updates: {error:#}"),
            });
        })
        .detach();
    }

    fn settings_changed(&mut self, cx: &mut Context<Self>) {
        self.read_update_settings(cx);
        if self.updates.were_checked() {
            self.check(None, cx);
        }
    }

    /// Shows the updates and looks for newer ones, with those of `wanted`
    /// ticked if given.
    pub(super) fn open_updates(&mut self, wanted: Option<Vec<PackItem>>, cx: &mut Context<Self>) {
        self.updates.wanted = wanted;
        self.updates.ticks.clear();
        self.updates.are_installed = false;
        self.show(Shown::Updates, cx);
        self.check(None, cx);
    }

    /// Looks for updates of `items`, or of all. What an unfinished check was
    /// after is looked for again with them.
    pub(super) fn check(&mut self, items: Option<Vec<PackItem>>, cx: &mut Context<Self>) {
        let Some(pack) = self.pack.clone() else {
            return;
        };
        let items = match (self.updates.checking.take(), items) {
            (Some((None, _)), _) | (_, None) => None,
            (Some((Some(before), _)), Some(items)) => {
                Some(before.into_iter().chain(items).collect::<Vec<_>>())
            }
            (None, items) => items,
        };
        let asked = items.clone();
        let task = Backend::global(cx).run(cx, |host| async move {
            // It is large, and polled often while many mods are checked.
            let check = async { host.check_mods(&pack, asked.as_deref()).await };
            check.boxed().await
        });
        let about = items.clone();
        let task = cx.spawn(async move |this, cx| {
            let checked = task.await;
            let _ = this.update(cx, |this, cx| {
                this.updates.checking = None;
                match (checked, &this.pack) {
                    (Ok(checked), Some(pack)) => {
                        this.updates.take(about.as_deref(), checked, pack);
                    }
                    (Ok(_), None) => {}
                    (Err(error), _) => this.updates.error = Some(describe(error)),
                }
                cx.notify();
            });
        });
        self.updates.checking = Some((items, task));
        cx.notify();
    }

    /// Installs what is ticked, as one change, so that what several need comes
    /// once.
    pub(super) fn update_ticked(&mut self, cx: &mut Context<Self>) {
        let (items, wishes): (Vec<_>, Vec<_>) = self.updates.ticked().unzip();
        if !items.is_empty() {
            self.start(items, Change::Update(wishes), cx);
        }
    }

    pub(super) fn update_parts(&self) -> Vec<rows::Part> {
        let updates = &self.updates;
        let mut parts = vec![Part::Prereleases];
        if updates.error.is_some() {
            parts.push(Part::Failed);
        } else if updates.found.is_none() {
            parts.push(Part::Checking);
        } else {
            let mut offers = Vec::new();
            let mut rest = Vec::new();
            let mut unchecked = false;
            for (place, checked) in updates.found().iter().enumerate() {
                match &checked.offer {
                    Ok(UpdateOffer::Available(_)) => offers.push(Part::Offer(place)),
                    Ok(UpdateOffer::Barred) => offers.push(Part::Barred(place)),
                    Ok(UpdateOffer::Locked) => rest.push(Part::Rest(place)),
                    Err(_) if !has_none(checked) => unchecked = true,
                    _ if updates.settings.lists_all => rest.push(Part::Rest(place)),
                    _ => {}
                }
            }
            if unchecked {
                parts.push(Part::Unchecked);
            } else if offers.is_empty() {
                parts.push(Part::UpToDate);
            }
            parts.extend(offers.into_iter().chain(rest));
        }
        parts.into_iter().map(rows::Part::Update).collect()
    }

    pub(super) fn render_update_part(&self, part: Part, cx: &mut Context<Self>) -> Div {
        let checked = |place: usize| self.updates.found().get(place);
        let with_row = |place: usize| {
            let checked = checked(place)?;
            Some((checked, self.row(&PackItem::of(&checked.entry))?))
        };
        match part {
            Part::Prereleases => self.render_prereleases(cx),
            Part::Checking => h_flex()
                .debug_selector(|| "checking".into())
                .justify_center()
                .py_12()
                .child(widgets::circular_progress("updates-progress")),
            Part::Failed => {
                let error = self.updates.error.clone().unwrap_or_default();
                let again = self.check_again(cx);
                widgets::failed_state(&error).child(again.mt_5())
            }
            Part::Unchecked => {
                let failed = self.updates.found().iter().filter(|it| !has_none(it));
                let errors: Vec<_> = failed.filter_map(|it| it.offer.as_ref().err()).collect();
                let error = errors.first().map(|error| text::reason(&error.to_string()));
                let error = error.unwrap_or_default();
                let amount = errors.len().to_string();
                let values = [("amount", amount.as_str()), ("error", &error)];
                let key = if self.has_packs() {
                    "fileUpdatesUnchecked"
                } else {
                    "modUpdatesUnchecked"
                };
                let note = widgets::note_of_names(t_with(key, &values));
                widgets::note_with(note, Some(self.check_again(cx)))
            }
            Part::UpToDate => {
                div()
                    .debug_selector(|| "up-to-date".into())
                    .child(widgets::empty_state(
                        MdIcon::Check,
                        t(if self.has_packs() {
                            "allFilesUpToDate"
                        } else {
                            "allModsUpToDate"
                        }),
                        SharedString::default(),
                    ))
            }
            Part::Offer(place) => match with_row(place) {
                Some((checked, row)) => self.render_offer(checked, row, cx),
                None => div(),
            },
            Part::Barred(place) => match with_row(place) {
                Some((_, row)) => self.render_barred(row, cx),
                None => div(),
            },
            Part::Rest(place) => match with_row(place) {
                Some((checked, row)) => self.render_rest(checked, row, cx),
                None => div(),
            },
        }
    }

    fn render_prereleases(&self, cx: &mut Context<Self>) -> Div {
        let p = theme::palette();
        let ops = InFlight::<settings::Op>::global(cx);
        let running = ops.read(cx).iter().find_map(|op| match op {
            settings::Op::Set(Toggle::ModPrereleases, on) => Some(*on),
            _ => None,
        });
        let on = running.unwrap_or(self.updates.settings.prereleases);
        let press = cx.listener(move |_, _, _, cx| {
            let op = settings::Op::Set(Toggle::ModPrereleases, !on);
            InFlight::start(op, cx);
        });
        let switch = div()
            .id("offer-prereleases")
            .debug_selector(|| "offer-prereleases".into())
            .role(Role::Switch)
            .aria_label(t("offerPrereleases"))
            .aria_toggled(Toggled::from(on))
            .tab_index(0)
            .flex_none()
            .p(px(3.))
            .rounded(theme::radius_pill())
            .focus_visible(|this| this.bg(p.primary))
            .on_click(press)
            .child(widgets::setting_switch("offer-prereleases-track", on));
        h_flex()
            .gap_4()
            .px_5()
            .py_4()
            .rounded(theme::radius_card())
            .bg(p.surface)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .child(t("offerPrereleases")),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(p.text_muted)
                            .child(t("offerPrereleasesText")),
                    ),
            )
            .child(switch)
    }

    /// Checks what couldn't be checked again.
    fn check_again(&self, cx: &mut Context<Self>) -> widgets::Button {
        widgets::try_again("check-again", cx)
            .loading(self.updates.checking.is_some())
            .on_click(cx.listener(|this, _, _, cx| {
                let failed = this.updates.found().iter();
                let failed: Vec<_> = failed
                    .filter(|it| it.offer.is_err() && !has_none(it))
                    .map(|it| PackItem::of(&it.entry))
                    .collect();
                this.check((!failed.is_empty()).then_some(failed), cx);
            }))
    }

    fn render_offer(&self, checked: &CheckedMod, row: &ModRow, cx: &mut Context<Self>) -> Div {
        let Some(release) = release(checked) else {
            return div();
        };
        let is_busy = self.is_busy(&row.item, cx);
        let ticked = self.updates.is_ticked(&row.item, release);
        let old = download_file_name(&checked.entry.download_url).unwrap_or_default();
        let (from, to) = text::versions(&old, &release.listed.file_name);
        let mut line = format!("{from} → {to}");
        if row.state.prereleases == PrereleaseChoice::Always {
            let on_here = match row.kind {
                None => t("prereleasesOnHere"),
                Some(_) => t("prereleasesOnFile"),
            };
            line = format!("{line} · {on_here}");
        }
        let mut badges: Vec<_> = mod_ui::release_badge(release.listed.release_type)
            .into_iter()
            .collect();
        badges.extend(self.download_badge(&row.item, cx));
        let tick = widgets::checkbox(rows::id("update", row), ticked)
            .debug_selector({
                let name = row.name.clone();
                move || format!("update-{name}")
            })
            .role(Role::CheckBox)
            .aria_label(row.name.clone())
            .aria_toggled(Toggled::from(ticked))
            .tab_index(0)
            .focus_visible(|this| this.bg(theme::palette().primary))
            .when(is_busy, |this| this.opacity(0.5));
        let toggle = |item: PackItem| {
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                cx.stop_propagation();
                if !this.is_busy(&item, cx) {
                    this.updates.ticks.insert(item.clone(), !ticked);
                    cx.notify();
                }
            })
        };
        let (on_tick, on_card) = (toggle(row.item.clone()), toggle(row.item.clone()));
        let news = self.updates.news.get(&row.item);
        let is_open = news.is_some_and(|news| news.is_open);
        let item = row.item.clone();
        let selector = format!("news-{}", row.name);
        let label = h_flex()
            .gap_1()
            .child(t("whatsNew"))
            .child(widgets::fold_arrow(
                rows::id("news-arrow", row),
                is_open,
                gpui::rems(1.25),
            ));
        let open = widgets::small_pill_button(
            rows::id("news", row),
            Tone::Control,
            SharedString::default(),
            None,
            cx,
        )
        .debug_selector(move || selector)
        .accessibility_label(t("whatsNew"))
        .child(label)
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.unfold_news(&item, cx);
        }));
        let card = row_card(row, false)
            .cursor_pointer()
            .on_click(on_card)
            .child(tick.on_click(on_tick))
            .child(self.render_about(row, true, badges, Some(line.into()), row.written(cx), cx))
            .child(open);
        let news = news.filter(|news| news.is_open);
        v_flex()
            .child(card)
            .children(news.map(|news| self.render_news(row, news, cx)))
    }

    /// What changed in a mod, under its row.
    fn render_news(&self, row: &ModRow, news: &News, cx: &mut Context<Self>) -> AnyElement {
        let content = match &news.text {
            Loadable::Ready(changelogs) => {
                let (text, is_all) = changelog::draw(changelogs, news.limit);
                let item = row.item.clone();
                text.when(!is_all, |this| {
                    let more = widgets::small_pill_button(
                        rows::id("more-news", row),
                        Tone::Control,
                        t("showMore"),
                        None,
                        cx,
                    );
                    this.child(
                        h_flex().child(more.on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(news) = this.updates.news.get_mut(&item) {
                                news.limit += changelog::FOLDED;
                                cx.notify();
                            }
                        }))),
                    )
                })
                .into_any_element()
            }
            Loadable::Failed(error) => changelog::note(error.clone()).into_any_element(),
            Loadable::Idle | Loadable::Loading => {
                widgets::circular_progress(rows::id("news-progress", row)).into_any_element()
            }
        };
        let name = row.name.clone();
        div()
            .debug_selector(move || format!("changelog-{name}"))
            .px_4()
            .py_3()
            .child(content)
            .into_any_element()
    }

    /// Shows or hides what changed in `item`, asking for it the first time and
    /// after a failure.
    pub(super) fn unfold_news(&mut self, item: &PackItem, cx: &mut Context<Self>) {
        if let Some(news) = self.updates.news.get_mut(item) {
            news.is_open = !news.is_open;
            cx.notify();
            if !(news.is_open && matches!(news.text, Loadable::Failed(_))) {
                return;
            }
        }
        let Some(checked) = self.updates.of(item) else {
            return;
        };
        let offered = release(checked).map(|release| release.listed.id.clone());
        let task = changelog::ask(self, checked.entry.clone(), offered, cx);
        let of = item.clone();
        let task = cx.spawn(async move |this, cx| {
            let text = task.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(news) = this.updates.news.get_mut(&of) {
                    news.text = Loadable::from_result(text);
                    cx.notify();
                }
            });
        });
        let news = News {
            is_open: true,
            limit: changelog::FOLDED,
            text: Loadable::Loading,
            _task: task,
        };
        self.updates.news.insert(item.clone(), news);
        cx.notify();
    }

    /// A newer file that only its site gives out.
    fn render_barred(&self, row: &ModRow, cx: &mut Context<Self>) -> Div {
        let page = row.listed.as_ref().map(|it| it.card.project.url.clone());
        let page = page.filter(|url| !url.trim().is_empty());
        let open = page.map(|page| {
            widgets::small_pill_button(
                rows::id("barred", row),
                Tone::Control,
                t("missingOpenPage"),
                Some(MdIcon::OpenInNew),
                cx,
            )
            .on_click(move |_, _, cx| web::open_external(&page, cx))
        });
        let line = t("updateOnlyOnSite");
        let card = row_card(row, false)
            .child(self.render_about(row, true, Vec::new(), Some(line), row.written(cx), cx))
            .children(open);
        div().child(card)
    }

    fn render_rest(&self, checked: &CheckedMod, row: &ModRow, cx: &mut Context<Self>) -> Div {
        let is_locked = matches!(checked.offer, Ok(UpdateOffer::Locked));
        let line = match &checked.offer {
            Ok(UpdateOffer::Locked) => None,
            Err(_) => Some(t("noVersion")),
            Ok(_) => Some(t("noNewerFile")),
        };
        let allow = is_locked.then(|| {
            let name = row.name.clone();
            let op = PackOp {
                modpack: self.name.clone(),
                items: vec![row.item.clone()],
                only_mods: row.kind.is_none(),
                change: Change::Rules(RulesChange {
                    locked: Some(false),
                    ..RulesChange::default()
                }),
            };
            let button = widgets::small_pill_button(
                rows::id("allow", row),
                Tone::Control,
                t("allowUpdates"),
                None,
                cx,
            )
            .debug_selector(move || format!("allow-{name}"));
            ops::op_button(button, op, ops::start, cx)
        });
        let badges = is_locked.then(locked_badge).into_iter().collect();
        let card = row_card(row, false)
            .child(self.render_about(row, false, badges, line, row.written(cx), cx))
            .children(allow);
        div().child(card)
    }

    pub(super) fn updates_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let updates = &self.updates;
        let count = updates.count();
        let title = match count {
            0 => t("updates"),
            _ => t_count("updatesFound", count, &[]),
        };
        let about = if updates.checking.is_some() {
            t("checkingUpdates")
        } else {
            let locked = updates.found().iter();
            let locked = locked.filter(|it| matches!(it.offer, Ok(UpdateOffer::Locked)));
            match locked.count() {
                0 => self.name.clone().into(),
                locked => {
                    let key = if self.has_packs() {
                        "filesLocked"
                    } else {
                        "modsLocked"
                    };
                    let locked = t_count(key, locked, &[]);
                    format!("{} · {locked}", self.name).into()
                }
            }
        };
        let action = (count > 0).then(|| self.update_button(cx));
        self.inside_bar(title, about, action, cx)
    }
}
