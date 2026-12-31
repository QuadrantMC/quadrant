//! One picture as large as the window allows, with the ones beside it a key
//! away.

use gpui::{
    AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ObjectFit, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{WindowExt as _, dialog::DialogId, h_flex, v_flex};
use quadrant_core::launcher::screenshots::Screenshot;

use super::{Op, Screenshots};
use crate::{
    assets::MdIcon,
    i18n::t,
    instances,
    local_images::{Filling, LocalImages, Source},
    ops::{Ended, InFlight},
    pages::{
        entry_tabs::{dates, ui},
        pack_ui::muted,
    },
    platform::clipboard,
    snackbar::{self, SnackbarKind},
    theme::{self, Tone},
    widgets::{self, Button, Round},
};

/// How large a picture is made. Few screens show more of it.
const LARGE: u32 = 2560;

/// The width of the dialog at most, in rems.
const WIDTH: f32 = 72.;

pub struct Viewer {
    page: Entity<Screenshots>,
    /// The picture that is shown.
    file_name: String,
    /// Where it is among all of them, for when it is gone.
    at: usize,
    pictures: Entity<LocalImages>,
    focus: FocusHandle,
    dialog: Option<DialogId>,
    copies: bool,
    _subscriptions: [Subscription; 3],
}

impl Viewer {
    pub fn open(
        page: &Entity<Screenshots>,
        file_name: String,
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        let viewer = cx.new(|cx| Self::new(page.clone(), file_name, window, cx));
        let shown = viewer.clone();
        let dialog = ui::show_dialog(None, rems(WIDTH), move |_, _| shown.clone(), window, cx);
        viewer.update(cx, |viewer, _| viewer.dialog = Some(dialog));
    }

    fn new(
        page: Entity<Screenshots>,
        file_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pictures = cx.new(|cx| LocalImages::new(LARGE, 1, cx));
        let ops = InFlight::<Op>::global(cx);
        let subscriptions = [
            cx.observe(&pictures, |_, _, cx| cx.notify()),
            cx.observe_in(&page, window, Self::page_changed),
            cx.subscribe(&ops, |_, _, _: &Ended<Op>, cx| cx.notify()),
        ];
        let at = page.read(cx).all();
        let at = at.take_while(|picture| picture.file_name != file_name);
        Self {
            at: at.count(),
            page,
            file_name,
            pictures,
            focus: cx.focus_handle().tab_stop(true),
            dialog: None,
            copies: false,
            _subscriptions: subscriptions,
        }
    }

    /// Goes to the next picture where this one was deleted, or closes after the
    /// last one.
    fn page_changed(
        &mut self,
        page: Entity<Screenshots>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = page.read(cx);
        let all: Vec<_> = page.all().map(|picture| &picture.file_name).collect();
        if let Some(at) = all.iter().position(|name| **name == self.file_name) {
            self.at = at;
        } else if let Some(name) = all.get(self.at.min(all.len().saturating_sub(1))) {
            self.file_name = (*name).clone();
            self.at = self.at.min(all.len() - 1);
        } else {
            self.close(window, cx);
        }
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog.take() {
            // This is in the middle of an update of the window's dialogs.
            window.defer(cx, move |window, cx| window.close_dialog_by_id(dialog, cx));
        }
    }

    /// Shows the picture `by` places further, if there is one.
    fn go(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let page = self.page.read(cx);
        let Some(to) = self.at.checked_add_signed(by) else {
            return;
        };
        let Some(name) = page.all().nth(to).map(|picture| picture.file_name.clone()) else {
            return;
        };
        let is_end = to == 0 || to + 1 == page.all().count();
        (self.at, self.file_name) = (to, name);
        if is_end {
            // The button that brought here may be gone.
            self.focus.focus(window, cx);
        }
        cx.notify();
    }

    fn pressed(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        match event.keystroke.key.as_str() {
            "left" => self.go(-1, window, cx),
            "right" => self.go(1, window, cx),
            "delete" => self.delete(cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn op(&self, cx: &gpui::App) -> Op {
        Op {
            of: self.page.read(cx).id.clone(),
            file_name: self.file_name.clone(),
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        InFlight::start(self.op(cx), cx);
        cx.notify();
    }

    fn copy(&mut self, picture: &Screenshot, cx: &mut Context<Self>) {
        self.copies = true;
        let copied = clipboard::copy_picture(picture.path.clone(), cx);
        cx.spawn(async move |this, cx| {
            let copied = copied.await;
            let _ = this.update(cx, |this, cx| {
                this.copies = false;
                cx.notify();
            });
            cx.update(|cx| match copied {
                Ok(()) => snackbar::show(cx, SnackbarKind::Success, t("copied")),
                Err(error) => instances::fail(error, cx),
            });
        })
        .detach();
        cx.notify();
    }

    /// The button that goes `by` places further.
    fn beside(&self, by: isize, cx: &mut Context<Self>) -> Button {
        let (name, icon, label) = match by {
            1 => ("next-picture", MdIcon::ArrowForward, "nextPicture"),
            _ => ("previous-picture", MdIcon::ArrowBack, "previousPicture"),
        };
        widgets::round_button(name, Tone::Scrim, icon, Round::Toolbar, cx)
            .debug_selector(move || name.into())
            .accessibility_label(t(label))
            .on_click(cx.listener(move |this, _, window, cx| this.go(by, window, cx)))
    }

    fn render_picture(
        &self,
        picture: &Screenshot,
        count: usize,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (small, thumbnails) = {
            let page = self.page.read(cx);
            (page.thumbnail(picture), page.pictures.clone())
        };
        let small = thumbnails.update(cx, |pictures, cx| pictures.get(&small, cx));
        let large = Source::File(picture.path.clone());
        let large = self
            .pictures
            .update(cx, |pictures, cx| pictures.get(&large, cx));
        let filling = |which: &str, image| Filling {
            id: format!("{which}-{}", picture.file_name).into(),
            image,
            corners: theme::radius_tile().into(),
            fit: ObjectFit::Contain,
        };
        // As high for all of them, so the buttons stay where they are.
        let (rem, view) = (window.rem_size(), window.viewport_size());
        let width = (rems(WIDTH) * rem).min(view.width - rems(2.) * rem) - rems(3.) * rem;
        let height = (width * (9. / 16.)).min(view.height - rems(12.) * rem);
        let side = |button: Button| h_flex().absolute().top_0().bottom_0().child(button);
        div()
            .relative()
            .w_full()
            .h(height.max(px(80.)))
            .child(filling("small", small))
            .child(filling("large", large))
            .when(self.at > 0, |this| {
                this.child(side(self.beside(-1, cx)).left_2())
            })
            .when(self.at + 1 < count, |this| {
                this.child(side(self.beside(1, cx)).right_2())
            })
    }

    fn render_bar(&self, picture: &Screenshot, cx: &mut Context<Self>) -> Div {
        let day = dates::day(dates::day_of(picture.taken));
        let mut facts = format!("{day}, {}", dates::time(picture.taken));
        if let Some((width, height)) = picture.dimensions {
            facts.push_str(&format!(" · {width} × {height}"));
        }
        let deletes = {
            let op = self.op(cx);
            InFlight::<Op>::is_any(cx, |running| *running == op)
        };
        let copy = {
            let picture = picture.clone();
            widgets::wide_button(
                "copy-picture",
                Tone::Control,
                t("copyPicture"),
                MdIcon::ContentCopy,
                cx,
            )
            .debug_selector(|| "copy-picture".into())
            .loading(self.copies)
            .on_click(cx.listener(move |this, _, _, cx| this.copy(&picture, cx)))
        };
        let round = |name: &'static str, icon: MdIcon, label: SharedString, cx: &gpui::App| {
            widgets::round_button(name, Tone::Control, icon, Round::Toolbar, cx)
                .debug_selector(move || name.into())
                .accessibility_label(label.clone())
                .tooltip(label)
        };
        let path = picture.path.clone();
        let show = round("show-picture", MdIcon::Folder, t("showInFolder"), cx)
            .on_click(move |_, _, cx| cx.reveal_path(&path));
        let delete = round("delete-picture", MdIcon::Delete, t("delete"), cx)
            .loading(deletes)
            .on_click(cx.listener(|this, _, _, cx| this.delete(cx)));
        let close = round("close-picture", MdIcon::Close, t("close"), cx)
            .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)));
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_2()
            .child(
                muted(SharedString::from(facts))
                    .debug_selector(|| "picture-facts".into())
                    .flex_1()
                    .min_w_0(),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_2()
                    .child(copy)
                    .child(show)
                    .child(delete)
                    .child(close),
            )
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.pictures
            .update(cx, |pictures, cx| pictures.next_drawing(cx));
        let page = self.page.read(cx);
        let picture = page.all().nth(self.at).cloned();
        let count = page.all().count();
        v_flex()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::pressed))
            .gap_4()
            .when_some(picture, |this, picture| {
                this.child(self.render_picture(&picture, count, window, cx))
                    .child(self.render_bar(&picture, cx))
            })
    }
}
