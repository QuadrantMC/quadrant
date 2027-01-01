//! What there is of a modpack for its target, as a list of groups: what needs a
//! decision first, and what is ready last.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, Styled as _, UniformListScrollHandle, Window,
    div, prelude::FluentBuilder as _, px, rems, uniform_list,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    install::moving::{Fate, MovePlan, PlannedMove, Why},
    providers::ReleaseType,
};

use crate::{
    i18n::{t, t_with},
    pages::{mod_ui, pack_ui::muted},
    prefs::Prefs,
    theme, widgets,
};

/// How high every row is, in rems, a heading too: the list draws only those in
/// sight, and for that all are the same.
const ROW: f32 = 2.75;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    NotYet,
    Unknown,
    Prerelease,
    Elsewhere,
    Needed,
    Ready,
}

impl Group {
    const ALL: [Self; 6] = [
        Self::NotYet,
        Self::Unknown,
        Self::Prerelease,
        Self::Elsewhere,
        Self::Needed,
        Self::Ready,
    ];

    fn of(fate: &Fate) -> Self {
        match fate {
            Fate::Ready { .. } => Self::Ready,
            Fate::Prerelease { .. } => Self::Prerelease,
            Fate::Elsewhere { .. } => Self::Elsewhere,
            Fate::NotYet => Self::NotYet,
            Fate::Unknown { .. } => Self::Unknown,
        }
    }

    fn title(self) -> SharedString {
        t(match self {
            Self::NotYet => "moveNotYet",
            Self::Unknown => "moveUnknown",
            Self::Prerelease => "movePrerelease",
            Self::Elsewhere => "moveElsewhere",
            Self::Needed => "moveNeeded",
            Self::Ready => "moveReady",
        })
    }

    fn has_file(self) -> bool {
        !matches!(self, Self::NotYet | Self::Unknown)
    }
}

/// Something in the modpack, or that comes along.
#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub group: Group,
    pub name: String,
    pub icon_url: String,
    /// The version of its file, or why nobody can tell.
    pub says: SharedString,
    pub release_type: ReleaseType,
    pub is_off: bool,
}

impl Line {
    fn of(planned: &PlannedMove) -> Self {
        let mut release = ReleaseType::Release;
        let says = match &planned.fate {
            Fate::Ready { version } => version.clone().into(),
            Fate::Prerelease {
                version,
                release_type,
            } => {
                release = *release_type;
                version.clone().into()
            }
            Fate::Elsewhere {
                provider,
                version,
                release_type,
            } => {
                release = *release_type;
                let site = mod_ui::source_label(&(*provider).into());
                format!("{site} · {version}").into()
            }
            Fate::NotYet => SharedString::default(),
            Fate::Unknown { why } => t(match why {
                Why::Link => "moveLink",
                Why::Upload => "moveUpload",
                Why::File => "moveFile",
                Why::Barred => "moveBarred",
                Why::Failed => "moveFailed",
            }),
        };
        Self {
            group: Group::of(&planned.fate),
            name: planned.name.clone(),
            icon_url: planned.icon_url.clone(),
            says,
            release_type: release,
            is_off: planned.is_off,
        }
    }
}

enum Row {
    Heading(Group, usize),
    Line(Line),
}

pub struct Found {
    plan: Arc<MovePlan>,
    rows: Vec<Row>,
    room: Pixels,
    scroll: UniformListScrollHandle,
}

impl Found {
    pub fn new(plan: Arc<MovePlan>) -> Self {
        let needed = plan.needed.iter().map(|file| {
            let listed = file.listed.as_ref();
            Line {
                group: Group::Needed,
                name: file.details.name.clone(),
                icon_url: file.details.mod_icon_url.clone(),
                says: t_with("moveNeededBy", &[("names", &file.needed_by.join(", "))]),
                release_type: listed.map_or(ReleaseType::Release, |it| it.release_type),
                is_off: false,
            }
        });
        let lines = plan.mods.iter().map(Line::of).chain(needed).collect();
        Self {
            rows: rows(lines),
            plan,
            room: px(0.),
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn plan(&self) -> &Arc<MovePlan> {
        &self.plan
    }

    /// How high it may be, though it always is a few rows.
    pub fn set_room(&mut self, room: Pixels) {
        self.room = room;
    }

    fn count(&self, matches: impl Fn(Group) -> bool) -> usize {
        let counts = self.rows.iter().filter_map(|row| match row {
            Row::Heading(group, count) if matches(*group) => Some(*count),
            _ => None,
        });
        counts.sum()
    }

    /// Whether something has no file.
    pub fn lacks(&self) -> bool {
        self.count(|group| !group.has_file()) > 0
    }

    /// Shows `lines` in place of what the plan says.
    #[cfg(feature = "screenshot")]
    pub fn preview(&mut self, lines: Vec<Line>) {
        self.rows = rows(lines);
    }
}

/// `lines` under the headings of their groups.
fn rows(lines: Vec<Line>) -> Vec<Row> {
    let groups = Group::ALL.into_iter().map(|group| {
        let of_group = lines.iter().filter(move |line| line.group == group);
        (group, of_group.cloned().map(Row::Line).collect::<Vec<_>>())
    });
    groups
        .filter(|(_, lines)| !lines.is_empty())
        .flat_map(|(group, lines)| std::iter::once(Row::Heading(group, lines.len())).chain(lines))
        .collect()
}

fn render_row(row: &Row, cx: &App) -> AnyElement {
    let line = match row {
        Row::Heading(group, count) => return heading(*group, *count).into_any_element(),
        Row::Line(line) => line,
    };
    let p = theme::palette();
    let round = Prefs::global(cx).clip_icons;
    let selector = format!("move-{}", line.name);
    let off = line
        .is_off
        .then(|| widgets::badge(t("moveIsOff"), None, p.control, p.text).flex_none());
    let icon = mod_ui::mod_icon(&line.icon_url, &line.name, rems(1.75), round);
    h_flex()
        .w_full()
        .h(rems(ROW))
        .min_w_0()
        .gap_3()
        .debug_selector(move || selector)
        .child(div().text_sm().child(icon))
        .child(
            div()
                .flex_1()
                .flex_basis(rems(8.))
                .min_w_0()
                .truncate()
                .font_weight(FontWeight::BOLD)
                .child(line.name.clone()),
        )
        .when(!line.says.is_empty(), |this| {
            let says = muted(line.says.clone()).text_xs();
            this.child(says.min_w_0().max_w(rems(14.)).truncate())
        })
        .children(mod_ui::release_badge(line.release_type).map(|badge| badge.flex_none()))
        .children(off)
        .into_any_element()
}

fn heading(group: Group, count: usize) -> Div {
    h_flex()
        .h(rems(ROW))
        .pb_1()
        .items_end()
        .gap_2()
        .child(
            div()
                .font_weight(FontWeight::EXTRA_BOLD)
                .child(group.title()),
        )
        .child(muted(count.to_string()).debug_selector(move || format!("move-{group:?}")))
}

impl Render for Found {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rem = window.rem_size();
        let height = (rems(ROW * self.rows.len() as f32) * rem)
            .min(self.room.max(rems(3.5 * ROW) * rem))
            .min(rems(24.) * rem);
        let in_pack = self.count(|group| group != Group::Needed);
        let with_file = self.count(|group| group != Group::Needed && group.has_file());
        let says = t_with(
            "moveSummary",
            &[
                ("ready", &with_file.to_string()),
                ("all", &in_pack.to_string()),
            ],
        );
        let list = uniform_list(
            "move-found",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| render_row(&this.rows[index], cx))
                    .collect()
            }),
        );
        v_flex()
            .debug_selector(|| "move-found".into())
            .child(div().font_weight(FontWeight::BOLD).child(says))
            .child(
                div()
                    .relative()
                    .h(height)
                    .child(list.size_full().pr_3().track_scroll(&self.scroll))
                    .vertical_scrollbar(&self.scroll),
            )
    }
}
