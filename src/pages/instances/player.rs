//! Which Minecraft account plays an entry: the default one, or one of its own.
//! It is only a question for who has several.

use gpui::{
    App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, Window,
};
use quadrant_core::account::minecraft::offline_name::is_of_name;
use uuid::Uuid;

use super::ui;
use crate::{
    i18n::{t, t_with},
    instances::{Change, Instances, Op, Players},
    ops::{Ended, InFlight},
    prefs::Prefs,
    widgets::{self, Choice, Picker},
};

pub struct PlayerChoice {
    id: String,
    players: Entity<Players>,
    chosen: Option<Uuid>,
    picker: Picker<Option<Uuid>>,
}

impl PlayerChoice {
    pub fn new(
        id: String,
        chosen: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let this = cx.weak_entity();
        let pick = move |account, cx: &mut App| {
            let _ = this.update(cx, |this, cx| this.pick(account, cx));
        };
        let players = Players::global(cx);
        cx.observe(&players, |_, _, cx| cx.notify()).detach();
        cx.observe_global::<Prefs>(|_, cx| cx.notify()).detach();
        let ops = InFlight::<Op>::global(cx);
        cx.subscribe(&ops, |this, _, ended: &Ended<Op>, cx| {
            if let Op::Edit { id, change } = &ended.op
                && *id == this.id
                && matches!(change, Change::Account(_))
                && ended.result.is_err()
            {
                let instances = Instances::global(cx);
                let instance = instances.read(cx).get(id);
                this.chosen = instance.and_then(|info| info.instance.account);
                cx.notify();
            }
        })
        .detach();
        Self {
            id,
            players,
            chosen,
            picker: Picker::new(Vec::new(), &None, pick, window, cx),
        }
    }

    /// Shows `account`, which was chosen elsewhere.
    pub fn show(&mut self, account: Option<Uuid>, cx: &mut Context<Self>) {
        self.chosen = account;
        cx.notify();
    }

    fn pick(&mut self, account: Option<Uuid>, cx: &mut Context<Self>) {
        self.chosen = account;
        cx.notify();
        let op = Op::Edit {
            id: self.id.clone(),
            change: Change::Account(account),
        };
        // The op tells the stores, one of which may be what is drawn now.
        cx.defer(|cx| Instances::change(op, cx));
    }

    /// Whether there is something to choose, or was when it was.
    pub fn is_a_question(&self, cx: &App) -> bool {
        self.players.read(cx).all().len() > 1 || self.chosen.is_some()
    }

    fn choices(&self, cx: &App) -> Vec<Choice<Option<Uuid>>> {
        let players = self.players.read(cx);
        let default = match players.all().is_empty() {
            true => t("defaultAccount"),
            false => t_with("defaultAccountIs", &[("name", &players.name(0, cx))]),
        };
        let mut choices = vec![Choice::new(default, None)];
        let each = players.all().iter().enumerate();
        choices.extend(
            each.map(|(place, player)| Choice::new(players.name(place, cx), Some(player.uuid))),
        );
        if !choices.iter().any(|choice| choice.value == self.chosen) {
            let label = match self.chosen.is_some_and(is_of_name) {
                true => "offlineNameLine",
                false => "otherAccount",
            };
            choices.push(Choice::new(t(label), self.chosen));
        }
        choices
    }
}

impl Render for PlayerChoice {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let choices = self.choices(cx);
        self.picker.offer(choices, &self.chosen, window, cx);
        let players = self.players.read(cx);
        let is_gone = players.are_all() && players.playing(self.chosen).is_none();
        let is_gone = is_gone && self.chosen.is_some();
        let picker = self.picker.field();
        let picker = ui::wide(picker.debug_selector(|| "player".into()));
        ui::section_with(t("minecraftAccount"), picker).children(is_gone.then(|| {
            let gone = match self.chosen.is_some_and(is_of_name) {
                true => "offlineNameGone",
                false => "accountNotConnected",
            };
            widgets::note(t(gone)).debug_selector(|| "player-gone".into())
        }))
    }
}
