//! The fonts the app writes in: Inter, and the ones a theme brings.
//!
//! A theme names font files that lie beside it, one per weight, or families
//! the system may have, and a [`FontSet`] is what it gets for them. The files are anyone's, so [`set`]
//! refuses what isn't a whole font before the system's font code sees it.
//!
//! gpui finds a font by its family's name and can't forget one, so [`set`]
//! also gives each set a name made from its bytes. An installed font of the
//! same name can't be drawn in its place, nor another theme's, and a file that
//! was edited shows without a restart. The system gets a set only when a theme
//! that uses it is shown ([`load`]). Sets are kept until the app ends.
//!
//! The user can have another family than the theme's ([`chosen`]), and logs are
//! in a font of their own (`monospace`).

#[cfg(feature = "launcher")]
mod monospace;

#[cfg(feature = "launcher")]
pub use monospace::{
    LogFont, choose as choose_log_font, find as find_log_font, in_log_font,
    system as system_log_font,
};

use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash as _, Hasher as _},
    io::Read as _,
    path::Path,
    sync::{Mutex, PoisonError},
};

use gpui::{App, FontFallbacks, Global, TextSystem, px};
use skrifa::{
    GlyphId, MetadataProvider as _,
    instance::{LocationRef, Size},
    metrics::BoundingBox,
    outline::{DrawSettings, pen::ControlBoundsPen},
};
use ttf_parser::{Face, RawFace, Tag};

use crate::i18n::Locale;

/// What the names of a theme's own fonts start with.
const OWN_NAME: &str = "Quadrant ";

/// The largest font file a theme may bring, in megabytes.
const MAX_SIZE: u64 = 10;

/// Font files that go by one family name, or a font the system has.
#[derive(Debug)]
pub struct FontSet {
    family: Cow<'static, str>,
    /// Empty for Inter, which gets loaded by itself, and for installed fonts.
    faces: Vec<Face<'static>>,
    /// Families to look for on this system, the best one first. [`load`]
    /// answers the one it has.
    wanted: Vec<String>,
}

impl PartialEq for FontSet {
    fn eq(&self, other: &Self) -> bool {
        self.family == other.family
    }
}

/// The bundled Inter, which [`load_inter`] loads.
pub static INTER: FontSet = FontSet {
    family: Cow::Borrowed("Inter"),
    faces: Vec::new(),
    wanted: Vec::new(),
};

impl FontSet {
    pub fn family(&'static self) -> &'static str {
        &self.family
    }

    /// What people call it. A theme's own files have no name they would know.
    pub fn name(&'static self) -> Option<&'static str> {
        (!is_own_name(&self.family)).then_some(self.family())
    }

    /// Whether every weight has all the characters of `text`. Inter is the
    /// last resort, so it counts as having them, and so does an installed
    /// font, which the system fills up from its others.
    pub fn covers(&self, text: &str) -> bool {
        self.faces
            .iter()
            .all(|face| text.chars().all(|char| face.glyph_index(char).is_some()))
    }
}

/// Every set made so far.
static MADE: Mutex<Vec<&'static FontSet>> = Mutex::new(Vec::new());

/// The set of the first of `families` that the system turns out to have.
pub fn installed(families: Vec<String>) -> &'static FontSet {
    // No family has a line break in its name.
    named(families.join("\n"), families)
}

/// The set of no files that goes by `family`.
fn named(family: String, wanted: Vec<String>) -> &'static FontSet {
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    let known = made
        .iter()
        .find(|set| set.family == family && set.wanted == wanted);
    if let Some(set) = known {
        return set;
    }
    let set = Box::leak(Box::new(FontSet {
        family: family.into(),
        faces: Vec::new(),
        wanted,
    }));
    made.push(set);
    set
}

/// Makes a set of `files`, each a name for the error and its bytes, or hands
/// out the one made of the same bytes before.
pub fn set(files: Vec<(String, Vec<u8>)>) -> Result<&'static FontSet, String> {
    let mut hasher = DefaultHasher::new();
    for (_, bytes) in &files {
        bytes.hash(&mut hasher);
    }
    let family = format!("{OWN_NAME}{:016x}", hasher.finish());
    let mut made = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(set) = made.iter().find(|set| set.family == family) {
        return Ok(set);
    }
    for (name, bytes) in &files {
        check(bytes).map_err(|wrong| format!("{name} {wrong}"))?;
    }
    let files = files
        .iter()
        .enumerate()
        .map(|(index, (name, bytes))| {
            renamed(bytes, &family, index)
                .filter(|bytes| Face::parse(bytes, 0).is_ok())
                .ok_or_else(|| format!("{name} {DAMAGED}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    // Only a set that is kept is leaked, or each rescan would leak a broken one.
    let faces = files
        .into_iter()
        .filter_map(|bytes| Face::parse(bytes.leak(), 0).ok())
        .collect();
    let set = Box::leak(Box::new(FontSet {
        family: family.into(),
        faces,
        wanted: Vec::new(),
    }));
    made.push(set);
    Ok(set)
}

const DAMAGED: &str = "isn't a whole TrueType or OpenType font";

/// What is wrong with a theme's font file. `Face::parse` reads damaged fonts
/// too, as far as it can, while the systems' own readers trust them more.
fn check(file: &[u8]) -> Result<(), &'static str> {
    const MAGICS: [&[u8]; 3] = [&[0, 1, 0, 0], b"OTTO", b"true"];
    // First, as a collection's header can make `Face::parse` panic.
    if !MAGICS.iter().any(|magic| file.starts_with(magic)) {
        return Err(DAMAGED);
    }
    let face = Face::parse(file, 0).map_err(|_| DAMAGED)?;
    let tables = face.raw_face().table_records;
    let whole = tables
        .into_iter()
        .all(|table| u64::from(table.offset) + u64::from(table.length) <= file.len() as u64);
    // The systems look a table up by halves, so one out of order is lost.
    let sorted = tables.into_iter().is_sorted_by(|a, b| a.tag < b.tag);
    if !whole || !sorted {
        return Err(DAMAGED);
    }
    if face.is_variable() {
        return Err("is a variable font; give one file per weight");
    }
    let drawn = face.tables().glyf.is_some() || face.tables().cff.is_some();
    if !drawn || face.tables().name.is_none() {
        return Err(DAMAGED);
    }
    // Linux and macOS skip a font without one.
    if face.glyph_index('m').is_none() {
        return Err("has no letter \"m\"");
    }
    if !drawable(file) {
        return Err("has letters that are too large or too complex to draw");
    }
    Ok(())
}

/// How far from its place on the line a letter may reach, in ems. Drawn at the
/// size of a title, a larger one would take more memory than there is.
const REACH: f32 = 32.;

/// Whether every glyph of `font` can be drawn and stays within [`REACH`]. One
/// may be made of others, each of them scaled and made of others again, so a
/// small file can ask for more points than anyone could draw; skrifa gives up
/// on those.
fn drawable(font: &[u8]) -> bool {
    let Ok(font) = skrifa::FontRef::new(font) else {
        return false;
    };
    let (size, at) = (Size::unscaled(), LocationRef::default());
    let metrics = font.metrics(size, at);
    let reach = REACH * f32::from(metrics.units_per_em);
    let outlines = font.outline_glyphs();
    let within = |bounds: BoundingBox| {
        [bounds.x_min, bounds.y_min, bounds.x_max, bounds.y_max]
            .iter()
            .all(|edge| edge.abs() <= reach)
    };
    (0..metrics.glyph_count).all(|id| {
        let mut bounds = ControlBoundsPen::default();
        let drawn = outlines
            .get(GlyphId::new(id))
            .map(|glyph| glyph.draw(DrawSettings::unhinted(size, at), &mut bounds));
        matches!(drawn, Some(Ok(_))) && bounds.bounding_box().is_none_or(within)
    })
}

/// `font` with `family` for its family's name. `index` tells the files of a
/// family apart where they have the same weight.
fn renamed(font: &[u8], family: &str, index: usize) -> Option<Vec<u8>> {
    const WEIGHTS: [&str; 9] = [
        "Thin",
        "ExtraLight",
        "Light",
        "Regular",
        "Medium",
        "SemiBold",
        "Bold",
        "ExtraBold",
        "Black",
    ];
    let face = Face::parse(font, 0).ok()?;
    let weight = WEIGHTS[usize::from(face.weight().to_number() / 100).clamp(1, 9) - 1];

    // Family, style, full name, PostScript name, and the family and style as
    // programs that know more than four styles read them.
    let names = [
        (1u16, family.to_owned()),
        (2, "Regular".to_owned()),
        (4, format!("{family} {weight}")),
        (6, format!("{}-{index}", family.replace(' ', "-"))),
        (16, family.to_owned()),
        (17, weight.to_owned()),
    ];
    let mut table = Vec::new();
    let mut texts: Vec<u8> = Vec::new();
    for value in [0, names.len(), 6 + 12 * names.len()] {
        table.extend(u16::try_from(value).ok()?.to_be_bytes());
    }
    for (id, name) in names {
        let start = texts.len();
        texts.extend(name.encode_utf16().flat_map(u16::to_be_bytes));
        let (start, length) = (
            u16::try_from(start).ok()?,
            u16::try_from(texts.len() - start).ok()?,
        );
        // For Windows, in Unicode, in English.
        for value in [3, 1, 0x409, id, length, start] {
            table.extend(value.to_be_bytes());
        }
    }
    table.extend(texts);
    with_table(font, b"name", table)
}

/// `font` with `table` in place of its table `tag`: at its end, where the
/// record of the old one now points.
fn with_table(font: &[u8], tag: &[u8; 4], mut table: Vec<u8>) -> Option<Vec<u8>> {
    let records = RawFace::parse(font, 0).ok()?.table_records;
    let (record, _) = records.binary_search_by(|table| table.tag.cmp(&Tag::from_bytes(tag)))?;
    let length = u32::try_from(table.len()).ok()?;
    table.resize(table.len().next_multiple_of(4), 0);
    let (words, _) = table.as_chunks();
    let checksum = words.iter().fold(0u32, |sum, word| {
        sum.wrapping_add(u32::from_be_bytes(*word))
    });

    let mut font = font.to_vec();
    font.resize(font.len().next_multiple_of(4), 0);
    let offset = u32::try_from(font.len()).ok()?;
    // The header is 12 bytes and a record 16, of which the tag takes 4.
    let record = 12 + 16 * usize::from(record) + 4;
    for (field, value) in [checksum, offset, length].into_iter().enumerate() {
        font[record + 4 * field..][..4].copy_from_slice(&value.to_be_bytes());
    }
    font.extend(table);
    Some(font)
}

/// Reads the font file `name` of a theme in `folder`.
pub fn read(folder: &Path, name: &str) -> Result<Vec<u8>, String> {
    if matches!(name, "" | "." | "..") || name.contains(['/', '\\', ':']) {
        return Err(format!(
            "\"{name}\" must be the name of a file beside the theme"
        ));
    }
    let path = folder.join(name);
    let failed = |error: std::io::Error| format!("{name}: {error}");
    // Reading a pipe would wait for whoever writes to it.
    if !fs::metadata(&path).map_err(failed)?.is_file() {
        return Err(format!("{name} isn't a file"));
    }
    let limit = MAX_SIZE * 1024 * 1024;
    let mut bytes = Vec::new();
    fs::File::open(&path)
        .and_then(|file| file.take(limit + 1).read_to_end(&mut bytes))
        .map_err(failed)?;
    if bytes.len() as u64 > limit {
        return Err(format!("{name} is larger than {MAX_SIZE} MB"));
    }
    Ok(bytes)
}

/// The font file `name` of a built-in theme.
pub fn bundled(name: &str) -> Result<Vec<u8>, String> {
    let bytes: &[u8] = match name {
        "QuadrantNotoSans-Regular.ttf" => {
            include_bytes!("../assets/fonts/launcher/QuadrantNotoSans-Regular.ttf")
        }
        "QuadrantNotoSans-Medium.ttf" => {
            include_bytes!("../assets/fonts/launcher/QuadrantNotoSans-Medium.ttf")
        }
        "QuadrantNotoSans-Bold.ttf" => {
            include_bytes!("../assets/fonts/launcher/QuadrantNotoSans-Bold.ttf")
        }
        "QuadrantTiny5-Regular.ttf" => {
            include_bytes!("../assets/fonts/launcher/QuadrantTiny5-Regular.ttf")
        }
        _ => return Err(format!("{name} isn't bundled")),
    };
    Ok(bytes.to_vec())
}

/// The families handed to the system so far, and whether it took them.
#[derive(Default)]
struct Loaded(HashMap<&'static str, bool>);

impl Global for Loaded {}

impl Loaded {
    /// `set`, once `add` took each of its files and `found` says that the
    /// system has it, or else Inter. A set is tried once.
    fn take(
        &mut self,
        set: &'static FontSet,
        mut add: impl FnMut(&'static [u8]) -> gpui::Result<()>,
        found: impl FnOnce() -> bool,
    ) -> &'static FontSet {
        if set.faces.is_empty() {
            return set;
        }
        let taken = *self.0.entry(set.family()).or_insert_with(|| {
            // One at a time: Windows keeps the files that came before a bad
            // one in the same call from showing.
            set.faces
                .iter()
                .try_for_each(|face| add(face.raw_face().data))
                .and_then(|()| {
                    anyhow::ensure!(found(), "it can't be found by its name");
                    Ok(())
                })
                .inspect_err(|error| log::warn!("The system refused a theme's font: {error:#}"))
                .is_ok()
        });
        if taken { set } else { &INTER }
    }
}

/// Whether text can be written in `family`: gpui falls back to another when it
/// isn't here, and on Linux when it has no letters, as one for emoji.
fn is_found(family: &str, text: &TextSystem) -> bool {
    let id = text.resolve_font(&gpui::font(family.to_string()));
    let found = text.get_font_for_id(id);
    found.is_some_and(|font| font.family == family)
}

/// The first of `wanted` that the system has.
fn first_installed<'a>(wanted: &'a [String], cx: &App) -> Option<&'a str> {
    // Windows lists a font by its name in the user's language only, but finds
    // it by any.
    let names = (!cfg!(windows)).then(|| cx.text_system().all_font_names());
    let is_listed = |family: &String| names.as_ref().is_none_or(|names| names.contains(family));
    let mut wanted = wanted.iter();
    let first = wanted.find(|family| is_listed(family) && is_found(family, cx.text_system()));
    first.map(String::as_str)
}

/// The family the user picked, or `None` when it isn't installed or has no
/// letters. It is asked for with every change of a setting, so it doesn't list
/// all the fonts for that.
pub fn chosen(family: &str, cx: &App) -> Option<&'static FontSet> {
    if family == INTER.family {
        return Some(&INTER);
    }
    is_found(family, cx.text_system()).then(|| named(family.to_string().into(), Vec::new()))
}

/// Every family to choose from, in alphabetical order. It takes a moment with
/// many of them.
pub fn families(text: &TextSystem) -> Vec<String> {
    let mut names = text.all_font_names();
    // A theme's own files, and what systems keep to themselves.
    names.retain(|name| !is_own_name(name) && !name.starts_with(['.', '@']));
    names.sort_by_cached_key(|name| name.to_lowercase());
    names
}

/// Whether [`set`] made this name.
fn is_own_name(family: &str) -> bool {
    family
        .strip_prefix(OWN_NAME)
        .is_some_and(|hash| hash.len() == 16 && hash.bytes().all(|it| it.is_ascii_hexdigit()))
}

/// Whether `family` lacks letters that `locale` is written with. Those are drawn
/// in another font.
pub fn lacks_letters(family: &str, locale: Locale, cx: &App) -> bool {
    let of_locale = match locale {
        Locale::English => "",
        Locale::Ukrainian => "АаБбВвГгҐґЄєЖжИиІіЇїЙйЩщЬьЮюЯя",
        Locale::Turkish => "ÇçĞğIıİiÖöŞşÜü",
    };
    let text = cx.text_system();
    if !is_found(family, text) {
        return true;
    }
    let id = text.resolve_font(&gpui::font(family.to_string()));
    let drawn = |char| {
        let width = text.advance(id, px(16.), char).ok()?;
        Some((width, text.typographic_bounds(id, px(16.), char).ok()?))
    };
    // Windows answers the box it would draw, as for what is no character.
    let missing = drawn('\u{10ffff}');
    let has = |letter| drawn(letter).is_some_and(|it| Some(it) != missing);
    !"AaMmZz09".chars().chain(of_locale.chars()).all(has)
}

/// Inter in place of the letters a family lacks. For the root of a window: what
/// is in it takes this over with whatever family it has. Windows and macOS look
/// only among the installed fonts, so there it is one of the system's, unless
/// the user has Inter too.
pub fn fill_in() -> FontFallbacks {
    FontFallbacks::from_fonts(vec![INTER.family.to_string()])
}

/// Makes `set` ready to draw with, or answers Inter when the system refuses it
/// or lacks it.
pub fn load(set: &'static FontSet, cx: &mut App) -> &'static FontSet {
    if !set.wanted.is_empty() {
        return first_installed(&set.wanted, cx)
            .map_or(&INTER, |family| named(family.into(), Vec::new()));
    }
    let text = cx.text_system().clone();
    cx.default_global::<Loaded>().take(
        set,
        |font| text.add_fonts(vec![Cow::Borrowed(font)]),
        // Linux says nothing when it can't read a file, and gpui would draw in
        // whichever font it finds.
        || is_found(set.family(), &text),
    )
}

pub fn load_inter(cx: &App) {
    if let Err(error) = cx.text_system().add_fonts(inter_fonts()) {
        log::warn!("Falling back to the system font, Inter failed to load: {error:#}");
    }
}

/// Inter's variable font. DirectWrite and Core Text apply its weight axis.
#[cfg(any(target_os = "windows", target_os = "macos"))]
fn inter_fonts() -> Vec<Cow<'static, [u8]>> {
    vec![Cow::Borrowed(include_bytes!("../assets/fonts/Inter.ttf"))]
}

/// Static instances of `Inter.ttf` (opsz 14), one per weight the UI uses.
/// gpui's cosmic-text backend picks faces by weight and never sets a
/// variable font's axes, so the variable file would draw every weight as
/// Regular. Regenerate with
/// `fonttools varLib.instancer --static --update-name-table -o
/// assets/fonts/static/Inter-<Name>.ttf assets/fonts/Inter.ttf wght=<w> opsz=14`.
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn inter_fonts() -> Vec<Cow<'static, [u8]>> {
    [
        &include_bytes!("../assets/fonts/static/Inter-Regular.ttf")[..],
        include_bytes!("../assets/fonts/static/Inter-Medium.ttf"),
        include_bytes!("../assets/fonts/static/Inter-SemiBold.ttf"),
        include_bytes!("../assets/fonts/static/Inter-Bold.ttf"),
        include_bytes!("../assets/fonts/static/Inter-ExtraBold.ttf"),
        include_bytes!("../assets/fonts/static/Inter-Black.ttf"),
    ]
    .into_iter()
    .map(Cow::Borrowed)
    .collect()
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    use gpui::SharedString;

    use super::*;
    #[cfg(target_os = "linux")]
    use crate::test_app::with_real_text;

    const TINY5: &str = "QuadrantTiny5-Regular.ttf";

    /// The error of a set of `bytes` alone.
    fn refused(bytes: Vec<u8>) -> String {
        set(vec![("a.ttf".into(), bytes)]).unwrap_err()
    }

    /// Tiny5 with `value` written into its table `tag`, `at` bytes from where
    /// `place` says.
    fn patched(tag: &[u8; 4], place: Place, at: usize, value: &[u8]) -> Vec<u8> {
        let mut font = bundled(TINY5).unwrap();
        let table = RawFace::parse(&font, 0)
            .unwrap()
            .table_records
            .into_iter()
            .enumerate()
            .find(|(_, table)| table.tag == Tag::from_bytes(tag));
        let (index, table) = table.unwrap();
        let start = match place {
            Place::Record => 12 + 16 * index,
            Place::Table => table.offset as usize,
        };
        font[start + at..][..value.len()].copy_from_slice(value);
        font
    }

    enum Place {
        Record,
        Table,
    }

    #[test]
    fn the_first_installed_family_is_drawn_with() {
        let wanted = || vec!["Best".to_string(), "Next".to_string()];
        let set = installed(wanted());
        assert_eq!(set, installed(wanted()));
        assert_ne!(set, installed(vec!["Best".into()]));
        assert!(set.covers("Ґ漢"));

        #[cfg(target_os = "linux")]
        with_real_text().update(|cx| {
            assert_eq!(load(set, cx), &INTER, "neither is here");
            load_inter(cx);
            let next = load(installed(vec!["Best".into(), "Inter".into()]), cx);
            assert_eq!(next.family(), "Inter");
            assert!(next.wanted.is_empty(), "it is what gets drawn with");
        });
    }

    #[test]
    fn only_whole_static_fonts_make_a_set() {
        let font = bundled(TINY5).unwrap();
        let with_start = |start: &[u8]| [start, &font[start.len()..]].concat();
        // A collection that says it holds four billion fonts, among others.
        let collection = with_start(b"ttcf\x00\x01\x00\x00\xff\xff\xff\xff");
        let mut unsorted = font.clone();
        let (first, second) = unsorted[12..].split_at_mut(16);
        first.swap_with_slice(&mut second[..16]);
        for wrong in [
            Vec::new(),
            b"not a font".to_vec(),
            collection,
            unsorted,
            with_start(b"wOFF"),
            with_start(b"wOF2"),
            with_start(&[0, 1, 0, 0, 0xff, 0xff]),
            patched(b"maxp", Place::Table, 4, &[0, 0]),
            patched(b"name", Place::Record, 0, b"nama"),
            patched(b"glyf", Place::Record, 0, b"glyg"),
        ] {
            assert_eq!(refused(wrong), format!("a.ttf {DAMAGED}"));
        }
        for length in (0..font.len()).step_by(499) {
            assert_eq!(
                refused(font[..length].to_vec()),
                format!("a.ttf {DAMAGED}"),
                "cut to {length} bytes"
            );
        }
        assert_eq!(
            refused(patched(b"cmap", Place::Table, 2, &[0, 0])),
            "a.ttf has no letter \"m\""
        );
        assert_eq!(
            refused(include_bytes!("../assets/fonts/Inter.ttf").to_vec()),
            "a.ttf is a variable font; give one file per weight"
        );
        let second = vec![("a.ttf".into(), font), ("b.ttf".into(), Vec::new())];
        assert!(set(second).unwrap_err().starts_with("b.ttf"));
    }

    /// Tiny5 with a square of `side` units for its first glyph, and `depth`
    /// more, each made of the one before it `times` times, at `scale`.
    fn nested(depth: usize, times: usize, scale: f32, side: i16) -> Vec<u8> {
        let words = |words: &[i16]| words.iter().flat_map(|word| word.to_be_bytes()).collect();
        // Its four points are on the line, and their places take a word each.
        let corners = [0, 0, side, 0, 0, side, 0, -side];
        let square = [&[1, 0, 0, 0, 0, 3, 0, 0x0101, 0x0101], &corners[..]].concat();
        let mut glyphs: Vec<Vec<u8>> = vec![words(&square)];
        for index in 0..depth as i16 {
            let part = |more: i16| [0x000a | more, index, 0, (scale * 16384.) as i16];
            let parts = (1..times).flat_map(|_| part(0x0020)).chain(part(0));
            let glyph: Vec<i16> = [-1, 0, 0, 0, 0].into_iter().chain(parts).collect();
            glyphs.push(words(&glyph));
        }
        let font = patched(b"head", Place::Table, 50, &[0, 1]);
        let count = Face::parse(&font, 0).unwrap().number_of_glyphs();
        let mut ends = vec![0u32];
        ends.extend((0..usize::from(count)).scan(0, |end, index| {
            *end += glyphs.get(index).map_or(0, Vec::len) as u32;
            Some(*end)
        }));
        let ends = ends.iter().flat_map(|end| end.to_be_bytes()).collect();
        let font = with_table(&font, b"loca", ends).unwrap();
        with_table(&font, b"glyf", glyphs.concat()).unwrap()
    }

    #[test]
    fn letters_made_of_others_dont_explode() {
        for (depth, times, scale, side) in [(1, 1, 1., 500), (4, 3, 1., 500), (4, 1, 1.9, 1000)] {
            assert_eq!(check(&nested(depth, times, scale, side)), Ok(()), "{depth}");
        }
        for (depth, times, scale, side) in [
            // A hundred million squares, more parts than that but none drawn, a
            // chain without end, and what is far too large.
            (27, 2, 1., 500),
            (3, 500, 1., 500),
            (100, 1, 1., 500),
            (12, 1, 1.9, 1000),
        ] {
            let error = refused(nested(depth, times, scale, side));
            assert!(error.ends_with("too complex to draw"), "{depth}: {error}");
        }
    }

    #[test]
    fn every_table_must_lie_inside_the_file() {
        let font = bundled(TINY5).unwrap();
        let tables = RawFace::parse(&font, 0).unwrap().table_records;
        let past_the_end = (font.len() as u32 + 1).to_be_bytes();
        for table in tables {
            let tag = &table.tag.to_bytes();
            for (at, value) in [
                (8, past_the_end),
                (8, [0xff; 4]),
                (12, past_the_end),
                (12, [0xff; 4]),
            ] {
                assert_eq!(
                    refused(patched(tag, Place::Record, at, &value)),
                    format!("a.ttf {DAMAGED}"),
                    "{} at {at}",
                    table.tag
                );
            }
            let mut both = patched(tag, Place::Record, 8, &[0xff; 4]);
            let record = both.windows(8).position(|at| at[4..] == [0xff; 4]).unwrap() - 4;
            both[record + 12..][..4].copy_from_slice(&[0xff; 4]);
            assert_eq!(refused(both), format!("a.ttf {DAMAGED}"));
        }
    }

    /// Damage inside a table can't all be seen, but must not end the app.
    #[test]
    fn a_damaged_font_is_refused_or_read_without_a_panic() {
        let font = bundled(TINY5).unwrap();
        let mut random = 1u64;
        let mut next = || {
            random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
            (random >> 33) as usize
        };
        for round in 0..600 {
            let mut font = font.clone();
            // Half the rounds hit the header and the small tables after it.
            let reach = if round % 2 == 0 { 2000 } else { font.len() };
            for _ in 0..8 {
                font[next() % reach] = next() as u8;
            }
            if check(&font).is_ok() {
                let renamed = renamed(&font, "Quadrant test", 0).unwrap();
                let face = Face::parse(&renamed, 0).unwrap();
                let _ = "Aa Її Ğğ"
                    .chars()
                    .filter_map(|char| face.glyph_index(char))
                    .count();
            }
        }
    }

    #[test]
    fn a_set_goes_by_a_name_made_from_its_bytes() {
        let files = |names: &[&str]| {
            names
                .iter()
                .map(|name| (name.to_string(), bundled(name).unwrap()))
                .collect::<Vec<_>>()
        };
        let noto = [
            "QuadrantNotoSans-Regular.ttf",
            "QuadrantNotoSans-Medium.ttf",
            "QuadrantNotoSans-Bold.ttf",
        ];
        let text = set(files(&noto)).unwrap();
        assert!(std::ptr::eq(text, set(files(&noto)).unwrap()));
        let two = set(files(&noto[..2])).unwrap();
        assert_ne!(text, two);
        assert_ne!(text.family(), two.family());

        for (face, name) in text.faces.iter().zip(noto) {
            let file = bundled(name).unwrap();
            let before = Face::parse(&file, 0).unwrap();
            assert_eq!(check(face.raw_face().data), Ok(()));
            assert_eq!(face.weight(), before.weight());
            assert_eq!(face.number_of_glyphs(), before.number_of_glyphs());
            assert_eq!(face.glyph_index('Ї'), before.glyph_index('Ї'));
            let families: Vec<_> = face
                .names()
                .into_iter()
                .filter(|name| matches!(name.name_id, 1 | 16))
                .filter_map(|name| name.to_string())
                .collect();
            assert_eq!(families, [text.family(), text.family()]);
        }
    }

    #[test]
    fn a_theme_reads_only_files_beside_it() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("themes");
        fs::create_dir_all(folder.join("folder.ttf")).unwrap();
        fs::write(temp.path().join("outside.ttf"), "secret").unwrap();
        fs::write(folder.join("Mine.ttf"), "font").unwrap();
        assert_eq!(read(&folder, "Mine.ttf"), Ok(b"font".to_vec()));

        let outside = temp.path().join("outside.ttf");
        for path in [
            "",
            ".",
            "..",
            "../outside.ttf",
            "..\\outside.ttf",
            "folder.ttf/a.ttf",
            "C:Mine.ttf",
            outside.to_str().unwrap(),
        ] {
            assert_eq!(
                read(&folder, path),
                Err(format!(
                    "\"{path}\" must be the name of a file beside the theme"
                ))
            );
        }
        assert_eq!(
            read(&folder, "folder.ttf"),
            Err("folder.ttf isn't a file".into())
        );
        let missing = read(&folder, "gone.ttf").unwrap_err();
        assert!(missing.starts_with("gone.ttf: "), "{missing}");
        assert!(read(&folder, "nul\0.ttf").is_err());

        let limit = MAX_SIZE * 1024 * 1024;
        let large = fs::File::create(folder.join("large.ttf")).unwrap();
        large.set_len(limit).unwrap();
        assert_eq!(read(&folder, "large.ttf").unwrap().len() as u64, limit);
        large.set_len(limit + 1).unwrap();
        assert_eq!(
            read(&folder, "large.ttf"),
            Err("large.ttf is larger than 10 MB".into())
        );
    }

    /// Dotfiles are often links, so a link to a font is one, but not a link to
    /// anything else, such as an endless device.
    #[cfg(unix)]
    #[test]
    fn a_link_is_what_it_leads_to() {
        let temp = tempfile::tempdir().unwrap();
        let link = |to: &str, name: &str| {
            std::os::unix::fs::symlink(to, temp.path().join(name)).unwrap();
        };
        fs::write(temp.path().join("Mine.ttf"), "font").unwrap();
        link("Mine.ttf", "link.ttf");
        link("/dev/zero", "device.ttf");
        link("/", "folder.ttf");
        link("loop.ttf", "loop.ttf");
        assert_eq!(read(temp.path(), "link.ttf"), Ok(b"font".to_vec()));
        for name in ["device.ttf", "folder.ttf"] {
            assert_eq!(read(temp.path(), name), Err(format!("{name} isn't a file")));
        }
        assert!(read(temp.path(), "loop.ttf").is_err());
    }

    #[test]
    fn a_set_the_system_refuses_gives_inter() {
        let file = |name: &str| (name.to_string(), bundled(name).unwrap());
        let set = set(vec![file("QuadrantNotoSans-Medium.ttf"), file(TINY5)]).unwrap();
        for (accepts, found, family, tried) in [
            (2, true, set.family(), 2),
            (2, false, "Inter", 2),
            (1, true, "Inter", 2),
            (0, true, "Inter", 1),
        ] {
            let mut loaded = Loaded::default();
            let mut count = 0;
            for _ in 0..2 {
                let add = |_: &'static [u8]| {
                    count += 1;
                    anyhow::ensure!(count <= accepts, "refused");
                    Ok(())
                };
                let shown = loaded.take(set, add, || found);
                assert_eq!(shown.family(), family);
            }
            assert_eq!(count, tried, "asked once more, it doesn't try again");
        }
        let inter = Loaded::default().take(&INTER, |_| unreachable!(), || unreachable!());
        assert_eq!(*inter, INTER);
    }

    /// Noto Sans as "ASCII Sans", with only the letters of English.
    #[cfg(target_os = "linux")]
    fn ascii_sans() -> Vec<u8> {
        let words = |words: &[u16]| words.iter().flat_map(|word| word.to_be_bytes()).collect();
        // For Unicode on Windows, one run of characters, whose glyphs follow
        // each other too: glyph 1 is the space.
        let table = [0, 1, 3, 1, 0, 12];
        let head = [4, 32, 0, 4, 4, 1, 0];
        let (end, start) = ([0x7e, 0xffff, 0], [0x20, 0xffff]);
        let (delta, offset) = ([1u16.wrapping_sub(0x20), 1], [0, 0]);
        let letters: Vec<u8> = words(&[&table[..], &head, &end, &start, &delta, &offset].concat());
        let font = bundled("QuadrantNotoSans-Regular.ttf").unwrap();
        renamed(
            &with_table(&font, b"cmap", letters).unwrap(),
            "ASCII Sans",
            0,
        )
        .unwrap()
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_font_without_a_languages_letters_is_known() {
        with_real_text().update(|cx| {
            load_inter(cx);
            cx.text_system()
                .add_fonts(vec![Cow::Owned(ascii_sans())])
                .unwrap();
            let odd = chosen("ASCII Sans", cx).unwrap().family();
            for locale in Locale::ALL {
                assert!(!lacks_letters("Inter", locale, cx), "{locale:?}");
                let lacks = lacks_letters(odd, locale, cx);
                assert_eq!(lacks, locale != Locale::English, "{locale:?}");
                // One of only symbols counts as none here.
                assert!(lacks_letters("Only Symbols", locale, cx));
            }

            // Inter draws them, and not whatever else is installed.
            let shaped = |text: &str, fallbacks: Option<FontFallbacks>| {
                let run = gpui::TextRun {
                    len: text.len(),
                    font: gpui::Font {
                        fallbacks,
                        ..gpui::font(odd)
                    },
                    color: gpui::black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let text = SharedString::from(text.to_string());
                let system = gpui::WindowTextSystem::new(cx.text_system().clone());
                let line = system.shape_line(text, px(16.), &[run], None);
                let fonts = line.runs.iter().map(|run| run.font_id);
                fonts.collect::<Vec<_>>()
            };
            let filled = shaped("її", Some(fill_in()));
            assert_eq!(filled.len(), 1);
            let i = cx.text_system().advance(filled[0], px(16.), 'ї').unwrap();
            let inter = cx.text_system().resolve_font(&gpui::font("Inter"));
            assert_eq!(i, cx.text_system().advance(inter, px(16.), 'ї').unwrap());
        });
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_families_to_choose_from_are_without_a_themes_own_files() {
        with_real_text().update(|cx| {
            load_inter(cx);
            let file = ("a.ttf".to_string(), bundled(TINY5).unwrap());
            let own = load(set(vec![file]).unwrap(), cx).family();
            assert!(is_own_name(own));
            let families = families(cx.text_system());
            assert!(families.contains(&"Inter".to_string()));
            assert!(!families.contains(&own.to_string()));
            assert!(families.is_sorted_by_key(|family| family.to_lowercase()));
        });
        assert!(!is_own_name("Quadrant Sans"));
        assert_eq!(INTER.name(), Some("Inter"));
    }

    /// Linux reads the letters of this font from a table of letters without an
    /// m, and says nothing of it.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_set_the_system_silently_skips_gives_inter() {
        let mut font = patched(b"cmap", Place::Table, 24, &[0, 4]);
        let whole = bundled(TINY5).unwrap();
        let cmap = font.iter().zip(&whole).position(|(new, old)| new != old);
        // The first of the two tables now starts at the 4 just written.
        font[cmap.unwrap() - 25 + 11] = 24;
        let set = set(vec![("a.ttf".into(), font)]).unwrap();
        crate::test_app::with_real_text().update(|cx| assert_eq!(*load(set, cx), INTER));
    }

    /// Such as a theme's file fixed while the app runs.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_set_loaded_late_draws_at_every_weight() {
        let cx = crate::test_app::with_real_text();
        let file = |name: &str| (name.to_string(), bundled(name).unwrap());
        let text = set(vec![
            file("QuadrantNotoSans-Regular.ttf"),
            file("QuadrantNotoSans-Bold.ttf"),
        ])
        .unwrap();
        cx.update(|cx| {
            load_inter(cx);
            let resolve = |family: &'static str, weight: f32, cx: &App| {
                let mut font = gpui::font(family);
                font.weight = gpui::FontWeight(weight);
                cx.text_system().resolve_font(&font)
            };
            let missing = resolve("No such family", 400., cx);
            for weight in [400., 700., 800.] {
                assert_eq!(resolve(text.family(), weight, cx), missing);
            }
            assert_eq!(load(text, cx), text);
            let [regular, bold, heavy] =
                [400., 700., 800.].map(|weight| resolve(text.family(), weight, cx));
            assert_ne!(regular, missing);
            assert_ne!(regular, bold);
            assert_eq!(bold, heavy, "the heaviest it has");
            let width = |id| {
                cx.text_system()
                    .advance(id, gpui::px(1000.), 'm')
                    .unwrap()
                    .width
            };
            let face = |index: usize| {
                let face = &text.faces[index];
                let glyph = face.glyph_index('m').unwrap();
                f32::from(face.glyph_hor_advance(glyph).unwrap())
            };
            // Noto Sans has 1000 units to the em.
            assert_eq!(f32::from(width(regular)).round(), face(0));
            assert_eq!(f32::from(width(bold)).round(), face(1));
        });
    }
}
