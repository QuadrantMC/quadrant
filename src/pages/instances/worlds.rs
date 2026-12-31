//! What an entry has of its own: its worlds and the folder with them, and for a
//! modpack which others have them too. A tab of the entry's page.

use gpui::{
    AnyElement, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Window, div,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_host::launcher::InstanceState;

use super::{choose, menu, ui};
use crate::{
    assets::MdIcon,
    backend::Backend,
    i18n::{t, t_with},
    instances::{Instances, Op, entries::Entry},
    loadable::{Loadable, Reload},
    ops::InFlight,
    pages::modpacks::{in_words, menu::can_change_worlds},
    theme::Tone,
    widgets::{self, Button},
};

pub struct Worlds {
    /// The modpack whose they are, unless the instance has none.
    pack: Option<String>,
    /// The instance they are in. A modpack that wasn't played yet has none.
    id: Option<String>,
    instances: Entity<Instances>,
    worlds: Loadable<Vec<String>>,
    reading: Reload,
    /// Whether the game ran when this was last told of a change.
    ran: bool,
}

impl Worlds {
    pub fn new(pack: Option<String>, id: Option<String>, cx: &mut Context<Self>) -> Self {
        let instances = Instances::global(cx);
        cx.observe(&instances, |this, _, cx| this.follow(cx))
            .detach();
        InFlight::<Op>::follow(cx);
        let worlds = match id {
            Some(_) => Loadable::Loading,
            None => Loadable::Ready(Vec::new()),
        };
        let mut this = Self {
            pack,
            id,
            instances,
            worlds,
            reading: Reload::default(),
            ran: false,
        };
        this.ran = this.runs(cx);
        this.read(cx);
        this
    }

    fn runs(&self, cx: &Context<Self>) -> bool {
        let info = self.id.as_ref();
        let info = info.and_then(|id| self.instances.read(cx).get(id));
        info.is_some_and(|info| matches!(info.state, InstanceState::Running { .. }))
    }

    /// The game may have made a world.
    fn follow(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let runs = self.runs(cx);
        if std::mem::replace(&mut self.ran, runs) && !runs {
            self.read(cx);
        }
    }

    /// Looks for the worlds again.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        let worlds = Backend::global(cx).run(cx, |host| async move { host.launcher().worlds(&id) });
        self.reading.start(cx.spawn(async move |this, cx| {
            let worlds = worlds.await;
            let _ = this.update(cx, |this, cx| {
                this.worlds = Loadable::from_result(worlds);
                cx.notify();
            });
        }));
    }

    fn render_worlds(&self) -> Option<AnyElement> {
        let list = match &self.worlds {
            Loadable::Idle | Loadable::Loading => return None,
            Loadable::Failed(error) => ui::problem(error.clone()),
            Loadable::Ready(worlds) if worlds.is_empty() => {
                ui::hint(t("noWorldsYet")).debug_selector(|| "no-worlds".into())
            }
            Loadable::Ready(worlds) => {
                let worlds = worlds.iter().enumerate();
                v_flex().gap_3().children(worlds.map(|(place, world)| {
                    div()
                        .debug_selector(move || format!("world-{place}"))
                        .font_weight(FontWeight::BOLD)
                        .child(world.clone())
                }))
            }
        };
        // The tab says what they are.
        Some(ui::card().child(list).into_any_element())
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

    fn render_folder(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.id.clone()?;
        let label = t("openGameFolder");
        let icon = Some(MdIcon::Folder);
        let open = widgets::pill_button("open-folder", Tone::Control, label, icon, cx)
            .debug_selector(|| "open-folder".into())
            .on_click(move |_, _, cx| menu::open_folder(id.clone(), cx));
        let card = ui::section(t("gameFolder")).child(with_button(t("gameFolderHint"), open));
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

impl Render for Worlds {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let whose = match self.pack.clone() {
            Some(pack) => Some(self.render_sharing(&pack, cx)),
            None => self.render_mods(cx),
        };
        let cards = [self.render_worlds(), whose, self.render_folder(cx)];
        ui::cards("worlds", cards.into_iter().flatten())
    }
}
