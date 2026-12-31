//! The dialog that makes a copy of a modpack or a Minecraft.

use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Subscription, Window,
};
#[cfg(feature = "launcher")]
use gpui::{
    InteractiveElement as _, StatefulInteractiveElement as _, accesskit::Toggled, div, rems,
};
use gpui_component::{WindowExt as _, input::InputState, v_flex};
use quadrant_host::PackCopy;

use super::{form, look::Of, op::Op};
use crate::{
    dialog::{Ask, Ready},
    i18n::{t, t_with},
    local_packs::LocalPacks,
    ops::InFlight,
    pages::pack_ui::{self, text_input},
    widgets,
};
#[cfg(feature = "launcher")]
use crate::{
    instances::{self, Instances},
    launcher,
    pages::entry_tabs::name as instance_name,
    sign_in,
};

struct CopyForm {
    of: Of,
    packs: Entity<LocalPacks>,
    name: Entity<InputState>,
    _sanitizes: Option<Subscription>,
    /// The instance whose worlds there are to copy.
    #[cfg(feature = "launcher")]
    plays: Option<String>,
    #[cfg(feature = "launcher")]
    with_worlds: bool,
    /// Whether another Minecraft gets the same modpack, in place of a modpack
    /// with the same mods.
    #[cfg(feature = "launcher")]
    shares_mods: bool,
}

impl CopyForm {
    fn new(of: Of, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = t_with("copyOf", &[("name", of.name())]);
        let (name, sanitizes) = match of {
            Of::Pack(_) => {
                let (input, sanitizes) = form::folder_name(name.clone(), window, cx);
                pack_ui::find_free_name(&input, name.to_string(), window, cx);
                (input, Some(sanitizes))
            }
            #[cfg(feature = "launcher")]
            Of::Own(_) => {
                let input = cx.new(|cx| InputState::new(window, cx).default_value(name));
                (input, None)
            }
        };
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        #[cfg(feature = "launcher")]
        let plays = match &of {
            // The copy of an instance needs a Quadrant ID, and that of its mods none.
            Of::Pack(modpack) if launcher::can_play(cx) => {
                let instances = Instances::global(cx);
                let plays = instances.read(cx).played_with(&modpack.name);
                plays.map(|info| info.instance.id().to_string())
            }
            Of::Pack(_) => None,
            Of::Own(instance) => Some(instance.id().to_string()),
        };
        Self {
            of,
            packs: LocalPacks::global(cx),
            name,
            _sanitizes: sanitizes,
            #[cfg(feature = "launcher")]
            plays,
            #[cfg(feature = "launcher")]
            with_worlds: true,
            #[cfg(feature = "launcher")]
            shares_mods: false,
        }
    }

    /// What the copy is called, or why it can't be that if there is something to
    /// say.
    fn named(&self, cx: &App) -> Result<String, Option<SharedString>> {
        let typed = self.name.read(cx).value();
        #[cfg(feature = "launcher")]
        if self.shares_mods || matches!(self.of, Of::Own(_)) {
            return instance_name(&typed).ok_or(None);
        }
        if typed.trim().is_empty() {
            return Err(None);
        }
        self.packs.read(cx).name_for_new(&typed).map_err(Some)
    }

    fn start(&self, cx: &mut App) {
        let Ok(name) = self.named(cx) else { return };
        match &self.of {
            #[cfg(feature = "launcher")]
            Of::Own(instance) => {
                let copy = instances::Op::Duplicate {
                    id: instance.id().to_string(),
                    name,
                    with_worlds: self.with_worlds,
                };
                let start = |cx: &mut App| {
                    InFlight::start(copy, cx);
                };
                Instances::settle(instance.id(), start, cx);
            }
            #[cfg(feature = "launcher")]
            Of::Pack(modpack) if self.shares_mods => {
                let copy = instances::Op::PlayApart {
                    pack: modpack.name.clone(),
                    plays: self.plays.clone(),
                    name,
                    with_worlds: self.with_worlds,
                };
                InFlight::start(copy, cx);
            }
            Of::Pack(modpack) => {
                let copy = PackCopy {
                    name,
                    #[cfg(feature = "launcher")]
                    plays: self.plays.clone(),
                    #[cfg(feature = "launcher")]
                    with_worlds: self.with_worlds,
                };
                let of = modpack.name.clone();
                InFlight::start(Op::Duplicate { of, copy }, cx);
            }
        }
    }

    /// Whether the mods are its own, for a modpack that can be played.
    #[cfg(feature = "launcher")]
    fn render_mods(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let asks = matches!(self.of, Of::Pack(_)) && launcher::can_play(cx);
        asks.then(|| {
            let choice = |id: &'static str, label, hint, shares| {
                let press = cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, _, cx| {
                    this.shares_mods = shares;
                    cx.notify();
                });
                let is_chosen = self.shares_mods == shares;
                widgets::radio_row(id, is_chosen, t(label), Some(t(hint)), press)
            };
            v_flex()
                .mx(rems(-0.5))
                .child(choice("own-mods", "copyOwnMods", "copyOwnModsHint", false))
                .child(choice(
                    "same-mods",
                    "copySameMods",
                    "copySameModsHint",
                    true,
                ))
        })
    }

    #[cfg(feature = "launcher")]
    fn render_worlds(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.plays.as_ref()?;
        let state = match self.with_worlds {
            true => Toggled::True,
            false => Toggled::False,
        };
        let row = widgets::tick_row("with-worlds", t("copyWorlds"), state)
            .on_click(cx.listener(|this, _, _, cx| {
                this.with_worlds = !this.with_worlds;
                cx.notify();
            }))
            .child(
                div()
                    .text_sm()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(t("copyWorlds")),
            );
        Some(row.debug_selector(|| "with-worlds".into()).mx(rems(-0.5)))
    }
}

impl Render for CopyForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = text_input("copy-name", t("name"), &self.name);
        let wrong = self.named(cx).err().flatten().map(widgets::note);
        let form = v_flex()
            .gap_4()
            .child(v_flex().gap_2().child(name).children(wrong));
        #[cfg(feature = "launcher")]
        let form = form
            .children(self.render_mods(cx))
            .children(self.render_worlds(cx));
        form
    }
}

pub fn open(of: Of, window: &mut Window, cx: &mut App) {
    #[cfg(feature = "launcher")]
    if matches!(of, Of::Own(_)) && sign_in::asks_first(window, cx) {
        return;
    }
    let title = t_with("duplicateTitle", &[("name", of.name())]);
    let form = cx.new(|cx| CopyForm::new(of, window, cx));
    let (shown, asked) = (form.clone(), form.clone());
    Ask::new(title, t("duplicate")).open_form(
        move |_, _| shown.clone(),
        move |cx| match asked.read(cx).named(cx) {
            Ok(_) => Ready::Yes,
            Err(_) => Ready::No,
        },
        move |dialog, window, cx| {
            window.close_dialog_by_id(dialog, cx);
            form.update(cx, |form, cx| form.start(cx));
        },
        window,
        cx,
    );
}
