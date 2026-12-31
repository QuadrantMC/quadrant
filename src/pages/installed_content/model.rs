//! What the Installed content page shows and what its buttons act on, without
//! the drawing.

use std::collections::HashSet;

use chrono::{Local, TimeZone as _};
use gpui::{ElementId, SharedString};
use quadrant_core::{
    content::{ContentFile, ContentLocation, ContentLocationKind, ContentSection},
    models::ModType,
};

use crate::{
    i18n::{t, t_with},
    loadable::Loadable,
};

/// One item of the page's list. An open section can hold hundreds of files,
/// so each is an item of its own and only the ones on screen are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    Header,
    SelectionBar,
    /// The spinner or the error in place of the locations.
    Status,
    /// A slice of location `location`'s card, and of the panel around it.
    Location {
        location: usize,
        part: Part,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Title,
    /// A section's header, and what comes before its files.
    Section(usize),
    File {
        section: usize,
        file: usize,
    },
}

impl Part {
    fn section(self) -> Option<usize> {
        match self {
            Part::Title => None,
            Part::Section(section) | Part::File { section, .. } => Some(section),
        }
    }
}

/// A location's index, and the index of one of its sections.
pub type Place = (usize, Option<usize>);

/// Which location's card, and which of its sections, `row` is a slice of.
pub fn place(row: Option<Row>) -> Option<Place> {
    match row? {
        Row::Location { location, part } => Some((location, part.section())),
        Row::Header | Row::SelectionBar | Row::Status => None,
    }
}

/// The page's items: the header, the selection bar while anything is
/// ticked, then every location's title, sections and open sections' files.
pub fn rows(content: &Content, folds: &Folds) -> Vec<Row> {
    let mut rows = vec![Row::Header];
    let Loadable::Ready(locations) = &content.locations else {
        rows.push(Row::Status);
        return rows;
    };
    if !content.selection.is_empty() && !locations.is_empty() {
        rows.push(Row::SelectionBar);
    }
    for (index, location) in locations.iter().enumerate() {
        let row = |part| Row::Location {
            location: index,
            part,
        };
        rows.push(row(Part::Title));
        if !folds.location_open(locations, index) {
            continue;
        }
        for (section_index, section) in location.sections.iter().enumerate() {
            rows.push(row(Part::Section(section_index)));
            if folds.section_open(&SectionRef::new(location, section)) {
                rows.extend((0..section.files.len()).map(|file| {
                    row(Part::File {
                        section: section_index,
                        file,
                    })
                }));
            }
        }
    }
    rows
}

/// What the user folded and unfolded.
#[derive(Default)]
pub struct Folds {
    /// Sections the user opened. Every section starts folded.
    open_sections: Vec<SectionRef>,
    /// Locations after the first whose card the user folded or unfolded;
    /// the rest start open when they hold anything.
    toggled_locations: HashSet<String>,
}

impl Folds {
    pub fn toggle_section(&mut self, section: SectionRef) {
        match self.open_sections.iter().position(|each| *each == section) {
            Some(index) => {
                self.open_sections.remove(index);
            }
            None => self.open_sections.push(section),
        }
    }

    pub fn toggle_location(&mut self, id: &str) {
        if !self.toggled_locations.remove(id) {
            self.toggled_locations.insert(id.to_string());
        }
    }

    pub fn section_open(&self, section: &SectionRef) -> bool {
        self.open_sections.contains(section)
    }

    /// Whether the location at `index` shows its sections. The first always
    /// does; the others start open when they hold anything, until toggled.
    pub fn location_open(&self, locations: &[ContentLocation], index: usize) -> bool {
        let location = &locations[index];
        let has_content = location
            .sections
            .iter()
            .any(|section| !section.files.is_empty());
        index == 0 || has_content != self.toggled_locations.contains(&location.id)
    }
}

/// One section of one location: everything an action needs to address it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionRef {
    pub location: String,
    pub mod_type: ModType,
}

impl SectionRef {
    pub fn new(location: &ContentLocation, section: &ContentSection) -> Self {
        Self {
            location: location.id.clone(),
            mod_type: section.mod_type,
        }
    }
}

/// Files of one section, as one `copy_content` or `delete_content` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionFiles {
    pub section: SectionRef,
    pub file_names: Vec<String>,
}

#[cfg(test)]
impl SectionFiles {
    pub fn of(location: &str, mod_type: ModType, names: &[&str]) -> Self {
        Self {
            section: SectionRef {
                location: location.into(),
                mod_type,
            },
            file_names: names.iter().map(|name| name.to_string()).collect(),
        }
    }
}

fn count_files(groups: &[SectionFiles]) -> usize {
    groups.iter().map(|group| group.file_names.len()).sum()
}

/// Ticked files by section, in the order the sections were first ticked. A
/// section without ticks isn't in it.
#[derive(Default)]
pub struct Selection(Vec<SectionFiles>);

impl Selection {
    /// Ticks or unticks one file, leaving every tick made elsewhere alone.
    pub fn toggle(&mut self, section: &SectionRef, name: &str) {
        if !self.contains(section, name) {
            return self.add(section, [name.to_string()]);
        }
        for group in &mut self.0 {
            if group.section == *section {
                group.file_names.retain(|each| each != name);
            }
        }
        self.drop_unticked();
    }

    /// Ticks files of a section, keeping the ticks made elsewhere.
    pub fn add(&mut self, section: &SectionRef, names: impl IntoIterator<Item = String>) {
        let index = self.position(section).unwrap_or_else(|| {
            self.0.push(SectionFiles {
                section: section.clone(),
                file_names: Vec::new(),
            });
            self.0.len() - 1
        });
        let ticked = &mut self.0[index].file_names;
        for name in names {
            if !ticked.contains(&name) {
                ticked.push(name);
            }
        }
        self.drop_unticked();
    }

    /// Forgets every tick a reload no longer reports.
    pub fn keep_listed(&mut self, locations: &[ContentLocation]) {
        for group in &mut self.0 {
            let listed = names_in(locations, &group.section);
            group
                .file_names
                .retain(|name| listed.contains(name.as_str()));
        }
        self.drop_unticked();
    }

    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn contains(&self, section: &SectionRef, name: &str) -> bool {
        self.position(section)
            .is_some_and(|index| self.0[index].file_names.iter().any(|each| each == name))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// How many files are ticked.
    pub fn count(&self) -> usize {
        count_files(&self.0)
    }

    pub fn groups(&self) -> &[SectionFiles] {
        &self.0
    }

    fn position(&self, section: &SectionRef) -> Option<usize> {
        self.0.iter().position(|group| group.section == *section)
    }

    fn drop_unticked(&mut self) {
        self.0.retain(|group| !group.file_names.is_empty());
    }
}

/// What the host listed, and which of it is ticked.
pub struct Content {
    pub locations: Loadable<Vec<ContentLocation>>,
    pub selection: Selection,
}

impl Content {
    /// The locations, or none while they aren't loaded.
    pub fn listed(&self) -> &[ContentLocation] {
        match &self.locations {
            Loadable::Ready(locations) => locations,
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => &[],
        }
    }

    /// The files an action from `control` takes: its file, its section's
    /// files, or the selection.
    pub fn files_of(&self, control: &Control) -> Vec<SectionFiles> {
        let (section, file_names) = match control {
            Control::File(section, name) => (section, vec![name.clone()]),
            Control::CopyAll(section) => (section, self.section_names(section)),
            Control::Selection => return self.selection.groups().to_vec(),
        };
        if file_names.is_empty() {
            return Vec::new();
        }
        vec![SectionFiles {
            section: section.clone(),
            file_names,
        }]
    }

    /// Where a copy from `control` could go.
    pub fn copy_targets(&self, control: &Control) -> Vec<CopyTarget> {
        copy_targets(self.listed(), &self.files_of(control))
    }

    pub fn select_all(&mut self, section: &SectionRef) {
        let names = self.section_names(section);
        self.selection.add(section, names);
    }

    fn section_names(&self, section: &SectionRef) -> Vec<String> {
        files_in(self.listed(), section)
            .map(|file| file.file_name.clone())
            .collect()
    }

    fn title_of(&self, location: &str) -> SharedString {
        self.listed()
            .iter()
            .find(|each| each.id == location)
            .map(location_title)
            .unwrap_or_default()
    }
}

/// The files listed in `section`, in their order.
fn files_in<'a>(
    locations: &'a [ContentLocation],
    section: &SectionRef,
) -> impl Iterator<Item = &'a ContentFile> {
    locations
        .iter()
        .filter(|location| location.id == section.location)
        .flat_map(|location| &location.sections)
        .filter(|each| each.mod_type == section.mod_type)
        .flat_map(|each| &each.files)
}

fn names_in<'a>(locations: &'a [ContentLocation], section: &SectionRef) -> HashSet<&'a str> {
    files_in(locations, section)
        .map(|file| file.file_name.as_str())
        .collect()
}

/// A location a copy could go to, and the work it would do there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyTarget {
    pub location: String,
    pub title: SharedString,
    /// One copy per source section, never from the destination itself.
    pub groups: Vec<SectionFiles>,
}

impl CopyTarget {
    /// How many files would be copied, across every group.
    pub fn count(&self) -> usize {
        count_files(&self.groups)
    }
}

/// Every location a copy of `sources` could go to, minus the files that come
/// from there and the ones it already holds. A destination every file came
/// from is not offered.
pub fn copy_targets(locations: &[ContentLocation], sources: &[SectionFiles]) -> Vec<CopyTarget> {
    locations
        .iter()
        .filter(|location| {
            sources
                .iter()
                .any(|source| source.section.location != location.id)
        })
        .map(|location| {
            let groups = sources
                .iter()
                .filter(|source| source.section.location != location.id)
                .filter_map(|source| {
                    let present = names_in(
                        locations,
                        &SectionRef {
                            location: location.id.clone(),
                            mod_type: source.section.mod_type,
                        },
                    );
                    let file_names: Vec<String> = source
                        .file_names
                        .iter()
                        .filter(|name| !present.contains(name.as_str()))
                        .cloned()
                        .collect();
                    (!file_names.is_empty()).then(|| SectionFiles {
                        section: source.section.clone(),
                        file_names,
                    })
                })
                .collect();
            CopyTarget {
                location: location.id.clone(),
                title: location_title(location),
                groups,
            }
        })
        .collect()
}

/// The control an action was started from, so only it shows as busy or armed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    File(SectionRef, String),
    CopyAll(SectionRef),
    /// The page-wide selection bar.
    Selection,
}

/// What a button says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Labels {
    /// The text on it. A button without is a round icon.
    pub text: Option<SharedString>,
    /// Its tooltip and screen-reader name.
    pub title: SharedString,
}

impl Control {
    pub fn id(&self, what: &str) -> ElementId {
        let key = match self {
            Control::File(section, name) => {
                format!("{}|{:?}|{name}", section.location, section.mod_type)
            }
            Control::CopyAll(section) => {
                format!("{}|{:?}|#all", section.location, section.mod_type)
            }
            Control::Selection => "#selection".to_string(),
        };
        ElementId::Name(format!("{what}:{key}").into())
    }

    /// What its copy button says.
    pub fn copy_labels(&self, content: &Content) -> Labels {
        match self {
            Control::File(_, name) => Labels {
                text: None,
                title: t_with("installedContentCopyFileLabel", &[("file", name)]),
            },
            Control::CopyAll(section) => Labels {
                text: Some(t("installedContentCopyAll")),
                title: t_with(
                    "installedContentCopyAllLabel",
                    &[
                        ("section", &section_title(section.mod_type)),
                        ("name", &content.title_of(&section.location)),
                    ],
                ),
            },
            Control::Selection => Labels {
                text: Some(t("installedContentCopySelected")),
                title: t("installedContentCopySelectedLabel"),
            },
        }
    }

    /// What its delete button says, before and after the click that arms it.
    /// A section has no such button of its own; it would say what the
    /// selection's does.
    pub fn delete_labels(&self, armed: bool, content: &Content) -> Labels {
        match (self, armed) {
            (Control::File(_, name), false) => Labels {
                text: None,
                title: t_with("installedContentDeleteLabel", &[("file", name)]),
            },
            (Control::File(_, name), true) => Labels {
                text: Some(t("installedContentDeleteConfirm")),
                title: t_with("installedContentDeleteConfirmLabel", &[("file", name)]),
            },
            (Control::CopyAll(_) | Control::Selection, armed) => {
                let text = if armed {
                    let amount = count_files(&content.files_of(self)).to_string();
                    t_with(
                        "installedContentDeleteSelectedConfirm",
                        &[("amount", &amount)],
                    )
                } else {
                    t("installedContentDeleteSelected")
                };
                Labels {
                    text: Some(text.clone()),
                    title: text,
                }
            }
        }
    }
}

/// What the user calls a location: the Minecraft folder, or the instance name.
pub fn location_title(location: &ContentLocation) -> SharedString {
    match location.kind {
        ContentLocationKind::Minecraft => t("installedContentMinecraft"),
        ContentLocationKind::Prism => location.name.clone().into(),
        #[cfg(feature = "launcher")]
        ContentLocationKind::Instance => location.name.clone().into(),
    }
}

/// What the user calls one section.
pub fn section_title(mod_type: ModType) -> SharedString {
    match mod_type {
        ModType::ResourcePack => t("contentResourcePacks"),
        ModType::ShaderPack => t("contentShaders"),
        other => format!("{other:?}").into(),
    }
}

/// "371.7kB": the size in the largest binary unit it reaches, with at most one
/// decimal.
pub fn format_size(bytes: u64) -> String {
    const UNITS: [(&str, u64); 4] = [("B", 1), ("kB", 1 << 10), ("MB", 1 << 20), ("GB", 1 << 30)];
    let (unit, size) = UNITS
        .iter()
        .rev()
        .find(|(_, size)| bytes >= *size)
        .copied()
        .unwrap_or(UNITS[0]);
    let value = (bytes as f64 / size as f64 * 10.).round() / 10.;
    let whole = value.trunc() as u64;
    let grouped = whole
        .to_string()
        .as_bytes()
        .rchunks(3)
        .rev()
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(",");
    let tenths = ((value - value.trunc()) * 10.).round() as u64;
    if tenths == 0 {
        format!("{grouped}{unit}")
    } else {
        format!("{grouped}.{tenths}{unit}")
    }
}

/// "371.7kB · 09/19/26, 14:46", or "Folder" for a directory.
pub fn describe_file(file: &ContentFile) -> String {
    let mut line = if file.is_directory {
        t("installedContentFolderEntry").to_string()
    } else {
        format_size(file.size)
    };
    if file.modified != 0
        && let Some(date) = format_date(file.modified)
    {
        line.push_str(" · ");
        line.push_str(&date);
    }
    line
}

/// "09/19/26, 14:46": a unix time in milliseconds as local time.
pub fn format_date(millis: i64) -> Option<String> {
    let date = Local.timestamp_millis_opt(millis).single()?;
    Some(date.format("%m/%d/%y, %H:%M").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> ContentFile {
        ContentFile {
            file_name: name.into(),
            size: 10,
            modified: 0,
            is_directory: false,
            is_on: true,
        }
    }

    fn location(id: &str, packs: &[&str], shaders: &[&str]) -> ContentLocation {
        ContentLocation {
            id: id.into(),
            kind: if id == "minecraft" {
                ContentLocationKind::Minecraft
            } else {
                ContentLocationKind::Prism
            },
            name: id.into(),
            path: format!("/{id}"),
            minecraft_version: None,
            mod_loader: None,
            sections: vec![
                ContentSection {
                    mod_type: ModType::ResourcePack,
                    files: packs.iter().map(|name| file(name)).collect(),
                },
                ContentSection {
                    mod_type: ModType::ShaderPack,
                    files: shaders.iter().map(|name| file(name)).collect(),
                },
            ],
        }
    }

    fn content(locations: Vec<ContentLocation>) -> Content {
        Content {
            locations: Loadable::Ready(locations),
            selection: Selection::default(),
        }
    }

    #[test]
    fn rows_list_open_sections_file_by_file() {
        let mut content = content(vec![
            location("minecraft", &["a.zip", "b.zip"], &[]),
            location("prism-empty", &[], &[]),
            location("prism-full", &[], &["s.zip"]),
        ]);
        content.selection = Selection(vec![SectionFiles::of(
            "minecraft",
            ModType::ResourcePack,
            &["a.zip"],
        )]);
        let mut folds = Folds::default();
        folds.toggle_section(SectionFiles::of("minecraft", ModType::ResourcePack, &[]).section);
        let slice = |location, part| Row::Location { location, part };
        assert_eq!(
            rows(&content, &folds),
            [
                Row::Header,
                Row::SelectionBar,
                slice(0, Part::Title),
                slice(0, Part::Section(0)),
                slice(
                    0,
                    Part::File {
                        section: 0,
                        file: 0
                    }
                ),
                slice(
                    0,
                    Part::File {
                        section: 0,
                        file: 1
                    }
                ),
                slice(0, Part::Section(1)),
                // An empty location after the first starts folded.
                slice(1, Part::Title),
                slice(2, Part::Title),
                slice(2, Part::Section(0)),
                slice(2, Part::Section(1)),
            ]
        );
        content.selection.clear();
        folds.toggle_location("prism-full");
        let folded = rows(&content, &folds);
        assert_eq!(folded.last(), Some(&slice(2, Part::Title)));
        assert!(!folded.contains(&Row::SelectionBar));
        content.locations = Loadable::Loading;
        assert_eq!(rows(&content, &folds), [Row::Header, Row::Status]);
    }

    #[test]
    fn copy_targets_skip_the_source_and_what_is_already_there() {
        let locations = [
            location("minecraft", &["a.zip", "b.zip"], &["s.zip"]),
            location("prism:one", &["a.zip"], &[]),
        ];
        let files = [
            SectionFiles::of("minecraft", ModType::ResourcePack, &["a.zip", "b.zip"]),
            SectionFiles::of("minecraft", ModType::ShaderPack, &["s.zip"]),
        ];
        let targets = copy_targets(&locations, &files);
        assert_eq!(
            targets.len(),
            1,
            "the Minecraft folder is where they all came from"
        );
        let prism = &targets[0];
        assert_eq!(prism.location, "prism:one");
        assert_eq!(prism.count(), 2);
        assert_eq!(prism.groups[0].file_names, ["b.zip"]);
        assert_eq!(prism.groups[1].section.mod_type, ModType::ShaderPack);

        let held = [SectionFiles::of(
            "minecraft",
            ModType::ResourcePack,
            &["a.zip"],
        )];
        let nothing_new = copy_targets(&locations, &held);
        assert_eq!(nothing_new[0].count(), 0);
    }

    #[test]
    fn selection_ticks_and_prunes_by_section() {
        let packs = SectionFiles::of("minecraft", ModType::ResourcePack, &["a.zip", "b.zip"]);
        let shaders = SectionFiles::of("minecraft", ModType::ShaderPack, &["s.zip"]);
        let mut selection = Selection::default();
        selection.toggle(&shaders.section, "s.zip");
        selection.add(&packs.section, packs.file_names.clone());
        selection.add(&packs.section, ["a.zip".to_string()]);
        assert_eq!(selection.groups(), [shaders.clone(), packs.clone()]);
        assert_eq!(selection.count(), 3);

        selection.toggle(&shaders.section, "s.zip");
        assert_eq!(selection.groups(), std::slice::from_ref(&packs));
        selection.add(&shaders.section, []);
        assert_eq!(selection.groups(), std::slice::from_ref(&packs));

        selection.keep_listed(&[location("minecraft", &["b.zip"], &[])]);
        assert!(!selection.contains(&packs.section, "a.zip"));
        assert!(selection.contains(&packs.section, "b.zip"));
        selection.keep_listed(&[]);
        assert!(selection.is_empty());
    }

    #[test]
    fn a_control_takes_its_file_its_section_or_the_selection() {
        let packs = SectionFiles::of("prism:one", ModType::ResourcePack, &["a.zip", "b.zip"]);
        let shaders = SectionFiles::of("prism:one", ModType::ShaderPack, &["s.zip"]);
        let mut content = content(vec![
            location("minecraft", &["a.zip"], &[]),
            location("prism:one", &["a.zip", "b.zip"], &["s.zip"]),
        ]);
        content.selection.toggle(&shaders.section, "s.zip");
        content.select_all(&packs.section);
        let file = Control::File(packs.section.clone(), "b.zip".into());
        let section = Control::CopyAll(packs.section.clone());
        let missing = Control::CopyAll(SectionFiles::of("gone", ModType::Mod, &[]).section);
        let only = SectionFiles::of("prism:one", ModType::ResourcePack, &["b.zip"]);
        assert_eq!(content.files_of(&file), [only]);
        assert_eq!(content.files_of(&section), std::slice::from_ref(&packs));
        assert_eq!(content.files_of(&Control::Selection), [shaders, packs]);
        assert_eq!(content.files_of(&missing), []);
        assert_eq!(content.copy_targets(&section)[0].count(), 1);

        let says = |labels: Labels| (labels.text.map(String::from), labels.title.to_string());
        assert_eq!(
            says(file.delete_labels(false, &content)),
            (None, "Delete b.zip".into())
        );
        assert_eq!(
            says(file.delete_labels(true, &content)),
            (Some("Delete?".into()), "Confirm deleting b.zip".into())
        );
        assert_eq!(
            says(Control::Selection.delete_labels(true, &content)),
            (Some("Delete 3?".into()), "Delete 3?".into())
        );
        assert_eq!(
            section.copy_labels(&content).title,
            "Copy all Resource Packs of prism:one somewhere else"
        );
    }

    #[test]
    fn sizes_read_like_the_desktop_app() {
        assert_eq!(format_size(0), "0B");
        assert_eq!(format_size(1000), "1,000B");
        assert_eq!(format_size(380_621), "371.7kB");
        assert_eq!(format_size(2 << 20), "2MB");
        assert_eq!(format_size(1_782_579), "1.7MB");
        assert_eq!(format_size(3 << 30), "3GB");
        let folder = ContentFile {
            is_directory: true,
            ..file("pack")
        };
        assert_eq!(describe_file(&folder), "Folder");
    }
}
