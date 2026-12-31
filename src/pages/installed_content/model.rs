//! What the page lists and what its actions work on, without the drawing.

use std::collections::HashSet;

use chrono::{Local, TimeZone as _};
use gpui::SharedString;
use quadrant_core::{
    content::{ContentFile, ContentLocation, ContentLocationKind, ContentSection},
    models::ModType,
};

use super::known::Known;
use crate::i18n::t;

/// The packs that are listed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    All,
    ResourcePacks,
    Shaders,
}

impl Tab {
    pub const ALL: [Self; 3] = [Self::All, Self::ResourcePacks, Self::Shaders];

    fn has(self, mod_type: ModType) -> bool {
        match self {
            Self::All => true,
            Self::ResourcePacks => mod_type == ModType::ResourcePack,
            Self::Shaders => mod_type == ModType::ShaderPack,
        }
    }
}

/// One item of the list. Only those on screen are drawn. They are places in
/// what the host listed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// The heading of a game, and how many of its packs are listed under it.
    Game { location: usize, count: usize },
    Pack {
        location: usize,
        section: usize,
        file: usize,
    },
}

/// What decides which packs are listed.
#[derive(Default)]
pub struct Shown {
    pub tab: Tab,
    /// In lower case.
    pub search: String,
    /// The games that the user folded, by the id of their location.
    pub folded: HashSet<String>,
}

impl Shown {
    pub fn is_folded(&self, location: &str) -> bool {
        // What a search finds isn't hidden in a folded game.
        self.search.is_empty() && self.folded.contains(location)
    }

    fn has(&self, section: &SectionRef, file: &ContentFile, known: &Known) -> bool {
        if !self.tab.has(section.mod_type) {
            return false;
        }
        let finds = |name: &str| name.to_lowercase().contains(&self.search);
        self.search.is_empty()
            || finds(&file.file_name)
            || known
                .project(section, &file.file_name)
                .is_some_and(|project| finds(&project.name))
    }
}

/// Where a game stands among the others: Quadrant's own are first, then the
/// Minecraft folder, then those of Prism Launcher.
pub fn rank(location: &ContentLocation) -> usize {
    match location.kind {
        #[cfg(feature = "launcher")]
        ContentLocationKind::Instance => 0,
        ContentLocationKind::Minecraft => 1,
        ContentLocationKind::Prism => 2,
    }
}

/// The games that have packs to list, by their [`rank`], each with
/// those unless it is folded.
pub fn rows(locations: &[ContentLocation], shown: &Shown, known: &Known) -> Vec<Row> {
    let mut order: Vec<usize> = (0..locations.len()).collect();
    order.sort_by_key(|index| rank(&locations[*index]));
    let mut rows = Vec::new();
    for index in order {
        let location = &locations[index];
        let packs = location.sections.iter().enumerate();
        let packs = packs.flat_map(|(at, section)| {
            let of = SectionRef::new(location, section);
            let files = section.files.iter().enumerate();
            files
                .filter(move |(_, file)| shown.has(&of, file, known))
                .map(move |(file, _)| Row::Pack {
                    location: index,
                    section: at,
                    file,
                })
        });
        let packs: Vec<_> = packs.collect();
        if packs.is_empty() {
            continue;
        }
        rows.push(Row::Game {
            location: index,
            count: packs.len(),
        });
        if !shown.is_folded(&location.id) {
            rows.extend(packs);
        }
    }
    rows
}

/// One kind of pack in one game.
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

/// Files of one section, as the host takes them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SectionFiles {
    pub section: SectionRef,
    pub file_names: Vec<String>,
}

impl SectionFiles {
    pub fn one(section: &SectionRef, file_name: &str) -> Self {
        Self {
            section: section.clone(),
            file_names: vec![file_name.to_string()],
        }
    }

    pub fn has(&self, section: &SectionRef, file_name: &str) -> bool {
        self.section == *section && self.file_names.iter().any(|name| name == file_name)
    }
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

pub fn count_files(groups: &[SectionFiles]) -> usize {
    groups.iter().map(|group| group.file_names.len()).sum()
}

/// Every pack there is, by section.
pub fn all_files(locations: &[ContentLocation]) -> Vec<SectionFiles> {
    let sections = locations.iter().flat_map(|location| {
        location.sections.iter().map(|section| SectionFiles {
            section: SectionRef::new(location, section),
            file_names: names(&section.files),
        })
    });
    sections.filter(|it| !it.file_names.is_empty()).collect()
}

fn names(files: &[ContentFile]) -> Vec<String> {
    files.iter().map(|file| file.file_name.clone()).collect()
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

    pub fn contains(&self, section: &SectionRef, name: &str) -> bool {
        self.0.iter().any(|group| group.has(section, name))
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

/// The files listed in `section`, in their order.
pub fn files_in<'a>(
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

/// A game a copy could go to, and the work it would do there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyTarget {
    pub location: String,
    pub title: SharedString,
    /// One copy per source section, never from the destination itself.
    pub groups: Vec<SectionFiles>,
}

/// Every game a copy of `sources` could go to, minus the files that come
/// from there and the ones it already holds. A destination every file came
/// from is not offered.
pub fn copy_targets(locations: &[ContentLocation], sources: &[SectionFiles]) -> Vec<CopyTarget> {
    let comes_from_elsewhere = |location: &ContentLocation| {
        let mut sources = sources.iter();
        sources.any(|source| source.section.location != location.id)
    };
    let targets = locations.iter().filter(|it| comes_from_elsewhere(it));
    let targets = targets.map(|location| {
        let groups = sources.iter().filter_map(|source| {
            if source.section.location == location.id {
                return None;
            }
            let there = SectionRef {
                location: location.id.clone(),
                mod_type: source.section.mod_type,
            };
            let present = names_in(locations, &there);
            let missing = source.file_names.iter();
            let missing = missing.filter(|name| !present.contains(name.as_str()));
            let file_names: Vec<_> = missing.cloned().collect();
            (!file_names.is_empty()).then(|| SectionFiles {
                section: source.section.clone(),
                file_names,
            })
        });
        CopyTarget {
            location: location.id.clone(),
            title: location_title(location),
            groups: groups.collect(),
        }
    });
    targets.collect()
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

/// "09/19/26, 14:46": a unix time in milliseconds as local time.
pub fn format_date(millis: i64) -> Option<String> {
    let date = Local.timestamp_millis_opt(millis).single()?;
    Some(date.format("%m/%d/%y, %H:%M").to_string())
}

#[cfg(test)]
pub mod tests {
    use quadrant_core::loose::{LooseFile, LooseProject};

    use super::*;

    pub fn file(name: &str) -> ContentFile {
        ContentFile {
            file_name: name.into(),
            size: 10,
            modified: 0,
            is_directory: false,
            is_on: true,
            is_of_modpack: false,
        }
    }

    pub fn location(id: &str, packs: &[&str], shaders: &[&str]) -> ContentLocation {
        let section = |mod_type, names: &[&str]| ContentSection {
            mod_type,
            files: names.iter().map(|name| file(name)).collect(),
        };
        ContentLocation {
            id: id.into(),
            kind: match id {
                "minecraft" => ContentLocationKind::Minecraft,
                _ => ContentLocationKind::Prism,
            },
            name: id.into(),
            path: format!("/{id}"),
            minecraft_version: None,
            mod_loader: None,
            sections: vec![
                section(ModType::ResourcePack, packs),
                section(ModType::ShaderPack, shaders),
            ],
        }
    }

    pub fn known_as(file_name: &str, name: &str) -> LooseFile {
        LooseFile {
            file_name: file_name.into(),
            sha512: String::new(),
            project: Some(LooseProject {
                source: quadrant_core::models::ModSource::Modrinth,
                id: name.into(),
                name: name.into(),
                icon_url: String::new(),
                url: String::new(),
            }),
            file_id: None,
            version: None,
            rules: Default::default(),
            update: None,
        }
    }

    #[test]
    fn games_with_packs_are_listed_in_order_with_what_suits_the_page() {
        let locations = [
            location("prism:one", &["Zoom.zip"], &["s.zip"]),
            location("prism:none", &[], &[]),
            location("minecraft", &["a.zip", "b.zip"], &[]),
        ];
        let game = |location, count| Row::Game { location, count };
        let pack = |location, section, file| Row::Pack {
            location,
            section,
            file,
        };
        let mut known = Known::default();
        let mut shown = Shown::default();
        assert_eq!(
            rows(&locations, &shown, &known),
            [
                game(2, 2),
                pack(2, 0, 0),
                pack(2, 0, 1),
                game(0, 2),
                pack(0, 0, 0),
                pack(0, 1, 0),
            ]
        );
        shown.folded.insert("minecraft".into());
        shown.tab = Tab::ResourcePacks;
        assert_eq!(
            rows(&locations, &shown, &known),
            [game(2, 2), game(0, 1), pack(0, 0, 0)]
        );
        let packs = SectionRef::new(&locations[2], &locations[2].sections[0]);
        known.learn(&packs, vec![known_as("b.zip", "Zebra")], false);
        shown.search = "z".into();
        shown.tab = Tab::All;
        assert_eq!(rows(&locations, &shown, &known).len(), 6, "all end in .zip");
        shown.search = "zebra".into();
        assert_eq!(
            rows(&locations, &shown, &known),
            [game(2, 1), pack(2, 0, 1)]
        );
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
        let [prism] = &copy_targets(&locations, &files)[..] else {
            panic!("the Minecraft folder is where they all came from");
        };
        assert_eq!(prism.location, "prism:one");
        assert_eq!(count_files(&prism.groups), 2);
        assert_eq!(prism.groups[0].file_names, ["b.zip"]);
        assert_eq!(prism.groups[1].section.mod_type, ModType::ShaderPack);

        let held = [SectionFiles::of(
            "minecraft",
            ModType::ResourcePack,
            &["a.zip"],
        )];
        assert_eq!(copy_targets(&locations, &held)[0].groups, []);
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

        selection.keep_listed(&[location("minecraft", &["b.zip"], &[])]);
        assert!(!selection.contains(&packs.section, "a.zip"));
        assert!(selection.contains(&packs.section, "b.zip"));
        selection.keep_listed(&[]);
        assert!(selection.is_empty());
    }

    #[test]
    fn sizes_read_like_the_desktop_app() {
        assert_eq!(format_size(0), "0B");
        assert_eq!(format_size(1000), "1,000B");
        assert_eq!(format_size(380_621), "371.7kB");
        assert_eq!(format_size(2 << 20), "2MB");
        assert_eq!(format_size(1_782_579), "1.7MB");
        assert_eq!(format_size(3 << 30), "3GB");
    }
}
