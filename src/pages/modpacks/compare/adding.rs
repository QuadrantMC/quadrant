//! Adding a single mod of the other modpack: its button, and the dialog that
//! says what that brings.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, Window, div, prelude::FluentBuilder as _,
};
use gpui_component::v_flex;
use quadrant_core::{
    compare::Comparison,
    install::plan::{InstallPlan, Wish},
    models::InstalledMod,
};

use super::CompareForm;
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::Ask,
    i18n::{describe, t, t_with},
    installs::{InstallRequest, ModOp, clash_text},
    local_packs::LocalPacks,
    ops::InFlight,
    pages::pack_ui::muted,
    snackbar::{self, SnackbarKind},
    theme::Tone,
    widgets,
};

impl CompareForm {
    pub(super) fn render_add(
        &self,
        this: &Entity<Self>,
        compared: &Arc<Comparison>,
        entry: &InstalledMod,
        wish: Wish,
        cx: &App,
    ) -> AnyElement {
        let packs = LocalPacks::known(cx);
        let mine = packs.and_then(|packs| packs.read(cx).named(&self.mine));
        if mine.is_some_and(|mine| mine.mods.iter().any(|it| it.is_same_mod(entry))) {
            let done = Tone::Done.colors();
            return widgets::badge(
                t("compareAdded"),
                Some(MdIcon::Check),
                done.fill,
                done.label,
            )
            .flex_none()
            .into_any_element();
        }
        let is_planned = self.planned.as_ref() == Some(entry);
        let runs = InFlight::<ModOp>::is_any(cx, |op| op.downloads(&entry.id, Some(&self.mine)));
        let name = entry.display_name();
        let id = SharedString::from(format!("add-{}-{}", wish.project.provider as u8, entry.id));
        let selector = format!("add-{name}");
        let (this, entry, compared) = (this.downgrade(), entry.clone(), compared.clone());
        let add = widgets::small_pill_button(id, Tone::Control, t("compareAdd"), None, cx)
            .accessibility_label(t_with("compareAddNamed", &[("name", name)]))
            .debug_selector(move || selector)
            .loading(is_planned || runs)
            .map(widgets::disabled_when(self.planned.is_some() || runs))
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.plan(compared.clone(), entry.clone(), wish.clone(), window, cx);
                });
            });
        div().flex_none().child(add).into_any_element()
    }

    /// Finds out what adding `entry` takes, and asks whether to. Its name in
    /// the other modpack is only what somebody wrote there.
    fn plan(
        &mut self,
        compared: Arc<Comparison>,
        entry: InstalledMod,
        wish: Wish,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.planned.is_some() {
            return;
        }
        self.planned = Some(entry.clone());
        self.redraw(cx);
        let (mine, theirs) = (self.mine.clone(), entry.clone());
        let task = Backend::global(cx).run(cx, move |host| async move {
            let wishes = [compared.checked(wish, &theirs).await?];
            let plan = host.plan_install(&mine, &wishes).await?;
            let [wish] = wishes;
            Ok((wish, plan))
        });
        cx.spawn_in(window, async move |this, cx| {
            let plan = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.planned = None;
                this.redraw(cx);
                match plan {
                    Ok((wish, plan)) => {
                        ask_to_add(this.mine.clone(), &entry, wish, &plan, window, cx);
                    }
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
            });
        })
        .detach();
    }
}

/// Says what installing it brings, as its provider calls it.
fn ask_to_add(
    mine: String,
    entry: &InstalledMod,
    wish: Wish,
    plan: &InstallPlan,
    window: &mut Window,
    cx: &mut App,
) {
    let asked = plan.files.iter().find(|file| file.needed_by.is_empty());
    let name = asked.map_or_else(
        || entry.display_name().to_string(),
        |file| file.details.name.clone(),
    );
    let file = asked.and_then(|file| file.listed.as_ref());
    let file = file.map(|file| file.file_name.clone()).unwrap_or_default();
    let along: Vec<_> = plan
        .came_along()
        .map(|it| it.details.name.clone())
        .collect();
    let along =
        (!along.is_empty()).then(|| t_with("compareComesAlong", &[("names", &along.join(", "))]));
    let missing: Vec<_> = plan.missing.iter().map(|it| it.name.clone()).collect();
    let missing = (!missing.is_empty())
        .then(|| t_with("couldntComeAlong", &[("names", &missing.join(", "))]));
    let turned_on: Vec<_> = plan.turned_on.iter().map(|it| it.name.clone()).collect();
    let turned_on = (!turned_on.is_empty())
        .then(|| t_with("compareTurnsOn", &[("names", &turned_on.join(", "))]));
    let clashes = plan.clashes.iter().map(clash_text);
    let notes: Vec<_> = missing.into_iter().chain(clashes).collect();
    let request = InstallRequest {
        id: wish.project.id,
        source: wish.project.provider.into(),
        mod_type: entry.content_type(),
        file: wish.file,
        modpack: Some(mine.clone()),
        content_location: None,
        extras: Vec::new(),
        one_of_many: false,
        is_quick: false,
    };
    let title = t_with("compareAddTitle", &[("name", &name), ("modpack", &mine)]);
    Ask::new(title, t("compareAdd"))
        .notes(move |_| notes.iter().cloned().map(widgets::note_of_names).collect())
        .open(
            move |_, _| {
                v_flex()
                    .gap_2()
                    .debug_selector(|| "compare-adds".into())
                    .child(muted(file.clone()))
                    .children(along.clone())
                    .children(turned_on.clone())
            },
            move |_, cx| {
                InFlight::start(ModOp::Install(request), cx);
            },
            window,
            cx,
        );
}
