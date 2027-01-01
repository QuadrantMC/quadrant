//! The dialog that compares a modpack with another one: one on this computer,
//! one in Quadrant Sync, one behind a share code or one in a file. Nothing of
//! the other one is installed unless the user adds a single mod of it, and then
//! the install plan is shown first.

use std::{path::PathBuf, rc::Rc};

use gpui::{
    AnyElement, App, AppContext as _, Context, Div, Entity, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, PathPromptOptions, Render, ScrollHandle, SharedString,
    Styled as _, Task, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    WindowExt as _, h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use quadrant_core::{
    compare::{Compared, Comparison},
    install::plan::{InstallPlan, Wish},
    links::parse_share_code,
    models::InstalledMod,
};
use quadrant_host::PackRef;

use super::cloud::CloudPack;
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{self, Ask, Ready},
    i18n::{describe, t, t_count, t_with},
    installs::{InstallRequest, ModOp, clash_text},
    loadable::Loadable,
    local_packs::LocalPacks,
    ops::InFlight,
    pages::{
        dialog_choice,
        pack_diff::{PackDiffView, Titles},
        pack_ui::{field, muted, text_input},
    },
    snackbar::{self, SnackbarKind},
    theme::Tone,
    widgets::{self, Choice, Picker},
};

#[cfg(test)]
mod tests;

pub struct CompareForm {
    /// The user's own, by name.
    mine: String,
    picker: Option<Picker<PackRef>>,
    code: Entity<InputState>,
    other: Option<PackRef>,
    found: Loadable<Found>,
    asking: Task<()>,
    /// What the plan is asked for, to be added.
    planned: Option<InstalledMod>,
    scroll: ScrollHandle,
}

struct Found {
    /// The other one.
    to: Compared,
    unlisted: usize,
    view: Entity<PackDiffView>,
}

/// Compares the modpack `mine` with whatever the user picks. `cloud` is what
/// there is in Quadrant Sync.
pub fn open(
    mine: String,
    cloud: &[CloudPack],
    window: &mut Window,
    cx: &mut App,
) -> Entity<CompareForm> {
    let title = t_with("compareTitle", &[("name", &mine)]);
    let form = cx.new(|cx| CompareForm::new(mine, cloud, window, cx));
    let shown = form.clone();
    Ask::reading(title).open_form(
        move |_, _| shown.clone(),
        |_| Ready::Yes,
        |dialog, window, cx| window.close_dialog_by_id(dialog, cx),
        window,
        cx,
    );
    form
}

impl CompareForm {
    fn new(mine: String, cloud: &[CloudPack], window: &mut Window, cx: &mut Context<Self>) -> Self {
        let packs = LocalPacks::global(cx);
        cx.observe(&packs, |this, _, cx| this.redraw(cx)).detach();
        let installs = InFlight::<ModOp>::global(cx);
        cx.observe(&installs, |this, _, cx| this.redraw(cx))
            .detach();
        let local = packs.read(cx).listed().filter(|pack| pack.name != mine);
        let local = local.map(|pack| Choice::new(&pack.name, PackRef::Local(pack.name.clone())));
        let synced = cloud.iter().map(|pack| {
            let choice = PackRef::Synced(pack.record.modpack_id.clone());
            Choice::new(&pack.record.name, choice).noted("compareInSync")
        });
        let choices: Vec<_> = local.chain(synced).collect();
        let picker = (!choices.is_empty()).then(|| {
            let this = cx.weak_entity();
            let pick = move |other, cx: &mut App| {
                let _ = this.update(cx, |this, cx| this.pick(other, cx));
            };
            // Its own one isn't in the list, so nothing is picked yet.
            let none = PackRef::Local(mine.clone());
            Picker::searchable(choices, &none, pick, window, cx).asking("comparePick")
        });
        let code = cx.new(|cx| InputState::new(window, cx).placeholder(t("compareCode")));
        cx.subscribe(&code, |this, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change)
                && let Some(code) = parse_share_code(&input.read(cx).value())
            {
                this.pick(PackRef::Shared(code), cx);
            }
        })
        .detach();
        Self {
            mine,
            picker,
            code,
            other: None,
            found: Loadable::Idle,
            asking: Task::ready(()),
            planned: None,
            scroll: ScrollHandle::new(),
        }
    }

    /// Draws the list again, whose buttons say what is installed.
    fn redraw(&self, cx: &mut Context<Self>) {
        if let Loadable::Ready(found) = &self.found {
            found.view.update(cx, |_, cx| cx.notify());
        }
    }

    fn pick(&mut self, other: PackRef, cx: &mut Context<Self>) {
        if self.other.as_ref() != Some(&other) || matches!(self.found, Loadable::Failed(_)) {
            self.other = Some(other);
            self.look(cx);
        }
    }

    fn look(&mut self, cx: &mut Context<Self>) {
        let Some(other) = self.other.clone() else {
            return;
        };
        self.found = Loadable::Loading;
        cx.notify();
        let mine = PackRef::Local(self.mine.clone());
        let task = Backend::global(cx).run(cx, move |host| async move {
            host.compare_modpacks(&mine, &other).await
        });
        self.asking = cx.spawn(async move |this, cx| {
            let found = task.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(compared) => this.show(compared, cx),
                    Err(error) => this.found = Loadable::Failed(describe(error)),
                }
                cx.notify();
            });
        });
    }

    pub fn show(&mut self, compared: Comparison, cx: &mut Context<Self>) {
        let titles = Titles {
            added: t("compareOnlyThere"),
            removed: t("compareOnlyHere"),
        };
        let (to, unlisted) = (compared.to.clone(), compared.unlisted);
        let diff = compared.diff.clone();
        let (this, compared) = (cx.weak_entity(), Rc::new(compared));
        let button = Rc::new(move |entry: &InstalledMod, cx: &App| {
            let wish = compared.wish_for(entry);
            match (this.upgrade(), wish) {
                (Some(this), Some(wish)) => this.read(cx).render_add(&this, entry, wish, cx),
                _ => div().into_any_element(),
            }
        });
        let view = cx.new(|_| {
            PackDiffView::new(diff, titles)
                .with_buttons(button)
                .with_around(rems(25.))
        });
        self.found = Loadable::Ready(Found { to, unlisted, view });
        cx.notify();
    }

    fn render_add(
        &self,
        this: &Entity<Self>,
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
        let (this, entry) = (this.downgrade(), entry.clone());
        let add = widgets::small_pill_button(id, Tone::Control, t("compareAdd"), None, cx)
            .accessibility_label(t_with("compareAddNamed", &[("name", name)]))
            .debug_selector(move || selector)
            .loading(is_planned || runs)
            .map(widgets::disabled_when(self.planned.is_some() || runs))
            .on_click(move |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.plan(entry.clone(), wish.clone(), window, cx);
                });
            });
        div().flex_none().child(add).into_any_element()
    }

    /// Finds out what adding `entry` takes, and asks whether to. Its name in
    /// the other modpack is only what somebody wrote there.
    fn plan(
        &mut self,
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
        let (mine, wishes) = (self.mine.clone(), [wish.clone()]);
        let task = Backend::global(cx).run(cx, move |host| async move {
            host.plan_install(&mine, &wishes).await
        });
        cx.spawn_in(window, async move |this, cx| {
            let plan = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.planned = None;
                this.redraw(cx);
                match plan {
                    Ok(plan) => ask_to_add(this.mine.clone(), &entry, wish, &plan, window, cx),
                    Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
                }
            });
        })
        .detach();
    }

    fn choose_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = dialog_choice(chosen.await);
            let _ = this.update(cx, |this, cx| match chosen {
                Ok(Some(mut paths)) => {
                    if let Some(path) = paths.pop() {
                        this.pick_file(path, cx);
                    }
                }
                Ok(None) => {}
                Err(error) => snackbar::show(cx, SnackbarKind::Error, describe(error)),
            });
        })
        .detach();
    }

    fn pick_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.pick(PackRef::File(path), cx);
    }

    fn render_choices(&self, cx: &mut Context<Self>) -> Div {
        let picker = self.picker.as_ref().map(|picker| {
            field(t("compareWith"), picker.field().max_w_full())
                .debug_selector(|| "compare-pick".into())
        });
        let file = widgets::small_pill_button(
            "compare-file",
            Tone::Control,
            t("compareFile"),
            Some(MdIcon::Folder),
            cx,
        );
        let file = file
            .debug_selector(|| "compare-file".into())
            .on_click(cx.listener(|this, _, window, cx| this.choose_file(window, cx)));
        let code = text_input("compare-code", t("compareCode"), &self.code);
        v_flex().gap_2().children(picker).child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .child(code.flex_1().flex_basis(rems(12.)).min_w_0())
                .child(file),
        )
    }

    fn render_found(&self, cx: &mut Context<Self>) -> Div {
        match &self.found {
            Loadable::Idle => div().child(muted(t("compareHint"))),
            Loadable::Loading => h_flex()
                .h(rems(9.))
                .justify_center()
                .child(widgets::spinner()),
            Loadable::Failed(error) => {
                let again = widgets::try_again("compare-again", cx)
                    .on_click(cx.listener(|this, _, _, cx| this.look(cx)));
                let note = widgets::note(error.clone());
                widgets::note_with(note, Some(again)).debug_selector(|| "compare-failed".into())
            }
            Loadable::Ready(found) => {
                let Compared {
                    name,
                    version,
                    mod_loader,
                } = &found.to;
                let about = match version.is_empty() {
                    true => mod_loader.to_string(),
                    false => format!("{mod_loader} · {version}"),
                };
                let unlisted = (found.unlisted > 0)
                    .then(|| muted(t_count("compareUnlisted", found.unlisted, &[])));
                v_flex()
                    .gap_2()
                    .debug_selector(|| "compared".into())
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::BOLD)
                                    .child(name.clone()),
                            )
                            .child(muted(about).flex_none()),
                    )
                    .child(found.view.clone())
                    .children(unlisted)
            }
        }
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
            },
            move |_, cx| {
                InFlight::start(ModOp::Install(request), cx);
            },
            window,
            cx,
        );
}

impl Render for CompareForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let form = v_flex()
            .gap_4()
            .child(self.render_choices(cx))
            .child(self.render_found(cx));
        v_flex()
            .debug_selector(|| "compare-form".into())
            .child(dialog::scrolling(
                "compare-form",
                &self.scroll,
                dialog::room(window),
                [form],
            ))
    }
}
