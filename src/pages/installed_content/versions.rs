//! The dialog that puts another version of a pack in its place.

use gpui::{
    AnyElement, App, AppContext as _, Context, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, StatefulInteractiveElement as _, Styled as _, Window,
    div, prelude::FluentBuilder as _, rems,
};
use gpui_component::{WindowExt as _, h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    loose::{LooseFile, LooseProject},
    providers::{FileQuery, ProjectFile},
};

use super::{
    model::{SectionRef, format_date, format_size},
    op::Op,
};
use crate::{
    assets::MdIcon,
    backend::Backend,
    dialog::{Ask, Ready},
    i18n::{describe, t, t_with},
    loadable::Loadable,
    ops::InFlight,
    pages::{mod_ui::release_badge, pack_ui::muted},
    snackbar::{self, SnackbarKind},
    theme::{self, Colors, Tone},
    widgets,
};

/// Lists the versions of the project that `installed` is from, those for
/// `minecraft` first, and installs the one that is picked.
pub fn open(
    section: SectionRef,
    installed: LooseFile,
    minecraft: Option<String>,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(project) = installed.project.clone() else {
        return;
    };
    let title = t_with("packVersionTitle", &[("name", &project.name)]);
    let view = cx.new(|cx| Versions::new(project, installed.file_id.clone(), minecraft, cx));
    let (read, pressed) = (view.clone(), view.clone());
    let location = section.location.clone();
    Ask::new(title, t("packChange")).open_form(
        move |_, _| view.clone(),
        move |cx| {
            let held = InFlight::<Op>::is_any(cx, |op| op.changes().contains(&location));
            match read.read(cx).picked {
                Some(_) if !held => Ready::Yes,
                _ => Ready::No,
            }
        },
        move |id, window, cx| {
            let Some(picked) = pressed.read(cx).picked().cloned() else {
                return;
            };
            let file = installed.changed_to(picked);
            if InFlight::start(Op::Update(vec![(section.clone(), file)]), cx) {
                window.close_dialog_by_id(id, cx);
            }
        },
        window,
        cx,
    );
}

struct Versions {
    project: LooseProject,
    installed: Option<String>,
    minecraft: Option<String>,
    /// Whether those for other versions of Minecraft are listed too.
    all: bool,
    list: Loadable<Vec<ProjectFile>>,
    /// Where the files after these are, when there may be any.
    next: Option<u32>,
    is_loading_more: bool,
    picked: Option<usize>,
    /// Counts the lists asked for, so only the newest one's answer shows.
    asked: usize,
    scroll: ScrollHandle,
}

impl Versions {
    fn new(
        project: LooseProject,
        installed: Option<String>,
        minecraft: Option<String>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            project,
            installed,
            all: minecraft.is_none(),
            minecraft,
            list: Loadable::Loading,
            next: None,
            is_loading_more: false,
            picked: None,
            asked: 0,
            scroll: ScrollHandle::new(),
        };
        view.ask(0, cx);
        view
    }

    fn picked(&self) -> Option<&ProjectFile> {
        match &self.list {
            Loadable::Ready(files) => files.get(self.picked?),
            _ => None,
        }
    }

    fn ask(&mut self, offset: u32, cx: &mut Context<Self>) {
        self.asked += 1;
        let asked = self.asked;
        let query = FileQuery {
            minecraft: self.minecraft.clone().filter(|_| !self.all),
            loader: None,
            offset,
        };
        let (source, id) = (self.project.source.clone(), self.project.id.clone());
        let task = Backend::global(cx).run(cx, move |_| async move {
            source.provider()?.files(&id, query).await
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                if this.asked != asked {
                    return;
                }
                this.is_loading_more = false;
                match (result, &mut this.list) {
                    (Ok(page), list) => {
                        match list {
                            Loadable::Ready(list) => list.extend(page.files),
                            _ => *list = Loadable::Ready(page.files),
                        }
                        this.next = page.next;
                    }
                    // What is listed already stays, to ask for the rest again.
                    (Err(error), Loadable::Ready(_)) => {
                        snackbar::show(cx, SnackbarKind::Error, describe(error));
                    }
                    (Err(error), list) => *list = Loadable::Failed(describe(error)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        self.all = !self.all;
        self.list = Loadable::Loading;
        (self.picked, self.next) = (None, None);
        self.ask(0, cx);
    }

    fn render_file(&self, index: usize, file: &ProjectFile, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette();
        let is_picked = self.picked == Some(index);
        let is_installed = self.installed.as_ref() == Some(&file.id);
        let facts = [
            format_date(file.published.timestamp_millis()),
            Some(format_size(file.size)),
            made_for(&file.minecraft_versions),
        ];
        let facts: Vec<_> = facts.into_iter().flatten().collect();
        let badge = is_installed
            .then(|| widgets::badge(t("installed"), None, p.control, p.text_soft).flex_none());
        let row = h_flex()
            .id(("version", index))
            .debug_selector(|| format!("version-{}", file.id))
            .w_full()
            .flex_none()
            .px_4()
            .py_2()
            .gap_3()
            .rounded(theme::radius_tile())
            .border_2()
            .border_color(if is_picked {
                p.primary.into()
            } else {
                gpui::transparent_black()
            })
            .map(theme::card);
        let can_be_picked = file.distributable && !is_installed;
        let row = widgets::glow(row, Colors::new(p.card, p.card_hover, p.text))
            .still(!can_be_picked)
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_2()
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_weight(FontWeight::BOLD)
                                    .child(file.version.clone()),
                            )
                            .children(release_badge(file.release_type).map(|it| it.flex_none()))
                            .children(badge),
                    )
                    .child(muted(facts.join(" · ")).truncate())
                    .when(!file.distributable, |this| {
                        this.child(muted(t("thirdPartyDownloadDisabled")))
                    }),
            );
        if !can_be_picked {
            return row.opacity(0.6).into_any_element();
        }
        row.cursor_pointer()
            .tab_index(0)
            .focus_visible(|this| this.bg(p.card_hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.picked = (!is_picked).then_some(index);
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_list(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let progress = || {
            h_flex()
                .p_8()
                .justify_center()
                .child(widgets::circular_progress("versions-progress"))
                .into_any_element()
        };
        let files = match &self.list {
            Loadable::Idle | Loadable::Loading => return vec![progress()],
            Loadable::Failed(error) => return vec![muted(error.clone()).into_any_element()],
            Loadable::Ready(files) if files.is_empty() && self.next.is_none() => {
                return vec![muted(t("noVersion")).into_any_element()];
            }
            Loadable::Ready(files) => files,
        };
        let more = self.next.map(|offset| {
            let button = widgets::small_pill_button(
                "more-versions",
                Tone::Control,
                t("moreFiles"),
                Some(MdIcon::ExpandMore),
                cx,
            )
            .loading(self.is_loading_more)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.is_loading_more = true;
                this.ask(offset, cx);
            }));
            let row = h_flex().flex_none().justify_center().child(button);
            row.into_any_element()
        });
        let files = files.iter().enumerate();
        let rows = files.map(|(index, file)| self.render_file(index, file, cx));
        let mut rows: Vec<_> = rows.collect();
        rows.extend(more);
        rows
    }
}

/// The oldest and the newest of the `versions` of Minecraft, which the websites
/// list in no order. Snapshots are left out.
fn made_for(versions: &[String]) -> Option<String> {
    let numbers = |version: &String| {
        let parts = version.split('.').map(str::parse::<u32>);
        parts.collect::<Result<Vec<_>, _>>().ok()
    };
    let mut releases: Vec<_> = versions.iter().filter(|it| numbers(it).is_some()).collect();
    releases.sort_by_key(|version| numbers(version));
    match &releases[..] {
        [oldest, .., newest] if oldest != newest => Some(format!("{oldest} – {newest}")),
        [only, ..] => Some(only.to_string()),
        [] => None,
    }
}

impl Render for Versions {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let every = self.minecraft.is_some().then(|| {
            let label = t("packVersionsAll");
            widgets::tick_row("all-versions", label.clone(), self.all.into())
                .debug_selector(|| "all-versions".into())
                .child(label)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx)))
        });
        // What the dialog has around it, and the window's edges.
        let rem = window.rem_size();
        let room = window.viewport_size().height - rems(20.) * rem;
        let rows = v_flex()
            .id("versions")
            // The same before and after the answer.
            .h(room.clamp(rems(6.) * rem, rems(22.) * rem))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .gap_2()
            .pr_3()
            .children(self.render_list(cx));
        // The tick lines up with the title.
        let every = every.map(|every| div().mx(rems(-0.5)).child(every));
        v_flex().gap_3().children(every).child(
            div()
                .relative()
                .child(rows)
                .vertical_scrollbar(&self.scroll),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::made_for;

    #[test]
    fn the_versions_of_minecraft_are_a_range_whatever_their_order() {
        let of = |versions: &[&str]| {
            let versions: Vec<_> = versions.iter().map(ToString::to_string).collect();
            made_for(&versions)
        };
        assert_eq!(
            of(&["1.20", "1.21.9", "24w14a", "1.7.10"]).as_deref(),
            Some("1.7.10 – 1.21.9")
        );
        assert_eq!(of(&["1.21.1"]).as_deref(), Some("1.21.1"));
        assert_eq!(of(&["24w14a"]), None);
    }
}
