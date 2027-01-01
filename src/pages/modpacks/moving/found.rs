//! What there is of a modpack for its target, as a list of groups: what needs a
//! decision first, and what is ready last.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, div, prelude::FluentBuilder as _, rems,
};
use gpui_component::h_flex;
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

/// How high every row is, in rems, a heading too.
pub const ROW: f32 = 2.75;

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
    /// Whether the modpack only lists it.
    pub is_absent: bool,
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
                name,
                version,
                release_type,
            } => {
                release = *release_type;
                let site = mod_ui::source_label(&(*provider).into());
                match *name == planned.name {
                    true => format!("{site} · {version}").into(),
                    false => t_with(
                        "moveElsewhereAs",
                        &[("site", &site), ("name", name), ("version", version)],
                    ),
                }
            }
            Fate::NotYet => SharedString::default(),
            Fate::Unknown { why } => t(match why {
                Why::Link => "moveLink",
                Why::Upload => "moveUpload",
                Why::File => "moveFile",
                Why::Barred => "moveBarred",
                Why::NoCurseForge => "moveNoCurseForge",
                Why::Nameless => "moveNameless",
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
            is_absent: planned.is_absent,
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
                is_absent: false,
            }
        });
        let lines = plan.mods.iter().map(Line::of).chain(needed).collect();
        Self {
            rows: rows(lines),
            plan,
        }
    }

    pub fn plan(&self) -> &Arc<MovePlan> {
        &self.plan
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// How many of the modpack have a file, in words.
    pub fn summary(&self) -> SharedString {
        let in_pack = self.count(|group| group != Group::Needed);
        let with_file = self.count(|group| group != Group::Needed && group.has_file());
        let (ready, all) = (with_file.to_string(), in_pack.to_string());
        t_with("moveSummary", &[("ready", &ready), ("all", &all)])
    }

    pub fn render_row(&self, row: usize, cx: &App) -> AnyElement {
        self.rows
            .get(row)
            .map_or_else(|| div().into_any_element(), |row| render_row(row, cx))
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
    let state = match (line.is_absent, line.is_off) {
        (true, _) => Some("moveAbsent"),
        (_, true) => Some("moveIsOff"),
        _ => None,
    };
    let state = state.map(|key| widgets::badge(t(key), None, p.control, p.text).flex_none());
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
        .children(state)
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
