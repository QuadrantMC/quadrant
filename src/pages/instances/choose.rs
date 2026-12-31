//! The dialog that asks which instance a modpack is played with.

use gpui::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window,
};
use gpui_component::v_flex;

use super::ui;
use crate::{
    dialog::Ask,
    i18n::{t, t_with},
    instances::{Instances, Op, mismatch, play},
    ops::InFlight,
    widgets::{self, Choice, Picker},
};

/// What the choice is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Play,
    /// Only for the next time it is played.
    Bind,
}

struct Chooser {
    pack: String,
    purpose: Purpose,
    instance: Picker<Option<String>>,
    /// `None` for a new one.
    chosen: Option<String>,
    always: bool,
}

impl Chooser {
    fn new(pack: String, purpose: Purpose, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        let instances = instances.read(cx);
        let now = instances
            .bound_to(&pack)
            .or_else(|| instances.of_modpack(&pack));
        let chosen = now.map(|info| info.instance.id().to_string());
        let choices = instances.all().iter().map(|info| {
            let instance = &info.instance;
            let title = format!("{} ({})", instance.name, mismatch::facts(instance));
            Choice::new(title, Some(instance.id().to_string()))
        });
        let choices = std::iter::once(Choice::translated("createInstance", None))
            .chain(choices)
            .collect();
        let this = cx.weak_entity();
        let choose = move |chosen, cx: &mut App| {
            let _ = this.update(cx, |this, cx| {
                this.chosen = chosen;
                cx.notify();
            });
        };
        Self {
            instance: Picker::searchable(choices, &chosen, choose, window, cx),
            pack,
            purpose,
            chosen,
            always: true,
        }
    }

    /// What the instance becomes by it, if that isn't how it is.
    fn hint(&self, cx: &mut App) -> Option<&'static str> {
        let Some(id) = &self.chosen else {
            return Some("newInstanceForModpackHint");
        };
        let instances = Instances::global(cx);
        let info = instances.read(cx).get(id)?;
        (info.modpack.as_ref() != Some(&self.pack)).then_some("instanceTakesModpackHint")
    }

    fn confirm(&self, window: &mut Window, cx: &mut App) {
        let (pack, to) = (self.pack.clone(), self.chosen.clone());
        match (self.purpose, to) {
            (Purpose::Play, to) => play::play_modpack(pack, to, self.always, window, cx),
            (Purpose::Bind, Some(id)) => {
                InFlight::start(Op::Bind { pack, to: Some(id) }, cx);
            }
            (Purpose::Bind, None) => {
                let op = Op::PlaceModpack {
                    pack,
                    to: None,
                    take_game: false,
                    bind: Some(true),
                };
                InFlight::start(op, cx);
            }
        }
    }
}

impl Render for Chooser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let picker = self
            .instance
            .field()
            .debug_selector(|| "choose-instance".into());
        let hint = self.hint(cx);
        let always = (self.purpose == Purpose::Play).then(|| {
            let switch = widgets::setting_switch("always", self.always)
                .debug_selector(|| "always".into())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.always = !this.always;
                    cx.notify();
                }));
            ui::switch_row(switch, t("modpackAlwaysWithIt"))
        });
        v_flex()
            .gap_4()
            .child(
                v_flex()
                    .gap_2()
                    .child(ui::field(t("instance"), picker))
                    .children(hint.map(|hint| ui::hint(t(hint)))),
            )
            .children(always)
    }
}

/// Asks which instance the modpack `pack` is for, with the one it has chosen
/// already.
pub fn open(pack: String, purpose: Purpose, window: &mut Window, cx: &mut App) {
    let (title, confirm) = match purpose {
        Purpose::Play => ("playModpackTitle", "play"),
        Purpose::Bind => ("bindModpackTitle", "bindModpackConfirm"),
    };
    let ask = Ask::new(t_with(title, &[("name", &pack)]), t(confirm)).of_launcher();
    let form: Entity<Chooser> = cx.new(|cx| Chooser::new(pack, purpose, window, cx));
    let shown = form.clone();
    ask.open(
        move |_, _| shown.clone(),
        move |window, cx| form.update(cx, |form, cx| form.confirm(window, cx)),
        window,
        cx,
    );
}
