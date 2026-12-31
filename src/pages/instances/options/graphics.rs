//! The graphics card that draws the game, where there are several, and Zink.

use gpui::{
    Context, Div, Global, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::v_flex;
use quadrant_core::{
    launcher::{
        graphics::{ZinkProblem, zink_problem},
        graphics_cards::Card,
        platform::Platform,
    },
    models::{GraphicsCard, GraphicsChoice},
};

use super::{OptionsForm, on_pick};
use crate::{
    backend::Backend,
    i18n::t,
    instances::Group,
    widgets::{self, Choice, Picker},
};

/// What this computer can draw with, once that was looked at. It stays as it is
/// while the app runs, so the next form has it at once.
#[derive(Clone, Default)]
struct Found {
    cards: Vec<Card>,
    /// Why Zink can't work here.
    zink: Option<ZinkProblem>,
}

impl Global for Found {}

pub struct Graphics {
    found: Found,
    card: Picker<GraphicsCard>,
}

impl Graphics {
    pub fn new(window: &mut Window, cx: &mut Context<OptionsForm>) -> Self {
        let choices = [GraphicsCard::Automatic, GraphicsCard::Fast]
            .map(|card| Choice::translated(title(card), card));
        let pick = on_pick(cx, |form, card, cx| {
            form.change(
                Group::Graphics,
                |options| options.graphics_card = Some(card),
                cx,
            )
        });
        let automatic = GraphicsCard::Automatic;
        let card = Picker::new(choices.into(), &automatic, pick, window, cx);
        let found = cx.try_global::<Found>().cloned();
        if found.is_none() {
            look(cx);
        }
        Self {
            found: found.unwrap_or_default(),
            card,
        }
    }
}

fn look(cx: &mut Context<OptionsForm>) {
    let found = Backend::global(cx).run(cx, |host| async move {
        Ok(Found {
            cards: host.launcher().graphics_cards().await,
            zink: tokio::task::spawn_blocking(|| zink_problem(Platform::current())).await?,
        })
    });
    cx.spawn(async move |form, cx| {
        if let Ok(found) = found.await {
            let _ = form.update(cx, |form, cx| {
                cx.set_global(found.clone());
                form.graphics.found = found;
                cx.notify();
            });
        }
    })
    .detach();
}

/// Has the page show these cards.
#[cfg(any(test, feature = "screenshot"))]
pub fn preview_cards(names: &[&str], cx: &mut gpui::App) {
    let cards = names.iter().enumerate().map(|(place, name)| {
        let mut card = Card::default();
        card.name = name.to_string();
        card.is_default = place == 0;
        card.is_fast = place > 0;
        card
    });
    let cards = cards.collect();
    cx.set_global(Found { cards, zink: None });
}

pub fn title(card: GraphicsCard) -> &'static str {
    match card {
        GraphicsCard::Automatic => "graphicsCardAutomatic",
        GraphicsCard::Fast => "graphicsCardFast",
    }
}

impl OptionsForm {
    pub(super) fn fill_graphics(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let card = self.own.graphics_card.unwrap_or_default();
        self.graphics.card.select(&card, window, cx);
    }

    /// Whether there is a card to choose, or was when `chosen` was.
    pub(super) fn has_cards(&self, chosen: Option<GraphicsCard>) -> bool {
        self.graphics.found.cards.len() > 1 || chosen.unwrap_or_default() != GraphicsCard::default()
    }

    pub(super) fn render_graphics(&self, cx: &mut Context<Self>) -> Div {
        let style = self.style();
        let is_on = self.own.graphics == Some(GraphicsChoice::Zink);
        let choice = if is_on {
            GraphicsChoice::Default
        } else {
            GraphicsChoice::Zink
        };
        let zink = SharedString::from("Zink");
        let switch = style
            .switch("zink", zink.clone(), is_on)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.change(
                    Group::Graphics,
                    |options| options.graphics = Some(choice),
                    cx,
                );
            }));
        let mut about = vec![t("zinkHint")];
        about.extend(is_on.then(|| t("zinkNewMinecraft")));
        let problem = self.graphics.found.zink.as_ref().map(|problem| {
            let text = t(match problem {
                ZinkProblem::System => "zinkNotOnMac",
                ZinkProblem::Processor => "zinkNotOnArm",
                ZinkProblem::NoVulkan => "zinkNoVulkan",
                ZinkProblem::NoMesa => "zinkNoMesa",
            });
            widgets::note(text).debug_selector(|| "zink-problem".into())
        });
        let chosen = self.own.graphics_card;
        let card = self.has_cards(chosen).then(|| {
            style.row(
                t("graphicsCard"),
                self.card_meant(chosen.unwrap_or_default())
                    .map(|card| style.hint(card)),
                style.picker("graphics-card", &self.graphics.card),
            )
        });
        let zink = style.row(zink, Some(style.hint(about.join(" "))), switch);
        let rows = card.into_iter().chain([zink]);
        v_flex()
            .gap_3()
            .child(style.stack(rows.map(Div::into_any_element)))
            .children(problem)
    }

    /// The name of the card that `choice` comes to.
    fn card_meant(&self, choice: GraphicsCard) -> Option<SharedString> {
        let mut cards = self.graphics.found.cards.iter();
        let card = cards.find(|card| match choice {
            GraphicsCard::Automatic => card.is_default,
            GraphicsCard::Fast => card.is_fast,
        })?;
        Some(card.name.clone().into())
    }
}
