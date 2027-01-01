//! What is different between two modpacks, or between a modpack now and what it
//! was before, as a list: what only one of them has, and what both have in
//! another file or not both turned on.
//!
//! A [`PackDiffView`] is one entity for one `PackDiff`. Whoever shows it says
//! what the two sides are called, and may add a button to what only the second
//! one has ([`PackDiffView::with_buttons`]).

use std::rc::Rc;

use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Rems, Render, SharedString, Styled as _, UniformListScrollHandle, Window,
    div, prelude::FluentBuilder as _, rems, uniform_list,
};
use gpui_component::{h_flex, scroll::ScrollableElement as _, v_flex};
use quadrant_core::{
    models::InstalledMod,
    modpacks::diff::{ChangedMod, PackDiff},
    on_off::file_of,
};

use crate::{
    i18n::{t, t_count},
    pages::{content_words, mod_ui, pack_ui::muted},
    prefs::Prefs,
    theme, widgets,
};

/// How high every row is, in rems, a heading too: the list draws only those in
/// sight, and for that all are the same.
const ROW: f32 = 4.;

/// What the lists of what only one side has are called.
pub struct Titles {
    pub added: SharedString,
    pub removed: SharedString,
}

/// What stands at the end of the row of something only the second side has.
pub type Button = Rc<dyn Fn(&InstalledMod, &App) -> AnyElement>;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    Heading(Part),
    Entry(Part, usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Added,
    Changed,
    Removed,
}

pub struct PackDiffView {
    diff: PackDiff,
    titles: Titles,
    button: Option<Button>,
    /// What the dialog has around the list, with the edges of the window.
    around: Rems,
    /// What else there is to say about the two.
    note: Option<SharedString>,
    rows: Vec<Row>,
    scroll: UniformListScrollHandle,
}

impl PackDiffView {
    pub fn new(diff: PackDiff, titles: Titles) -> Self {
        let parts = [
            (Part::Added, diff.added.len()),
            (Part::Changed, diff.changed.len()),
            (Part::Removed, diff.removed.len()),
        ];
        let rows = parts.into_iter().filter(|(_, count)| *count > 0);
        let rows = rows.flat_map(|(part, count)| {
            let entries = (0..count).map(move |index| Row::Entry(part, index));
            std::iter::once(Row::Heading(part)).chain(entries)
        });
        Self {
            rows: rows.collect(),
            diff,
            titles,
            button: None,
            around: rems(19.),
            note: None,
            scroll: UniformListScrollHandle::new(),
        }
    }

    pub fn with_buttons(self, button: Button) -> Self {
        Self {
            button: Some(button),
            ..self
        }
    }

    /// For a dialog that has more around it than a few lines.
    pub fn with_around(self, around: Rems) -> Self {
        Self { around, ..self }
    }

    pub fn with_note(self, note: Option<SharedString>) -> Self {
        Self { note, ..self }
    }

    fn render_row(&self, row: Row, cx: &App) -> AnyElement {
        let row = match row {
            Row::Heading(part) => return self.render_heading(part),
            Row::Entry(Part::Added, index) => {
                let entry = &self.diff.added[index];
                let button = self.button.as_ref().map(|button| button(entry, cx));
                line(entry, [facts(entry)], cx).children(button)
            }
            Row::Entry(Part::Removed, index) => {
                let entry = &self.diff.removed[index];
                line(entry, [facts(entry)], cx)
            }
            Row::Entry(Part::Changed, index) => changed_line(&self.diff.changed[index], cx),
        };
        div().h(rems(ROW)).pb_2().child(row).into_any_element()
    }

    fn render_heading(&self, part: Part) -> AnyElement {
        let (title, count) = match part {
            Part::Added => (self.titles.added.clone(), self.diff.added.len()),
            Part::Changed => (t("diffChanged"), self.diff.changed.len()),
            Part::Removed => (self.titles.removed.clone(), self.diff.removed.len()),
        };
        h_flex()
            .h(rems(ROW))
            .pb_2()
            .gap_2()
            .items_end()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::EXTRA_BOLD)
                    .child(title),
            )
            .child(muted(count.to_string()).flex_none())
            .into_any_element()
    }

    /// What differs in the two packs themselves.
    fn about_packs(&self) -> Option<SharedString> {
        let version = self.diff.version.as_ref().map(|it| {
            let [from, to] = [&it.from, &it.to].map(|version| match version.is_empty() {
                true => "?",
                false => version,
            });
            format!("Minecraft {from} → {to}")
        });
        let loader = self.diff.mod_loader.as_ref();
        let loader = loader.map(|it| format!("{} → {}", it.from, it.to));
        let parts: Vec<_> = version.into_iter().chain(loader).collect();
        (!parts.is_empty()).then(|| parts.join(" · ").into())
    }
}

/// The file an entry installs, and what it is unless it is a mod.
fn facts(entry: &InstalledMod) -> SharedString {
    let kind = content_words::kind_of(entry).map(|kind| content_words::kind_name(kind).to_string());
    let file = file_of(entry).map(|file| file.name);
    let facts: Vec<_> = kind.into_iter().chain(file).collect();
    facts.join(" · ").into()
}

fn changed_line(entry: &ChangedMod, cx: &App) -> Div {
    let p = theme::palette();
    let says = match entry.other_file {
        true => {
            let [from, to] = [&entry.from, &entry.to].map(facts);
            match from == to {
                true => vec![t("diffOtherFile")],
                false => vec![from, format!("→ {to}").into()],
            }
        }
        false => vec![facts(&entry.to)],
    };
    let switched = entry.is_off.as_ref().map(|it| {
        let word = |is_off| t(if is_off { "diffOff" } else { "diffOn" });
        let change = format!("{} → {}", word(it.from), word(it.to));
        widgets::badge(change, None, p.control, p.text).flex_none()
    });
    line(&entry.to, says, cx).children(switched)
}

/// The icon and name of `entry` over what is said of it, in a row for more.
fn line(entry: &InstalledMod, says: impl IntoIterator<Item = SharedString>, cx: &App) -> Div {
    let name = entry.display_name().to_string();
    let round = Prefs::global(cx).clip_icons;
    let says = says.into_iter().filter(|line| !line.is_empty());
    h_flex()
        .size_full()
        .min_w_0()
        .px_3()
        .gap_3()
        .rounded(theme::radius_tile())
        .map(theme::card)
        .debug_selector({
            let name = name.clone();
            move || format!("diff-{name}")
        })
        .child(mod_ui::mod_icon(
            &entry.mod_icon_url,
            &name,
            rems(2.25),
            round,
        ))
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .text_sm()
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .child(name),
                )
                .children(says.map(|line| muted(line).text_xs().truncate())),
        )
}

impl Render for PackDiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette();
        if self.diff.is_empty() {
            return div()
                .py_6()
                .text_center()
                .text_color(p.text_muted)
                .debug_selector(|| "diff-nothing".into())
                .child(t("diffNothing"))
                .children(self.note.clone().map(muted));
        }
        let rem = window.rem_size();
        let room = window.viewport_size().height - self.around * rem;
        let height = (rems(ROW * self.rows.len() as f32) * rem)
            .min(room.max(rems(2. * ROW) * rem))
            .min(rems(26.) * rem);
        let list = uniform_list(
            "pack-diff",
            self.rows.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|index| this.render_row(this.rows[index], cx))
                    .collect()
            }),
        );
        let list = div()
            .relative()
            .h(height)
            .child(list.size_full().track_scroll(&self.scroll))
            .vertical_scrollbar(&self.scroll);
        let about = self
            .about_packs()
            .map(|line| div().text_sm().font_weight(FontWeight::BOLD).child(line));
        let same = self.diff.same;
        let same = (same > 0).then(|| t_count("diffSame", same, &[]));
        let below: Vec<_> = same.into_iter().chain(self.note.clone()).collect();
        v_flex()
            .gap_2()
            .debug_selector(|| "pack-diff".into())
            .children(about)
            .child(list)
            .children((!below.is_empty()).then(|| muted(below.join(" · "))))
    }
}

#[cfg(any(test, feature = "screenshot"))]
pub mod samples {
    //! A difference with everything in it.

    use quadrant_core::{
        models::{InstalledMod, ModLoader, ModSource, ModType},
        modpacks::diff::{Changed, ChangedMod, PackDiff},
    };

    pub fn entry(name: &str, file: &str) -> InstalledMod {
        InstalledMod {
            name: name.into(),
            ..InstalledMod::minimal(
                name.to_lowercase(),
                ModSource::Modrinth,
                format!("https://cdn.modrinth.com/data/{name}/versions/1/{file}"),
            )
        }
    }

    pub fn diff() -> PackDiff {
        let changed = |name: &str, files: [&str; 2], is_off| ChangedMod {
            from: entry(name, files[0]),
            to: entry(name, files[1]),
            other_file: files[0] != files[1],
            is_off,
        };
        PackDiff {
            version: Some(Changed {
                from: "1.20.1".into(),
                to: "1.21.1".into(),
            }),
            mod_loader: Some(Changed {
                from: ModLoader::Fabric,
                to: ModLoader::NeoForge,
            }),
            added: vec![
                entry("Iris", "iris-neoforge-1.8.1+mc1.21.1.jar"),
                InstalledMod {
                    mod_type: ModType::ShaderPack.into(),
                    ..entry("BSL Shaders", "BSLOriginal_v8.3.zip")
                },
            ],
            removed: vec![entry("Mod Menu", "modmenu-7.2.2.jar")],
            changed: vec![
                changed(
                    "Lithium",
                    ["lithium-1.0.jar", "lithium-1.0.jar"],
                    Some(Changed {
                        from: false,
                        to: true,
                    }),
                ),
                changed(
                    "Sodium",
                    [
                        "sodium-fabric-0.5.11+mc1.20.1.jar",
                        "sodium-0.6.9+mc1.21.1.jar",
                    ],
                    None,
                ),
            ],
            same: 12,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use gpui::TestAppContext;

    use super::*;
    use crate::test_app;

    fn titles() -> Titles {
        Titles {
            added: "Only in theirs".into(),
            removed: "Only in mine".into(),
        }
    }

    #[test]
    fn each_part_has_its_heading_and_an_empty_one_has_none() {
        let mut diff = samples::diff();
        diff.removed.clear();
        let view = PackDiffView::new(diff, titles());
        assert_eq!(
            view.rows,
            [
                Row::Heading(Part::Added),
                Row::Entry(Part::Added, 0),
                Row::Entry(Part::Added, 1),
                Row::Heading(Part::Changed),
                Row::Entry(Part::Changed, 0),
                Row::Entry(Part::Changed, 1),
            ]
        );
        let about = view.about_packs().unwrap();
        assert_eq!(about, "Minecraft 1.20.1 → 1.21.1 · Fabric → NeoForge");
    }

    #[gpui::test]
    fn only_what_the_second_side_has_gets_a_button(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let asked: Rc<RefCell<Vec<String>>> = Rc::default();
        let asks = asked.clone();
        let (_, mut cx) = test_app::open(dir.path(), cx, move |_, _| {
            PackDiffView::new(samples::diff(), titles()).with_buttons(Rc::new(move |entry, _| {
                asks.borrow_mut().push(entry.name.clone());
                div().into_any_element()
            }))
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("diff-Iris").is_some());
        assert!(cx.debug_bounds("diff-Lithium").is_some());
        let asked = asked.borrow();
        assert!(
            asked
                .iter()
                .all(|name| name == "Iris" || name == "BSL Shaders")
        );
        assert!(!asked.is_empty());
    }

    #[gpui::test]
    fn packs_without_a_difference_say_so(cx: &mut TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| {
            PackDiffView::new(PackDiff::default(), titles())
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("diff-nothing").is_some());
        assert!(cx.debug_bounds("pack-diff").is_none());
    }
}
