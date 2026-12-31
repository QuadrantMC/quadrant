//! The pictures that were taken in a game, by day with the newest first. One is
//! opened large, and there copied, shown in its folder or deleted.

use std::ops::Range;

use gpui::{
    AnyElement, AnyView, AppContext as _, Context, Div, Entity, InteractiveElement as _,
    IntoElement, ObjectFit, ParentElement as _, Pixels, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, accesskit::Role, div, list,
    prelude::FluentBuilder as _, px, relative,
};
use gpui_component::{Icon, h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    events::{HostEvent, InstanceChange},
    launcher::screenshots::{FOLDER, Screenshot, ScreenshotDay},
};

use super::{dates, ui};
use crate::{
    assets::MdIcon,
    backend::Backend,
    events::HostEvents,
    i18n::{t, t_with},
    launcher,
    loadable::{Loadable, Reload},
    local_images::{Filling, LocalImages, Source},
    motion::{Coming, PART},
    ops::{Ended, InFlight},
    pages::{
        mod_grid::{HintedList, WidthProbe, auto_fill_columns},
        pack_ui::muted,
        recently_deleted,
    },
    theme::{self, Tone},
    widgets,
};
use op::Op;
use viewer::Viewer;

mod op;
#[cfg(feature = "screenshot")]
mod preview;
#[cfg(test)]
mod tests;
mod viewer;

/// The narrowest a picture is, at 100% UI scale.
const TILE_MIN: Pixels = px(168.);
const GAP: Pixels = px(12.);
/// The margins and the padding of the card around them, on both sides.
const AROUND: Pixels = px(64.);
/// About one row, for the scrollbar until rows are measured.
const ROW_HINT: Pixels = px(150.);
/// How large the host makes the small ones.
const THUMBNAIL: u32 = 480;
/// How many pictures stay that aren't on screen, half a MB each.
const PICTURES: usize = 120;

fn columns(width: Pixels) -> usize {
    auto_fill_columns(width - AROUND, TILE_MIN, GAP).clamp(2, 6)
}

/// An item of the list.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Row {
    /// The head of the page.
    Top,
    /// Stands for all of it while it is read, or when that failed.
    Status,
    Nothing,
    Day(usize),
    /// Some pictures of a day.
    Pictures {
        day: usize,
        of_day: Range<usize>,
    },
}

pub struct Screenshots {
    /// The instance's.
    id: String,
    days: Loadable<Vec<ScreenshotDay>>,
    reading: Reload,
    pictures: Entity<LocalImages>,
    list: HintedList,
    width: WidthProbe,
    columns: usize,
    rows: Vec<Row>,
    top: Option<AnyView>,
    coming: Coming<()>,
}

impl Screenshots {
    pub fn new(id: String, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let ops = InFlight::<Op>::follow(cx);
        cx.subscribe(&ops, |this, _, _: &Ended<Op>, cx| this.revalidate(cx))
            .detach();
        let undone = InFlight::<recently_deleted::Op>::global(cx);
        cx.subscribe(&undone, |this, _, _: &Ended<recently_deleted::Op>, cx| {
            this.revalidate(cx)
        })
        .detach();
        let events = HostEvents::global(cx);
        cx.subscribe(&events, |this: &mut Self, _, event: &HostEvent, cx| {
            if let HostEvent::Instance(event) = event
                && event.instance == this.id
                && matches!(event.change, InstanceChange::Ended(_))
            {
                this.revalidate(cx);
            }
        })
        .detach();
        launcher::observe(cx, Self::revalidate);
        let pictures = cx.new(|cx| LocalImages::new(THUMBNAIL, PICTURES, cx));
        cx.observe(&pictures, |_, _, cx| cx.notify()).detach();
        let mut this = Self {
            id,
            days: Loadable::Idle,
            reading: Reload::default(),
            pictures,
            list: HintedList::new(ROW_HINT),
            width: WidthProbe::default(),
            columns: 0,
            rows: Vec::new(),
            top: None,
            coming: Coming::default(),
        };
        this.read(cx);
        this
    }

    /// Has `top`, the head of the page, scroll away over the list.
    pub fn below(mut self, top: AnyView) -> Self {
        self.top = Some(top);
        self
    }

    /// The list, for the page to have its head where the tab before had it.
    pub fn list(&mut self) -> &mut HintedList {
        &mut self.list
    }

    /// Has all but the head come in, as another tab was shown until now.
    pub fn come_in(&mut self) {
        self.coming.come((), PART);
    }

    /// Reads them again, as whenever the tab is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        if self.reading.ask() {
            self.read(cx);
        }
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        if !launcher::is_shown(cx) {
            return;
        }
        self.days.reload();
        let id = self.id.clone();
        let task =
            Backend::global(cx).run(
                cx,
                |host| async move { host.launcher().screenshots(&id).await },
            );
        self.reading.start(cx.spawn(async move |this, cx| {
            let days = task.await;
            let _ = this.update(cx, |this, cx| {
                if !matches!(this.days, Loadable::Ready(_)) {
                    this.coming.come((), PART);
                }
                this.days = Loadable::from_result(days);
                if this.reading.landed() {
                    this.read(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    /// All of them in the order they are shown in.
    fn all(&self) -> impl Iterator<Item = &Screenshot> {
        let days = match &self.days {
            Loadable::Ready(days) => &days[..],
            _ => &[],
        };
        days.iter().flat_map(|day| &day.screenshots)
    }

    /// The small picture of one.
    fn thumbnail(&self, picture: &Screenshot) -> Source {
        Source::Thumbnail {
            instance: self.id.clone(),
            file_name: picture.file_name.clone(),
        }
    }

    fn rows(&self) -> Vec<Row> {
        let days = match &self.days {
            Loadable::Ready(days) if days.is_empty() => return vec![Row::Nothing],
            Loadable::Ready(days) => days,
            _ => return vec![Row::Status],
        };
        let mut rows = Vec::new();
        for (day, of) in days.iter().enumerate() {
            rows.push(Row::Day(day));
            let count = of.screenshots.len();
            rows.extend((0..count).step_by(self.columns).map(|first| Row::Pictures {
                day,
                of_day: first..(first + self.columns).min(count),
            }));
        }
        rows
    }

    fn folder_button(&self, cx: &mut Context<Self>) -> widgets::Button {
        let id = self.id.clone();
        widgets::wide_button(
            "screenshots-folder",
            Tone::Control,
            t("openGameFolder"),
            MdIcon::Folder,
            cx,
        )
        .debug_selector(|| "screenshots-folder".into())
        .on_click(move |_, _, cx| {
            ui::open_folder(id.clone(), |game| Ok(game.join(FOLDER)), cx);
        })
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let first = matches!(self.rows.get(ix.wrapping_sub(1)), None | Some(Row::Top));
        let last = ix + 1 == self.rows.len();
        let content = match (&row, &self.days) {
            (Row::Top, _) => return div().children(self.top.clone()).into_any_element(),
            (Row::Nothing, _) => {
                let head = ui::head(t("tabScreenshots"), [self.folder_button(cx)]);
                div()
                    .w_full()
                    .child(head)
                    .child(ui::nothing(t("noScreenshots")))
            }
            (Row::Day(day), Loadable::Ready(days)) => {
                let open = first.then(|| self.folder_button(cx));
                ui::head(dates::day(days[*day].day), open).when(!first, |this| this.mt_2())
            }
            (Row::Pictures { day, of_day }, Loadable::Ready(days)) => {
                let shown = &days[*day].screenshots[of_day.clone()];
                let empty = self.columns - shown.len();
                h_flex()
                    .w_full()
                    .items_start()
                    .gap(GAP)
                    .pb_2()
                    .children(shown.iter().map(|picture| self.render_tile(picture, cx)))
                    .children((0..empty).map(|_| div().flex_1()))
            }
            (_, Loadable::Failed(error)) => {
                let failed = div().pl_6().pr_8().child(widgets::failed_state(error));
                return self.coming.place(failed, |_| true).into_any_element();
            }
            _ => {
                return h_flex()
                    .p_8()
                    .justify_center()
                    .child(widgets::circular_progress("progress"))
                    .into_any_element();
            }
        };
        let slice = ui::slice(first, last, content);
        self.coming.place(slice, |_| true).into_any_element()
    }

    fn render_tile(&self, picture: &Screenshot, cx: &mut Context<Self>) -> Div {
        let source = self.thumbnail(picture);
        let image = self
            .pictures
            .update(cx, |pictures, cx| pictures.get(&source, cx));
        let time = dates::time(picture.taken);
        let day = dates::day(dates::day_of(picture.taken));
        let label = t_with("screenshotOf", &[("time", &format!("{day}, {time}"))]);
        let selector = format!("screenshot-{}", picture.file_name);
        let file_name = picture.file_name.clone();
        let tile = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .relative()
            .w_full()
            .aspect_ratio(16. / 9.)
            .rounded(theme::radius_tile())
            .cursor_pointer()
            .role(Role::Button)
            .aria_label(label)
            .tab_index(0)
            .on_click(cx.listener(move |_, _, window, cx| {
                Viewer::open(&cx.entity(), file_name.clone(), window, cx);
            }));
        let placeholder = h_flex()
            .size_full()
            .justify_center()
            .text_color(theme::palette().text_muted)
            .child(Icon::new(MdIcon::Image).size_6());
        let tile = widgets::glow(tile, Tone::Control)
            .child(placeholder)
            .child(Filling {
                id: format!("picture-{}", picture.file_name).into(),
                image,
                corners: theme::radius_tile().into(),
                fit: ObjectFit::Cover,
            });
        v_flex()
            .flex_1()
            .flex_basis(relative(0.))
            .min_w_0()
            .gap_1()
            .child(tile)
            .child(muted(SharedString::from(time)).px_1())
    }
}

impl Render for Screenshots {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.coming.frame(window, cx);
        self.pictures
            .update(cx, |pictures, cx| pictures.next_drawing(cx));
        self.columns = columns(self.width.width());
        let top = self.top.as_ref().map(|_| Row::Top);
        let rows = top.into_iter().chain(self.rows()).collect();
        self.list.show(&mut self.rows, rows);
        div()
            .size_full()
            .relative()
            .child(self.width.element(cx.entity_id(), columns))
            .child(
                list(
                    self.list.state.clone(),
                    cx.processor(|this, ix, _, cx| this.render_row(ix, cx)),
                )
                .size_full(),
            )
            .child(self.list.probe(cx.entity_id()))
            .vertical_scrollbar(&self.list.state)
    }
}
