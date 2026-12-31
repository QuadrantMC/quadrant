//! One picture as large as the window allows, with the ones beside it a key
//! away.

use gpui::{
    App, AppContext as _, Context, Div, Entity, FocusHandle, InteractiveElement as _, IntoElement,
    KeyDownEvent, ObjectFit, ParentElement as _, Render, SharedString, Styled as _, Subscription,
    Window, div, prelude::FluentBuilder as _, px, rems,
};
use gpui_component::{WindowExt as _, dialog::DialogId, h_flex, v_flex};
use quadrant_core::launcher::screenshots::Screenshot;

use super::{Op, Screenshots};
use crate::{
    assets::MdIcon,
    dialog,
    i18n::t,
    instances, launcher,
    local_images::{Filling, LocalImages, Source},
    ops::InFlight,
    pages::{entry_tabs::dates, pack_ui::muted},
    platform::clipboard,
    theme::{self, Tone},
    widgets::{self, Button, Round},
};

/// How large a picture is made. Few screens show more of it.
const LARGE: u32 = 2560;

/// The width of the dialog at most, in rems.
const WIDTH: f32 = 72.;

/// How far the copy of this picture is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Copy {
    None,
    Running,
    Done,
}

pub struct Viewer {
    page: Entity<Screenshots>,
    /// The picture that is shown.
    file_name: String,
    pictures: Entity<LocalImages>,
    focus: FocusHandle,
    dialog: Option<DialogId>,
    copy: Copy,
    _subscriptions: Vec<Subscription>,
}

impl Viewer {
    pub fn open(page: &Entity<Screenshots>, file_name: String, window: &mut Window, cx: &mut App) {
        let viewer = cx.new(|cx| Self::new(page.clone(), file_name, window, cx));
        let shown = viewer.clone();
        let dialog = window.open_dialog(cx, move |dialog, window, _| {
            dialog::frame(dialog, rems(WIDTH), window)
                .child(shown.clone())
                // Enter presses what has the focus and closes nothing.
                .on_ok(|_, _, _| false)
        });
        let closed = viewer.downgrade();
        let hidden = launcher::on_hidden(window, cx, move |window, cx| {
            let _ = closed.update(cx, |viewer, cx| viewer.close(window, cx));
        });
        viewer.update(cx, |viewer, _| {
            viewer.dialog = Some(dialog);
            viewer._subscriptions.push(hidden);
        });
    }

    fn new(
        page: Entity<Screenshots>,
        file_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let pictures = cx.new(|cx| LocalImages::new(LARGE, 1, cx));
        let subscriptions = vec![
            cx.observe(&pictures, |_, _, cx| cx.notify()),
            // Something else can delete it.
            cx.observe_in(&page, window, |this, _, window, cx| {
                if this.at(cx).is_none() {
                    this.close(window, cx);
                }
            }),
        ];
        Self {
            page,
            file_name,
            pictures,
            focus: cx.focus_handle().tab_stop(true),
            dialog: None,
            copy: Copy::None,
            _subscriptions: subscriptions,
        }
    }

    /// Where the picture is among all of them.
    fn at(&self, cx: &App) -> Option<usize> {
        let mut all = self.page.read(cx).all();
        all.position(|picture| picture.file_name == self.file_name)
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(dialog) = self.dialog.take() {
            // This is in the middle of an update of the window's dialogs.
            window.defer(cx, move |window, cx| window.close_dialog_by_id(dialog, cx));
        }
    }

    /// Shows the picture `by` places further, if there is one.
    fn go(&mut self, by: isize, window: &mut Window, cx: &mut Context<Self>) {
        let to = self.at(cx).and_then(|at| at.checked_add_signed(by));
        let page = self.page.read(cx);
        let Some((to, picture)) = to.and_then(|to| Some((to, page.all().nth(to)?))) else {
            return;
        };
        self.file_name = picture.file_name.clone();
        self.copy = Copy::None;
        if to == 0 || to + 1 == page.all().count() {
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
            "delete" => self.delete(window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Undo is offered under the dialog, so that makes way.
    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let of = self.page.read(cx).id.clone();
        let file_name = self.file_name.clone();
        InFlight::start(Op { of, file_name }, cx);
        self.close(window, cx);
    }

    fn copy(&mut self, picture: &Screenshot, cx: &mut Context<Self>) {
        self.copy = Copy::Running;
        let copied = clipboard::copy_picture(picture.path.clone(), cx);
        let file_name = picture.file_name.clone();
        cx.spawn(async move |this, cx| {
            let copied = copied.await;
            let _ = this.update(cx, |this, cx| {
                if this.file_name == file_name {
                    this.copy = match copied {
                        Ok(()) => Copy::Done,
                        Err(_) => Copy::None,
                    };
                    cx.notify();
                }
            });
            if let Err(error) = copied {
                cx.update(|cx| instances::fail(error, cx));
            }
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
        at: usize,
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
        let width =
            (rems(WIDTH) * rem).min(view.width - rems(2.) * rem) - rems(2. * dialog::PADDING) * rem;
        let height = (width * (9. / 16.)).min(view.height - rems(8.5) * rem);
        let side = |button: Button| h_flex().absolute().top_0().bottom_0().child(button);
        div()
            .relative()
            .w_full()
            .h(height.max(px(80.)))
            .child(filling("small", small))
            .child(filling("large", large))
            .when(at > 0, |this| {
                this.child(side(self.beside(-1, cx)).left_2())
            })
            .when(at + 1 < count, |this| {
                this.child(side(self.beside(1, cx)).right_2())
            })
    }

    fn render_bar(&self, picture: &Screenshot, cx: &mut Context<Self>) -> Div {
        let day = dates::day(dates::day_of(picture.taken));
        let mut facts = format!("{day}, {}", dates::time(picture.taken));
        if let Some((width, height)) = picture.dimensions {
            facts.push_str(&format!(" · {width} × {height}"));
        }
        let copy = {
            let picture = picture.clone();
            let (icon, label) = match self.copy {
                Copy::Done => (MdIcon::Check, t("copied")),
                _ => (MdIcon::ContentCopy, t("copyPicture")),
            };
            widgets::wide_button("copy-picture", Tone::Control, label, icon, cx)
                .debug_selector(|| "copy-picture".into())
                .loading(self.copy == Copy::Running)
                .on_click(cx.listener(move |this, _, _, cx| this.copy(&picture, cx)))
        };
        let round = |name: &'static str, icon: MdIcon, label: SharedString, cx: &App| {
            widgets::round_button(name, Tone::Control, icon, Round::Toolbar, cx)
                .debug_selector(move || name.into())
                .accessibility_label(label.clone())
                .tooltip(label)
        };
        let path = picture.path.clone();
        let show = round("show-picture", MdIcon::Folder, t("showInFolder"), cx)
            .on_click(move |_, _, cx| cx.reveal_path(&path));
        let delete = round("delete-picture", MdIcon::Delete, t("delete"), cx)
            .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx)));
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
        let at = self.at(cx);
        let page = self.page.read(cx);
        let count = page.all().count();
        let picture = at.and_then(|at| Some((at, page.all().nth(at)?.clone())));
        v_flex()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::pressed))
            .gap_4()
            .when_some(picture, |this, (at, picture)| {
                this.child(self.render_picture(&picture, at, count, window, cx))
                    .child(self.render_bar(&picture, cx))
            })
    }
}
