//! Which modpacks have an entry's worlds and settings, and how to choose others
//! for one, under the worlds on the entry's page. Of a modpack that wasn't
//! played yet it is the whole tab.

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::h_flex;

use super::{choose, ui};
use crate::{
    i18n::{t, t_with},
    instances::{Instances, Op, entries::Entry},
    ops::InFlight,
    pages::modpacks::{in_words, menu::can_change_worlds},
    theme::Tone,
    widgets::{self, Button},
};

pub struct Whose {
    /// The modpack whose they are, unless the instance has none.
    pack: Option<String>,
    /// The instance they are in. A modpack that wasn't played yet has none.
    id: Option<String>,
    instances: Entity<Instances>,
}

impl Whose {
    pub fn new(pack: Option<String>, id: Option<String>, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        cx.observe(&instances, |_, _, cx| cx.notify()).detach();
        InFlight::<Op>::follow(cx);
        Self {
            pack,
            id,
            instances,
        }
    }

    /// Whose the worlds and settings are, and how to choose others.
    fn render_sharing(&self, pack: &str, cx: &mut Context<Self>) -> AnyElement {
        let instances = self.instances.read(cx);
        let entry = instances.entry_for(pack);
        let shared = match &entry {
            Entry::Pack(entry) => in_words(&entry.shared_with),
            Entry::Own(_) => None,
        };
        let text = match (&self.id, shared) {
            (_, Some(names)) => t_with("sharedWith", &[("names", &names)]),
            (Some(_), None) => t("onlyThisModpack"),
            (None, None) => {
                let doubt = instances.doubt();
                doubt.unwrap_or_else(|| t("worldsAtFirstPlay"))
            }
        };
        let changes = Op::PlaceModpack {
            pack: pack.to_string(),
            to: None,
            take_game: false,
            bind: Some(true),
        };
        let busy = InFlight::<Op>::global(cx).read(cx).waits(&changes);
        let can_change = can_change_worlds(pack, cx);
        let pack = pack.to_string();
        let change = widgets::pill_button("change-worlds", Tone::Control, t("change"), None, cx)
            .debug_selector(|| "change-worlds".into())
            .loading(busy)
            .map(widgets::disabled_when(!can_change))
            .on_click(move |_, window, cx| choose::open(pack.clone(), window, cx));
        ui::section(t("worldsAndSettings"))
            .child(with_button(text, change))
            .into_any_element()
    }

    /// That an instance without a modpack has the mods of one all the same, and
    /// the way back to its own.
    fn render_mods(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let info = self.instances.read(cx).get(self.id.as_ref()?)?;
        let runs = t_with("runsModsOf", &[("name", info.modpack.as_ref()?)]);
        let own = Op::DetachModpack(info.instance.id().to_string());
        let busy = InFlight::<Op>::global(cx).read(cx).waits(&own);
        let button =
            widgets::pill_button("own-mods", Tone::Control, t("instanceOwnMods"), None, cx)
                .debug_selector(|| "own-mods".into())
                .loading(busy)
                .on_click(move |_, _, cx| {
                    InFlight::start(own.clone(), cx);
                });
        let card = ui::section(t("mods")).child(with_button(runs, button));
        Some(card.into_any_element())
    }
}

/// A line with a button at its end, which moves below it where both don't fit.
fn with_button(text: SharedString, button: Button) -> impl IntoElement {
    h_flex()
        .flex_wrap()
        .gap_x_4()
        .gap_y_3()
        .child(div().flex_1().flex_basis(rems(14.)).min_w_0().child(text))
        .child(button)
}

impl Render for Whose {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let whose = match self.pack.clone() {
            Some(pack) => Some(self.render_sharing(&pack, cx)),
            None => self.render_mods(cx),
        };
        if self.id.is_some() {
            // The worlds are above it.
            let below = div().pl_6().pr_8().pb_6().children(whose);
            return below.into_any_element();
        }
        let none = ui::hint(t("noWorldsYet")).debug_selector(|| "no-worlds".into());
        let none = ui::card().child(none).into_any_element();
        ui::cards("worlds", [Some(none), whose].into_iter().flatten()).into_any_element()
    }
}
