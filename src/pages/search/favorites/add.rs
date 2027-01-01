//! Asks which modpack gets the chosen favorites, and says what it can't have
//! before anything is installed.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, Styled as _, Task, WeakEntity, Window,
    div, prelude::FluentBuilder as _,
};
use gpui_component::{WindowExt as _, h_flex, v_flex};
use quadrant_core::{
    error::ErrorCode,
    install::several::SeveralPlan,
    models::{LocalModpack, stated_version},
};

use crate::{
    backend::Backend,
    dialog::{self, Ask, Ready},
    i18n::{describe, t, t_count, t_with},
    installs::{AddSeveral, Chosen, clash_text},
    loadable::Loadable,
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{
        mod_ui::pack_label,
        pack_ui::{changeable, field},
    },
    snackbar::{self, SnackbarKind},
    widgets::{self, Choice, Picker},
};

pub struct AddForm {
    chosen: Chosen,
    /// `None` until the user chooses one, where the one they came for can't be.
    modpack: Option<Arc<LocalModpack>>,
    /// Why it can't.
    refused: Option<SharedString>,
    #[cfg(feature = "launcher")]
    instances: Entity<crate::instances::Instances>,
    picker: Picker<String>,
    plan: Loadable<SeveralPlan>,
    planning: Task<()>,
    scroll: ScrollHandle,
}

/// The modpacks that mods can be found for.
fn fitting(cx: &mut App) -> Vec<Arc<LocalModpack>> {
    let packs = LocalPacks::global(cx);
    let packs = packs.read(cx).listed();
    packs
        .filter(|pack| why_not(pack).is_none())
        .cloned()
        .collect()
}

/// Why no mods can be found for `pack`, as a string key.
fn why_not(pack: &LocalModpack) -> Option<&'static str> {
    if !changeable(pack) {
        return Some("severalTargetUnreadable");
    }
    match stated_version(&pack.version) {
        Some(_) => None,
        None => Some("severalTargetNoVersion"),
    }
}

/// The modpack to start with: `target`, or why it can't be that one. Without a
/// target it is the one in use, or any.
fn first_choice(
    target: Option<&String>,
    packs: &[Arc<LocalModpack>],
    cx: &mut App,
) -> Result<Arc<LocalModpack>, SharedString> {
    let Some(target) = target else {
        let in_use = packs.iter().find(|pack| pack.is_applied);
        let first = in_use.or(packs.first()).cloned();
        return first.ok_or_else(|| t("severalNoModpack"));
    };
    let all = LocalPacks::global(cx);
    let pack = all.read(cx).named(target).cloned();
    let why = match &pack {
        Some(pack) => why_not(pack),
        None => Some("severalTargetGone"),
    };
    match (pack, why) {
        (Some(pack), None) => Ok(pack),
        (_, why) => Err(t_with(why.unwrap_or_default(), &[("name", target)])),
    }
}

fn joined<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

impl AddForm {
    fn new(
        chosen: Chosen,
        packs: &[Arc<LocalModpack>],
        first: Result<Arc<LocalModpack>, SharedString>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let choices = packs
            .iter()
            .map(|pack| Choice::new(pack_label(pack), pack.name.clone()))
            .collect();
        let form: WeakEntity<Self> = cx.weak_entity();
        let pick = move |name: String, cx: &mut App| {
            let _ = form.update(cx, |this, cx| {
                let packs = LocalPacks::global(cx);
                if let Some(pack) = packs.read(cx).named(&name).cloned() {
                    this.modpack = Some(pack);
                    this.refused = None;
                    this.find_out(cx);
                }
            });
        };
        let (modpack, refused) = match first {
            Ok(modpack) => (Some(modpack), None),
            Err(why) => (None, Some(why)),
        };
        let name = modpack.as_ref().map(|pack| pack.name.clone());
        let picker = Picker::searchable(choices, &name.unwrap_or_default(), pick, window, cx);
        #[cfg(feature = "launcher")]
        let instances = crate::instances::Instances::global(cx);
        #[cfg(feature = "launcher")]
        cx.observe(&instances, |_, _, cx| cx.notify()).detach();
        let mut form = Self {
            chosen,
            modpack,
            refused,
            #[cfg(feature = "launcher")]
            instances,
            picker,
            plan: Loadable::Idle,
            planning: Task::ready(()),
            scroll: ScrollHandle::new(),
        };
        form.find_out(cx);
        form
    }

    /// Asks which of them the modpack can have.
    fn find_out(&mut self, cx: &mut Context<Self>) {
        let Some(modpack) = &self.modpack else {
            return;
        };
        self.plan = Loadable::Loading;
        let name = modpack.name.clone();
        let projects = self.chosen.projects.iter();
        let projects: Vec<_> = projects.map(|it| (**it).clone()).collect();
        let task = Backend::global(cx).run(cx, |host| async move {
            host.plan_several(&name, projects).await
        });
        self.planning = cx.spawn(async move |this, cx| {
            let plan = task.await;
            let _ = this.update(cx, |this, cx| {
                this.plan = Loadable::from_result(plan);
                cx.notify();
            });
        });
        cx.notify();
    }

    fn ready(&self) -> Option<&SeveralPlan> {
        match &self.plan {
            Loadable::Ready(plan) => Some(plan),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => None,
        }
    }

    fn can_add(&self, cx: &App) -> Option<(&LocalModpack, &SeveralPlan)> {
        let plan = self.ready().filter(|plan| !plan.wishes.is_empty())?;
        let modpack = self.modpack.as_deref()?;
        (self.held_back(cx).is_empty()).then_some((modpack, plan))
    }

    /// The mods that have to be turned on, while a game has the modpack's files
    /// open.
    fn held_back(&self, _cx: &App) -> String {
        #[cfg(feature = "launcher")]
        if let (Some(modpack), Some(plan)) = (&self.modpack, self.ready())
            && self.instances.read(_cx).playing(&modpack.name).is_some()
        {
            return joined(plan.plan.turned_on.iter().map(|it| it.name.as_str()));
        }
        String::new()
    }

    /// What the modpack can't have and what won't work in it.
    fn warnings(&self, cx: &App) -> Vec<SharedString> {
        let (Some(plan), Some(modpack)) = (self.ready(), &self.modpack) else {
            return Vec::new();
        };
        let (no_version, others): (Vec<_>, Vec<_>) = plan
            .unavailable
            .iter()
            .partition(|it| it.reason == ErrorCode::NoVersion.key());
        let mut warnings = Vec::new();
        let held_back = self.held_back(cx);
        if !held_back.is_empty() {
            warnings.push(t_with("severalWhilePlaying", &[("names", &held_back)]));
        }
        if !no_version.is_empty() {
            let names = joined(no_version.iter().map(|it| it.name.as_str()));
            let loader = modpack.mod_loader.to_string();
            let values = [
                ("names", names.as_str()),
                ("version", &modpack.version),
                ("loader", &loader),
            ];
            warnings.push(t_with("severalNoVersion", &values));
        }
        warnings.extend(others.iter().map(|it| {
            let reason = describe(anyhow::anyhow!(it.reason.clone()));
            format!("{}: {reason}", it.name).into()
        }));
        if !plan.plan.missing.is_empty() {
            let names = joined(plan.plan.missing.iter().map(|it| it.name.as_str()));
            warnings.push(t_with("severalMissing", &[("names", &names)]));
        }
        warnings.extend(plan.plan.clashes.iter().map(clash_text));
        warnings
    }

    fn outcome(&self, plan: &SeveralPlan) -> Div {
        let files = plan.plan.files.iter();
        let asked = files.filter(|file| file.needed_by.is_empty());
        let asked = joined(asked.map(|file| file.details.name.as_str()));
        let came = plan.plan.came_along();
        let came = joined(came.map(|file| file.details.name.as_str()));
        let turned_on = joined(plan.plan.turned_on.iter().map(|it| it.name.as_str()));
        let present = joined(plan.present.iter().map(|it| it.name.as_str()));
        let line = |key, names: String| {
            (!names.is_empty()).then(|| div().child(t_with(key, &[("names", &names)])))
        };
        v_flex()
            .debug_selector(|| "several-outcome".into())
            .gap_2()
            .when(plan.wishes.is_empty(), |this| {
                this.child(t("severalNothing"))
            })
            .children(
                [
                    line("severalAdds", asked),
                    line("severalComesAlong", came),
                    line("severalTurnsOn", turned_on),
                    line("severalPresent", present),
                ]
                .into_iter()
                .flatten(),
            )
    }
}

#[cfg(feature = "screenshot")]
impl AddForm {
    /// Has one without a version and two that don't work together.
    pub fn preview_warnings(&mut self, cx: &mut Context<Self>) {
        use quadrant_core::install::plan::{Clash, FailedUpdate};

        if let Loadable::Ready(plan) = &mut self.plan {
            plan.unavailable.push(FailedUpdate {
                id: "fixture".into(),
                name: "Complementary Reimagined".into(),
                reason: ErrorCode::NoVersion.key().into(),
            });
            plan.plan.clashes.push(Clash {
                name: "Sodium".into(),
                with: "OptiFabric".into(),
            });
        }
        cx.notify();
    }
}

impl Render for AddForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let answer = match &self.plan {
            Loadable::Idle => div().children(self.refused.clone().map(|why| {
                let note = widgets::note(why);
                note.debug_selector(|| "several-refused".into())
            })),
            Loadable::Loading => h_flex()
                .gap_3()
                .child(widgets::spinner())
                .child(t("severalChecking")),
            Loadable::Failed(error) => {
                let again = widgets::try_again("check-again", cx)
                    .on_click(cx.listener(|this, _, _, cx| this.find_out(cx)));
                widgets::note_with(widgets::note(error.clone()), Some(again))
            }
            Loadable::Ready(plan) => self.outcome(plan),
        };
        let parts = [v_flex()
            .gap_4()
            .child(field(
                t("severalModpack"),
                self.picker.field_asking(t("severalChoose")).max_w_full(),
            ))
            .child(answer)];
        // The warnings are under it, in as much room as half of it.
        let room = dialog::room(window) * 0.6;
        dialog::scrolling("add-several", &self.scroll, room, parts)
    }
}

/// Asks which modpack gets what is `chosen`, `target` at first. None when
/// there is none to ask about.
pub fn open(
    chosen: Chosen,
    target: Option<String>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<AddForm>> {
    let packs = fitting(cx);
    let first = match first_choice(target.as_ref(), &packs, cx) {
        Err(why) if packs.is_empty() => {
            snackbar::show(cx, SnackbarKind::Warning, why);
            return None;
        }
        first => first,
    };
    let form: Entity<AddForm> = cx.new(|cx| AddForm::new(chosen, &packs, first, window, cx));
    let (shown, asked, counted, warned) = (form.clone(), form.clone(), form.clone(), form.clone());
    let opened = form.clone();
    Ask::new(t("addToModpack"), t("severalAdd"))
        .confirm_with(move |cx| match counted.read(cx).can_add(cx) {
            Some((_, plan)) => t_count("severalAddCount", plan.wishes.len(), &[]),
            None => t("severalAdd"),
        })
        .notes(move |cx| {
            let warnings = warned.read(cx).warnings(cx);
            warnings.into_iter().map(widgets::note).collect()
        })
        .open_form(
            move |_, _| shown.clone(),
            move |cx| match asked.read(cx).can_add(cx) {
                Some(_) => Ready::Yes,
                None => Ready::No,
            },
            move |dialog, window, cx| {
                let form = form.read(cx);
                let Some((modpack, plan)) = form.can_add(cx) else {
                    return;
                };
                let op = AddSeveral {
                    modpack: modpack.name.clone(),
                    wishes: plan.wishes.clone(),
                    chosen: form.chosen.clone(),
                };
                window.close_dialog_by_id(dialog, cx);
                InFlight::start(op, cx);
            },
            window,
            cx,
        );
    Some(opened)
}
