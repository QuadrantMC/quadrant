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
    providers::Project,
};

use crate::{
    backend::Backend,
    dialog::{self, Ask, Ready},
    i18n::{describe, t, t_count, t_with},
    installs::{AddSeveral, clash_text},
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

struct AddForm {
    projects: Vec<Arc<Project>>,
    modpack: Arc<LocalModpack>,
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
        .filter(|pack| changeable(pack) && stated_version(&pack.version).is_some())
        .cloned()
        .collect()
}

fn joined<'a>(names: impl Iterator<Item = &'a str>) -> String {
    names.collect::<Vec<_>>().join(", ")
}

impl AddForm {
    fn new(
        projects: Vec<Arc<Project>>,
        packs: &[Arc<LocalModpack>],
        modpack: Arc<LocalModpack>,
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
                    this.modpack = pack;
                    this.find_out(cx);
                }
            });
        };
        let picker = Picker::searchable(choices, &modpack.name, pick, window, cx);
        let mut form = Self {
            projects,
            modpack,
            picker,
            plan: Loadable::Loading,
            planning: Task::ready(()),
            scroll: ScrollHandle::new(),
        };
        form.find_out(cx);
        form
    }

    /// Asks which of them the modpack can have.
    fn find_out(&mut self, cx: &mut Context<Self>) {
        self.plan = Loadable::Loading;
        let name = self.modpack.name.clone();
        let projects: Vec<_> = self.projects.iter().map(|it| (**it).clone()).collect();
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

    fn can_add(&self) -> Option<&SeveralPlan> {
        self.ready().filter(|plan| !plan.wishes.is_empty())
    }

    /// What the modpack can't have and what won't work in it.
    fn warnings(&self) -> Vec<SharedString> {
        let Some(plan) = self.ready() else {
            return Vec::new();
        };
        let (no_version, others): (Vec<_>, Vec<_>) = plan
            .unavailable
            .iter()
            .partition(|it| it.reason == ErrorCode::NoVersion.key());
        let mut warnings = Vec::new();
        if !no_version.is_empty() {
            let names = joined(no_version.iter().map(|it| it.name.as_str()));
            let loader = self.modpack.mod_loader.to_string();
            let values = [
                ("names", names.as_str()),
                ("version", &self.modpack.version),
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

impl Render for AddForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let answer = match &self.plan {
            Loadable::Idle | Loadable::Loading => h_flex()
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
            .child(field(t("severalModpack"), self.picker.field().max_w_full()))
            .child(answer)];
        // The warnings are under it, in as much room as half of it.
        let room = dialog::room(window) * 0.6;
        dialog::scrolling("add-several", &self.scroll, room, parts)
    }
}

/// Asks for the modpack, `target` at first.
pub fn open(
    projects: Vec<Arc<Project>>,
    target: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let packs = fitting(cx);
    let wanted = |pack: &&Arc<LocalModpack>| target.as_ref() == Some(&pack.name);
    let modpack = packs
        .iter()
        .find(wanted)
        .or_else(|| packs.iter().find(|pack| pack.is_applied))
        .or(packs.first());
    let Some(modpack) = modpack.cloned() else {
        return snackbar::show(cx, SnackbarKind::Warning, t("severalNoModpack"));
    };
    let form: Entity<AddForm> = cx.new(|cx| AddForm::new(projects, &packs, modpack, window, cx));
    let (shown, asked, counted, warned) = (form.clone(), form.clone(), form.clone(), form.clone());
    Ask::new(t("addToModpack"), t("severalAdd"))
        .confirm_with(move |cx| match counted.read(cx).can_add() {
            Some(plan) => t_count("severalAddCount", plan.wishes.len(), &[]),
            None => t("severalAdd"),
        })
        .notes(move |cx| {
            let warnings = warned.read(cx).warnings();
            warnings.into_iter().map(widgets::note).collect()
        })
        .open_form(
            move |_, _| shown.clone(),
            move |cx| match asked.read(cx).can_add() {
                Some(_) => Ready::Yes,
                None => Ready::No,
            },
            move |dialog, window, cx| {
                let form = form.read(cx);
                let Some(plan) = form.can_add() else {
                    return;
                };
                let op = AddSeveral {
                    modpack: form.modpack.name.clone(),
                    wishes: plan.wishes.clone(),
                };
                window.close_dialog_by_id(dialog, cx);
                InFlight::start(op, cx);
            },
            window,
            cx,
        );
}
