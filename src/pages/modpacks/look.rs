//! The dialog that asks what a modpack or a Minecraft is called and which icon it
//! has.

use std::sync::Arc;

use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, Context, Entity, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, accesskit::Role, div, px,
};
use gpui_component::{WindowExt as _, dialog::DialogId, h_flex, input::InputState, v_flex};
#[cfg(feature = "launcher")]
use quadrant_core::launcher::instance::Instance;
use quadrant_core::{
    entries::{
        EntryKey,
        icons::{EntryIcon, Icon},
    },
    models::LocalModpack,
    pack_dir::clean_name,
};

use super::{
    form::{self, NewModpack},
    op::Op,
};
use crate::{
    arrangement::Arrangement,
    assets::MdIcon,
    backend::Backend,
    dialog::{Ask, Ready},
    i18n::{describe, t, t_with},
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{
        dialog_choice,
        entry_icon::{self, Own, Size, TO_CHOOSE, icon_of},
        pack_ui::text_input,
    },
    theme::{self, Colors, Tone},
    widgets,
};
#[cfg(feature = "launcher")]
use crate::{
    instances::{self, Change, Instances},
    pages::entry_tabs::name as instance_name,
};

/// What gets the name and the icon.
#[derive(Clone)]
pub enum Of {
    Pack(Arc<LocalModpack>),
    #[cfg(feature = "launcher")]
    Own(Box<Instance>),
}

impl Of {
    pub fn key(&self) -> EntryKey {
        match self {
            Self::Pack(modpack) => EntryKey::pack(&modpack.name),
            #[cfg(feature = "launcher")]
            Self::Own(instance) => EntryKey::own(instance.id()),
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Self::Pack(modpack) => &modpack.name,
            #[cfg(feature = "launcher")]
            Self::Own(instance) => &instance.name,
        }
    }

    /// `typed` as its name, or why it can't be that if there is something to say.
    fn named(&self, typed: &str, packs: &LocalPacks) -> Result<String, Option<SharedString>> {
        match self {
            Self::Pack(modpack) => {
                let clean = clean_name(typed).ok_or(None)?;
                // Another way to write the same folder is no other modpack.
                if clean.to_lowercase() == modpack.name.to_lowercase() {
                    return Ok(clean);
                }
                packs.name_for_new(&clean).map_err(Some)
            }
            #[cfg(feature = "launcher")]
            Self::Own(_) => instance_name(typed).ok_or(None),
        }
    }
}

struct LookForm {
    of: Of,
    packs: Entity<LocalPacks>,
    name: Entity<InputState>,
    _sanitizes: Option<Subscription>,
    icon: EntryIcon,
    /// The picture of the user's own that is offered.
    picture: Option<String>,
    reads_picture: bool,
    failed: Option<SharedString>,
}

impl LookForm {
    fn new(of: Of, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let icon = Arrangement::global(cx).read(cx).icon(&of.key()).clone();
        let name = SharedString::from(of.name().to_string());
        let (name, sanitizes) = match of {
            Of::Pack(_) => {
                let (name, sanitizes) = form::folder_name(name, window, cx);
                (name, Some(sanitizes))
            }
            #[cfg(feature = "launcher")]
            Of::Own(_) => {
                let name = cx.new(|cx| InputState::new(window, cx).default_value(name));
                (name, None)
            }
        };
        // The icon that goes with the name follows it.
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        entry_icon::follow(cx);
        let picture = match &icon.chosen {
            Some(Icon::Picture(picture)) => Some(picture.clone()),
            _ => None,
        };
        Self {
            of,
            packs: LocalPacks::global(cx),
            name,
            _sanitizes: sanitizes,
            icon,
            picture,
            reads_picture: false,
            failed: None,
        }
    }

    fn named(&self, cx: &App) -> Result<String, Option<SharedString>> {
        self.of
            .named(&self.name.read(cx).value(), self.packs.read(cx))
    }

    /// What there is to choose from, with what the tests call each and a screen
    /// reader says.
    fn choices(&self, own: &Own) -> Vec<(Option<Icon>, String, SharedString)> {
        let mut choices = Vec::new();
        if self.icon.website.is_some() {
            choices.push((None, "icon-website".to_string(), t("iconFromWebsite")));
        }
        for icon in own.icons() {
            let (name, label) = match icon {
                Icon::Mods => ("icon-mods", t("iconFromMods")),
                Icon::World => ("icon-world", t("iconFromWorld")),
                _ => ("icon-name", t("iconFromName")),
            };
            // The first is what it has while nothing is chosen.
            let icon = (!choices.is_empty()).then_some(icon);
            choices.push((icon, name.to_string(), label));
        }
        for number in 0..TO_CHOOSE {
            let shown = (number + 1).to_string();
            choices.push((
                Some(Icon::Look(number)),
                format!("icon-look-{number}"),
                t_with("iconLook", &[("number", &shown)]),
            ));
        }
        if let Some(picture) = &self.picture {
            let icon = Icon::Picture(picture.clone());
            choices.push((Some(icon), "icon-picture".into(), t("iconPicture")));
        }
        choices
    }

    /// The one that is shown while `icon` is chosen, which is the first of
    /// `choices` for none and for one that is gone.
    fn shown<'a>(
        icon: &Option<Icon>,
        choices: &'a [(Option<Icon>, String, SharedString)],
    ) -> Option<&'a Option<Icon>> {
        let mut icons = choices.iter().map(|(choice, ..)| choice);
        let chosen = icons
            .clone()
            .find(|choice| icon.is_some() && *choice == icon);
        chosen.or_else(|| icons.next())
    }

    fn render_choice(
        &self,
        (choice, name, label): (Option<Icon>, String, SharedString),
        is_chosen: bool,
        own: &Own,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let p = theme::palette();
        let typed = self.name.read(cx).value();
        let shown = EntryIcon {
            chosen: choice.clone(),
            website: self.icon.website.clone(),
        };
        let icon = icon_of(&shown, &typed, own, Size::Row, cx);
        let line = if is_chosen {
            p.positive
        } else {
            p.positive.alpha(0.)
        };
        let selector = name.clone();
        let cell = div()
            .id(SharedString::from(name))
            .debug_selector(move || selector)
            .role(Role::RadioButton)
            .aria_label(label)
            .aria_toggled(is_chosen.into())
            .tab_index(0)
            .focus_visible(|this| this.bg(p.control_hover))
            .flex_none()
            .p(px(3.))
            .border_2()
            .border_color(line)
            .rounded(theme::radius(1.125))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.icon.chosen = choice.clone();
                cx.notify();
            }));
        widgets::glow(
            cell,
            Colors::new(p.control.alpha(0.), p.control_hover, p.text),
        )
        .child(icon)
        .into_any_element()
    }

    /// Has the user pick a picture, and keeps a small copy of it.
    fn pick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let picked = match dialog_choice(chosen.await) {
                Ok(Some(paths)) => paths.into_iter().next().map(Ok),
                Ok(None) => None,
                Err(error) => Some(Err(error)),
            };
            let Some(picked) = picked else { return };
            let kept = match picked {
                Ok(path) => {
                    let task = this.update(cx, |this, cx| {
                        this.reads_picture = true;
                        this.failed = None;
                        cx.notify();
                        Backend::global(cx)
                            .run(cx, |host| async move { host.keep_picture(path).await })
                    });
                    match task {
                        Ok(task) => task.await,
                        Err(_) => return,
                    }
                }
                Err(error) => Err(error),
            };
            let _ = this.update(cx, |this, cx| this.picked(kept, cx));
        })
        .detach();
    }

    fn picked(&mut self, kept: anyhow::Result<String>, cx: &mut Context<Self>) {
        self.reads_picture = false;
        match kept {
            Ok(picture) => {
                self.icon.chosen = Some(Icon::Picture(picture.clone()));
                self.picture = Some(picture);
            }
            Err(error) => self.failed = Some(describe(error)),
        }
        cx.notify();
    }

    fn ready(&self, cx: &App) -> Ready {
        if InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Update { .. })) {
            Ready::Working
        } else if self.reads_picture || self.named(cx).is_err() {
            Ready::No
        } else {
            Ready::Yes
        }
    }

    /// Saves both and closes `dialog`, which stays when a modpack couldn't be
    /// renamed.
    fn save(&self, dialog: DialogId, window: &mut Window, cx: &mut App) {
        let Ok(name) = self.named(cx) else { return };
        let key = self.of.key();
        let chosen = self.icon.chosen.clone();
        let is_other = Arrangement::global(cx).read(cx).icon(&key).chosen != chosen;
        let choose = move |key: EntryKey, cx: &mut App| {
            if is_other {
                Arrangement::choose_icon(key, chosen, cx);
            }
        };
        match &self.of {
            Of::Pack(modpack) if name != modpack.name => {
                // Its game may have been changed since the dialog was opened.
                let now = self.packs.read(cx).named(&modpack.name);
                let modpack = now.unwrap_or(modpack);
                let to = NewModpack {
                    name: name.clone(),
                    version: modpack.version.clone(),
                    loader: modpack.mod_loader,
                };
                let rename = Op::Update {
                    from: modpack.name.clone(),
                    to,
                };
                let handle = window.window_handle();
                let renamed = move |result: &Result<_, SharedString>, cx: &mut App| {
                    if result.is_ok() {
                        // Not before, since the icon it had goes to the new name first.
                        choose(EntryKey::pack(name), cx);
                        let _ = handle.update(cx, |_, window, cx| {
                            window.close_dialog_by_id(dialog, cx);
                        });
                    }
                };
                InFlight::start_then(rename, renamed, cx);
                return;
            }
            Of::Pack(_) => {}
            #[cfg(feature = "launcher")]
            Of::Own(instance) if name != instance.name => {
                let rename = instances::Op::Edit {
                    id: instance.id().to_string(),
                    change: Change::Name(name),
                };
                Instances::change(rename, cx);
            }
            #[cfg(feature = "launcher")]
            Of::Own(_) => {}
        }
        choose(key, cx);
        window.close_dialog_by_id(dialog, cx);
    }
}

impl Render for LookForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = text_input("entry-name", t("name"), &self.name);
        let wrong = self.named(cx).err().flatten();
        let wrong = wrong.map(|why| widgets::note(why).debug_selector(|| "wrong-name".into()));
        let failed = self.failed.clone();
        let failed = failed.map(|why| widgets::note(why).debug_selector(|| "wrong-picture".into()));
        let own = Own::of(&self.of.key(), cx);
        let choices = self.choices(&own);
        let shown = Self::shown(&self.icon.chosen, &choices).cloned();
        let choices = choices.into_iter().map(|choice| {
            let is_chosen = shown.as_ref() == Some(&choice.0);
            self.render_choice(choice, is_chosen, &own, cx)
        });
        let choices: Vec<_> = choices.collect();
        let pick = widgets::wide_button(
            "choose-picture",
            Tone::Control,
            t("choosePicture"),
            MdIcon::Folder,
            cx,
        )
        .debug_selector(|| "choose-picture".into())
        .loading(self.reads_picture)
        .on_click(cx.listener(|this, _, window, cx| this.pick(window, cx)));
        v_flex()
            .gap_4()
            .child(v_flex().gap_2().child(name).children(wrong))
            .child(
                // The rings reach out, so that the pictures line up with the field.
                h_flex().mx(px(-5.)).flex_wrap().gap_2().children(choices),
            )
            .child(v_flex().items_start().gap_2().child(pick).children(failed))
    }
}

pub fn open(of: Of, window: &mut Window, cx: &mut App) {
    let form = cx.new(|cx| LookForm::new(of, window, cx));
    let (shown, asked) = (form.clone(), form.clone());
    Ask::new(t("nameAndIcon"), t("save")).open_form(
        move |_, _| shown.clone(),
        move |cx| asked.read(cx).ready(cx),
        move |dialog, window, cx| {
            form.update(cx, |form, cx| form.save(dialog, window, cx));
        },
        window,
        cx,
    );
}
