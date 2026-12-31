//! The dialog that asks which games packs go to.

use std::path::PathBuf;

use gpui::accesskit::Toggled;
use gpui::{
    App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, PathPromptOptions, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{WindowExt as _, scroll::ScrollableElement as _, v_flex};
use quadrant_core::content::{ContentLocation, ContentLocationKind};

use super::{
    model::{SectionFiles, copy_targets, location_title, rank},
    op::{Destination, Op},
};
use crate::{
    dialog::{Ask, Ready},
    i18n::{describe, t, t_count},
    ops::InFlight,
    pages::{dialog_choice, pack_ui::muted},
    snackbar::{self, SnackbarKind},
    theme,
    widgets::{self, tick_row},
};

/// Asks where the packs `files` are to be copied, and copies them there.
pub fn ask_copy(
    title: SharedString,
    games: &[ContentLocation],
    files: &[SectionFiles],
    window: &mut Window,
    cx: &mut App,
) {
    let targets = copy_targets(games, files);
    let from = |game: &&ContentLocation| {
        let mut files = files.iter();
        files.any(|group| group.section.location == game.id)
    };
    // They most likely are for the version of the game they are in.
    let from: Vec<_> = games.iter().filter(from).collect();
    let is_other_version = |game: &ContentLocation| {
        let known = |game: &ContentLocation| game.minecraft_version.clone();
        let there = known(game);
        there.is_some()
            && !from.is_empty()
            && from
                .iter()
                .all(|from| known(from).is_some() && known(from) != there)
    };
    let choices = games.iter().filter_map(|game| {
        let target = targets.iter().find(|target| target.location == game.id)?;
        let mut choice = Choice::of(game);
        if is_other_version(game) {
            choice.facts.push(t("packsOtherVersion"));
        }
        choice.has_all = target.groups.is_empty();
        Some((rank(game), choice))
    });
    let copy = {
        let targets = targets.clone();
        move |chosen: Vec<Destination>| {
            let is_chosen = |id: &str| chosen.iter().any(|to| to.location == id);
            let targets = targets.iter().filter(|target| is_chosen(&target.location));
            Op::Copy(targets.cloned().collect())
        }
    };
    ask(
        title,
        t("copySelection"),
        choices.collect(),
        copy,
        window,
        cx,
    );
}

/// Asks for files of this computer and where they go, and adds them.
pub fn ask_add(games: Vec<ContentLocation>, window: &mut Window, cx: &mut App) {
    let chosen = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: None,
    });
    window
        .spawn(cx, async move |cx| {
            let chosen = dialog_choice(chosen.await);
            let _ = cx.update(|window, cx| match chosen {
                Ok(Some(paths)) => add(paths, &games, window, cx),
                Ok(None) => {}
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
        })
        .detach();
}

/// Adds the files at `paths` to the only game, or to those that are picked.
pub fn add(paths: Vec<PathBuf>, games: &[ContentLocation], window: &mut Window, cx: &mut App) {
    if games.is_empty() {
        return snackbar::show(cx, SnackbarKind::Error, t("errorNoGameYet"));
    }
    let title = t_count("packsAddTitle", paths.len(), &[]);
    let choices: Vec<_> = games.iter().map(|it| (rank(it), Choice::of(it))).collect();
    let add = move |to| Op::Add {
        paths: paths.clone(),
        to,
    };
    match &choices[..] {
        [(_, only)] => {
            InFlight::start(add(vec![only.to.clone()]), cx);
        }
        _ => ask(title, t("packsAdd"), choices, add, window, cx),
    }
}

/// A game to pick.
struct Choice {
    to: Destination,
    facts: Vec<SharedString>,
    /// Nothing is left to bring there.
    has_all: bool,
}

impl Choice {
    fn of(game: &ContentLocation) -> Self {
        let whose = match game.kind {
            ContentLocationKind::Prism => Some(t("prismLauncher")),
            _ => None,
        };
        let loader = game.mod_loader.map(|loader| loader.to_string().into());
        let version = game.minecraft_version.clone().map(SharedString::from);
        Self {
            to: Destination {
                location: game.id.clone(),
                title: location_title(game),
            },
            facts: [whose, loader, version].into_iter().flatten().collect(),
            has_all: false,
        }
    }
}

fn ask(
    title: SharedString,
    confirm: SharedString,
    mut choices: Vec<(usize, Choice)>,
    op: impl Fn(Vec<Destination>) -> Op + 'static,
    window: &mut Window,
    cx: &mut App,
) {
    choices.sort_by_key(|(rank, _)| *rank);
    let choices: Vec<_> = choices.into_iter().map(|(_, choice)| choice).collect();
    let mut open = choices.iter().filter(|choice| !choice.has_all);
    // The only one there is needs no press.
    let is_only = open.next().is_some() && open.next().is_none();
    let ticked = choices.iter().map(|choice| is_only && !choice.has_all);
    let ticked = ticked.collect();
    let view = cx.new(|_| Places {
        ticked,
        choices,
        scroll: ScrollHandle::new(),
    });
    let chosen = |view: &Entity<Places>, cx: &App| view.read(cx).chosen();
    let (read, pressed) = (view.clone(), view.clone());
    Ask::new(title, confirm).open_form(
        move |_, _| view.clone(),
        move |cx| match chosen(&read, cx).is_empty() {
            true => Ready::No,
            false => Ready::Yes,
        },
        move |id, window, cx| {
            if InFlight::start(op(chosen(&pressed, cx)), cx) {
                window.close_dialog_by_id(id, cx);
            } else {
                snackbar::show(cx, SnackbarKind::Error, t("packsBusy"));
            }
        },
        window,
        cx,
    );
}

struct Places {
    choices: Vec<Choice>,
    ticked: Vec<bool>,
    scroll: ScrollHandle,
}

impl Places {
    fn chosen(&self) -> Vec<Destination> {
        let choices = self.choices.iter().zip(&self.ticked);
        let chosen = choices.filter(|(_, ticked)| **ticked);
        chosen.map(|(choice, _)| choice.to.clone()).collect()
    }

    fn render_choice(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = theme::palette();
        let choice = &self.choices[index];
        let is_ticked = self.ticked[index] || choice.has_all;
        let facts: Vec<_> = choice.facts.iter().map(|fact| &fact[..]).collect();
        let facts = facts.join(" · ");
        let row = tick_row(
            ("place", index),
            choice.to.title.clone(),
            Toggled::from(is_ticked),
        )
        .debug_selector(|| format!("place-{}", choice.to.location))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .truncate()
                        .child(choice.to.title.clone()),
                )
                .when(!facts.is_empty(), |this| {
                    this.child(muted(facts).truncate())
                }),
        );
        if choice.has_all {
            let badge = widgets::badge(t("packsHasIt"), None, p.control, p.text_soft);
            return row.still(true).opacity(0.6).child(badge.flex_none());
        }
        row.on_click(cx.listener(move |this, _, _, cx| {
            this.ticked[index] ^= true;
            cx.notify();
        }))
    }
}

impl Render for Places {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<_> = (0..self.choices.len())
            .map(|index| self.render_choice(index, cx).into_any_element())
            .collect();
        // What the dialog has around it, and the window's edges.
        let around = rems(16.) * window.rem_size();
        let room = window.viewport_size().height - around;
        let rows = v_flex()
            .id("places")
            .max_h(room.clamp(around / 4., rems(24.) * window.rem_size()))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .children(rows);
        // The ticks line up with the title, and the rows reach out around them.
        div()
            .mx(rems(-0.5))
            .relative()
            .child(rows)
            .vertical_scrollbar(&self.scroll)
    }
}
