//! How the dialog looks: all of it is one scrolling list, with what is picked,
//! chosen and wrong above what was found.

use gpui::{
    AnyElement, App, ClickEvent, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, Window, div, list,
    prelude::FluentBuilder as _, rems,
};
use gpui_component::{h_flex, v_flex};
use quadrant_core::{error::ErrorCode, install::moving::WithoutFile};

use super::{MoveForm, form};
use crate::{
    dialog,
    i18n::{describe, t, t_count, t_with},
    installs::clash_text,
    loadable::Loadable,
    pages::pack_ui::{field, muted, text_input},
    widgets,
};

/// How many rows are all laid out, for a dialog that is only as high as they
/// are. More would take too long in every frame, so then it is as high as it can
/// be.
const LAID_OUT: usize = 40;

impl MoveForm {
    /// What the files for the target say of each other.
    fn notes(&self) -> Vec<Div> {
        let Some(plan) = self.plan() else {
            return Vec::new();
        };
        let named = |key, names: Vec<&str>| {
            let names = names.join(", ");
            (!names.is_empty()).then(|| t_with(key, &[("names", &names)]))
        };
        let no_version = ErrorCode::NoVersion.key();
        let (missing, refused): (Vec<_>, Vec<_>) =
            plan.missing.iter().partition(|it| it.reason == no_version);
        let missing = missing.iter().map(|it| it.name.as_str()).collect();
        let refused = refused.into_iter().map(|it| {
            let reason = describe(anyhow::anyhow!(it.reason.clone()));
            t_with("moveMissingWhy", &[("name", &it.name), ("reason", &reason)])
        });
        let off = plan.needed_off.iter().map(|it| {
            let names = it.because_of.join(", ");
            let says = [("names", names.as_str()), ("name", &it.name)];
            t_count("moveNeededOff", it.because_of.len(), &says)
        });
        let counted = |key, count| (count > 0).then(|| t_count(key, count, &[]));
        let unchecked = plan.unchecked.iter().map(String::as_str).collect();
        named("moveMissing", missing)
            .into_iter()
            .chain(refused)
            .chain(counted("moveBeyond", plan.beyond))
            .chain(off)
            .chain(plan.clashes.iter().map(clash_text))
            .chain(named("moveUnchecked", unchecked))
            .chain(counted("moveNotThere", plan.not_there_yet))
            .map(widgets::note_of_names)
            .collect()
    }

    /// What stands above the list, or in place of it.
    fn render_found(&self, cx: &mut Context<Self>) -> Div {
        let again = |cx: &mut Context<Self>| {
            widgets::try_again("move-again", cx)
                .debug_selector(|| "move-again".into())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.look_again(window, cx);
                }))
        };
        let found = match &self.found {
            Loadable::Idle => return div().child(muted(t("movePick"))),
            Loadable::Loading => {
                return div()
                    .h(rems(9.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .debug_selector(|| "move-looks".into())
                    .child(widgets::spinner());
            }
            Loadable::Failed(error) => {
                let note = widgets::note(error.clone());
                return widgets::note_with(note, Some(again(cx)));
            }
            Loadable::Ready(found) => found,
        };
        // While the copy is made there is nothing to decide any more.
        let is_making = self.making.is_some();
        let incomplete = (found.plan().is_incomplete() && !is_making)
            .then(|| widgets::note_with(widgets::note(t("moveIncomplete")), Some(again(cx))));
        let notes = self.notes();
        let notes = (!notes.is_empty()).then(|| {
            v_flex()
                .gap_2()
                .debug_selector(|| "move-notes".into())
                .children(notes)
        });
        v_flex()
            .gap_3()
            .children(incomplete)
            .when(found.lacks() && !is_making, |this| {
                this.child(self.render_without_file(cx))
            })
            .children(notes)
            .child(
                div()
                    .debug_selector(|| "move-found".into())
                    .font_weight(FontWeight::BOLD)
                    .child(found.summary()),
            )
    }

    fn render_row(&self, row: usize, cx: &App) -> AnyElement {
        match &self.found {
            Loadable::Ready(found) => found.render_row(row, cx),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => div().into_any_element(),
        }
    }

    fn render_top(&self, cx: &mut Context<Self>) -> Div {
        let hint = t_with("moveHint", &[("name", &self.pack.name)]);
        let is_making = self.making.is_some();
        let wrong_name = self.typed_name(cx).err().filter(|_| !is_making);
        let found = self.render_found(cx);
        v_flex()
            .w_full()
            .gap_3()
            .when(self.target.is_none(), |this| this.child(muted(hint)))
            .child(form::version_and_loader(
                &self.version,
                &self.loader,
                is_making,
            ))
            .when(self.target.is_some(), |this| {
                let label = t("moveCopyName");
                let name = text_input("pack-name", label.clone(), &self.name);
                this.child(field(label, name).children(wrong_name.map(widgets::note)))
            })
            .child(found)
    }

    /// What becomes of what has no file.
    fn render_without_file(&self, cx: &mut Context<Self>) -> Div {
        let choice = |id: &'static str, label, choice| {
            let label = t(label);
            let press = || {
                cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| {
                    this.without_file = choice;
                    cx.notify();
                })
            };
            h_flex()
                .id(id)
                .debug_selector(move || id.into())
                .gap_3()
                .cursor_pointer()
                .on_click(press())
                // Of its own for the keyboard, which is on it.
                .child(
                    widgets::radio("choice", self.without_file == choice, label.clone())
                        .on_click(press()),
                )
                .child(div().min_w_0().child(label))
        };
        let choices = h_flex()
            .flex_wrap()
            .gap_x_6()
            .gap_y_2()
            .child(choice("move-off", "moveTurnOff", WithoutFile::Off))
            .child(choice(
                "move-leave-out",
                "moveLeaveOut",
                WithoutFile::LeftOut,
            ));
        field(t("moveWithoutFile"), choices)
    }
}

impl Render for MoveForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = self.progress.filter(|_| self.making.is_some());
        let bar = bar.map(|percent| widgets::progress_bar("move-progress", percent.into()));
        let mut room = dialog::room(window);
        if bar.is_some() {
            room -= rems(2.).to_pixels(window.rem_size());
        }
        let rows = match &self.found {
            Loadable::Ready(found) => found.len(),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => 0,
        };
        let body = if rows > LAID_OUT {
            self.list.show(&mut self.listed, (0..=rows).collect());
            let rows = list(
                self.list.state.clone(),
                cx.processor(|this, row: usize, _, cx| match row.checked_sub(1) {
                    None => this.render_top(cx).into_any_element(),
                    Some(row) => this.render_row(row, cx),
                }),
            );
            dialog::scrolling_list(&self.list.state, room, rows)
                .child(self.list.probe(cx.entity_id()))
        } else {
            let top = self.render_top(cx).into_any_element();
            let rows = (0..rows).map(|row| self.render_row(row, cx));
            let parts: Vec<_> = std::iter::once(top).chain(rows).collect();
            dialog::scrolling("move-form", &self.scroll, room, parts)
        };
        v_flex()
            .debug_selector(|| "move-form".into())
            .gap_4()
            .child(body)
            .children(bar)
    }
}
