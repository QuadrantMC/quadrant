//! The dialog that compares a modpack with another one: one on this computer,
//! one in Quadrant Sync, one behind a share code or one in a file. Nothing of
//! the other one is installed unless the user adds a single mod of it, and then
//! the install plan is shown first.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use gpui::{
    AnyWindowHandle, App, AppContext as _, Context, Div, Entity, FontWeight,
    InteractiveElement as _, IntoElement, ParentElement as _, PathPromptOptions, Render,
    ScrollHandle, Styled as _, Task, Window, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{
    WindowExt as _, h_flex,
    input::{InputEvent, InputState},
    v_flex,
};
use quadrant_core::{
    compare::{Compared, Comparison},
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
    installs::ModOp,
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

mod adding;
#[cfg(test)]
mod tests;

/// What stands around the list once something is picked, in rems: the dialog's
/// own parts, what is compared, and what is counted below it.
const AROUND: f32 = 19.75;

pub struct CompareForm {
    /// The user's own, by name.
    mine: String,
    picker: Option<Picker<PackRef>>,
    code: Entity<InputState>,
    /// Where the fields are, one of which is emptied when another is used.
    window: AnyWindowHandle,
    other: Option<PackRef>,
    /// Whether the user wants another one than what is shown.
    changes: bool,
    found: Loadable<Found>,
    asking: Task<()>,
    /// What the plan is asked for, to be added.
    planned: Option<InstalledMod>,
    scroll: ScrollHandle,
}

struct Found {
    /// The other one.
    to: Compared,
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
            window: window.window_handle(),
            other: None,
            changes: false,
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
            self.empty_fields(Some(&other), cx);
            self.other = Some(other);
            self.look(cx);
        }
        self.changes = false;
        cx.notify();
    }

    /// Empties the fields that `picked` isn't from.
    fn empty_fields(&self, picked: Option<&PackRef>, cx: &mut Context<Self>) {
        let keeps_pack = matches!(picked, Some(PackRef::Local(_) | PackRef::Synced(_)));
        let keeps_code = matches!(picked, Some(PackRef::Shared(_)));
        let window = self.window;
        let this = cx.weak_entity();
        // A field that is just telling of its change can't be changed.
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if let Some(picker) = this.picker.as_ref().filter(|_| !keeps_pack) {
                        picker.select(&PackRef::Local(this.mine.clone()), window, cx);
                    }
                    if !keeps_code {
                        let empty = |code: &mut InputState, cx: &mut Context<InputState>| {
                            code.set_value("", window, cx);
                        };
                        this.code.update(cx, empty);
                    }
                });
            });
        });
    }

    fn change(&mut self, cx: &mut Context<Self>) {
        self.changes = true;
        self.other = None;
        self.empty_fields(None, cx);
        cx.notify();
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
        let unlisted = (unlisted > 0).then(|| t_count("compareUnlisted", unlisted, &[]));
        let diff = compared.diff.clone();
        let (this, compared) = (cx.weak_entity(), Arc::new(compared));
        let button = Rc::new(move |entry: &InstalledMod, cx: &App| {
            let wish = compared.wish_for(entry);
            match (this.upgrade(), wish) {
                (Some(this), Some(wish)) => {
                    this.read(cx).render_add(&this, &compared, entry, wish, cx)
                }
                _ => div().into_any_element(),
            }
        });
        let view = cx.new(|_| {
            PackDiffView::new(diff, titles)
                .with_buttons(button)
                .with_around(rems(AROUND))
                .with_note(unlisted)
        });
        self.found = Loadable::Ready(Found { to, view });
        cx.notify();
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
                let change = (!self.changes).then(|| {
                    let button = widgets::small_pill_button(
                        "compare-change",
                        Tone::Control,
                        t("compareChange"),
                        None,
                        cx,
                    );
                    button
                        .flex_none()
                        .debug_selector(|| "compare-change".into())
                        .on_click(cx.listener(|this, _, _, cx| this.change(cx)))
                });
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
                            .child(muted(about).flex_none())
                            .child(div().flex_1())
                            .children(change),
                    )
                    .child(found.view.clone())
            }
        }
    }
}

impl Render for CompareForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Folded away once there is something to look at.
        let asks = self.changes || !matches!(self.found, Loadable::Ready(_));
        let form = v_flex()
            .gap_4()
            .when(asks, |this| this.child(self.render_choices(cx)))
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
