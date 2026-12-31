//! Minecraft's own file format, as worlds and the list of servers have it.
//!
//! A file is read as a whole and written back with everything in it as it was,
//! known or not, so a field that Quadrant changes is the only one that changes.
//! Every length in a file is checked before memory is taken for it.

use std::{
    io::{Read as _, Write as _},
    path::Path,
};

use anyhow::anyhow;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};

use crate::{Result, fs::write_file_atomically};

/// The most a file may have, packed and unpacked. The largest worlds, with
/// hundreds of mods, have a few MB.
const MAX_SIZE: u64 = 64 * 1024 * 1024;
/// How deep Minecraft itself reads.
const MAX_DEPTH: usize = 512;
/// The most values in a file. Each takes some memory however short it is.
const MAX_VALUES: usize = 4_000_000;

const END: u8 = 0;
const STRING: u8 = 8;
const LIST: u8 = 9;
const COMPOUND: u8 = 10;

/// One value. What Quadrant has no use for stays the bytes it was.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Tag {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float([u8; 4]),
    Double([u8; 8]),
    ByteArray(Vec<u8>),
    /// In the format's own UTF-8. See [`Tag::text`].
    String(Vec<u8>),
    List(List),
    Compound(Compound),
    IntArray(Vec<u8>),
    LongArray(Vec<u8>),
}

/// Values of one kind, whose number stays when the last of them goes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct List {
    kind: u8,
    pub values: Vec<Tag>,
}

/// Values by their names, in the order the file has them.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Compound(Vec<(Vec<u8>, Tag)>);

/// A whole file.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Nbt {
    name: Vec<u8>,
    pub root: Compound,
    is_packed: bool,
}

impl Tag {
    pub fn string(text: &str) -> Self {
        Self::String(encode(text))
    }

    pub fn text(&self) -> Option<String> {
        match self {
            Self::String(raw) => Some(decode(raw)),
            _ => None,
        }
    }

    /// Any whole number.
    pub fn number(&self) -> Option<i64> {
        match *self {
            Self::Byte(number) => Some(number.into()),
            Self::Short(number) => Some(number.into()),
            Self::Int(number) => Some(number.into()),
            Self::Long(number) => Some(number),
            _ => None,
        }
    }

    fn kind(&self) -> u8 {
        match self {
            Self::Byte(_) => 1,
            Self::Short(_) => 2,
            Self::Int(_) => 3,
            Self::Long(_) => 4,
            Self::Float(_) => 5,
            Self::Double(_) => 6,
            Self::ByteArray(_) => 7,
            Self::String(_) => STRING,
            Self::List(_) => LIST,
            Self::Compound(_) => COMPOUND,
            Self::IntArray(_) => 11,
            Self::LongArray(_) => 12,
        }
    }

    fn write(&self, out: &mut Vec<u8>) -> Result<()> {
        match self {
            Self::Byte(number) => out.extend(number.to_be_bytes()),
            Self::Short(number) => out.extend(number.to_be_bytes()),
            Self::Int(number) => out.extend(number.to_be_bytes()),
            Self::Long(number) => out.extend(number.to_be_bytes()),
            Self::Float(raw) => out.extend(raw),
            Self::Double(raw) => out.extend(raw),
            Self::ByteArray(raw) => write_array(out, raw, 1)?,
            Self::IntArray(raw) => write_array(out, raw, 4)?,
            Self::LongArray(raw) => write_array(out, raw, 8)?,
            Self::String(raw) => write_string(out, raw)?,
            Self::List(list) => {
                out.push(list.kind);
                out.extend(i32::try_from(list.values.len())?.to_be_bytes());
                for value in &list.values {
                    value.write(out)?;
                }
            }
            Self::Compound(compound) => compound.write(out)?,
        }
        Ok(())
    }
}

impl List {
    /// An empty one, for compounds.
    pub fn of_compounds() -> Self {
        Self {
            kind: COMPOUND,
            values: Vec::new(),
        }
    }

    #[cfg(test)]
    pub fn of_strings() -> Self {
        Self {
            kind: STRING,
            values: Vec::new(),
        }
    }

    /// Adds a compound, unless the list has something else.
    pub fn insert(&mut self, index: usize, compound: Compound) -> Result<()> {
        if self.values.is_empty() {
            self.kind = COMPOUND;
        }
        if self.kind != COMPOUND {
            return Err(anyhow!("the list has no compounds"));
        }
        let index = index.min(self.values.len());
        self.values.insert(index, Tag::Compound(compound));
        Ok(())
    }
}

impl Compound {
    pub fn get(&self, name: &str) -> Option<&Tag> {
        let is_it = |(other, _): &&(Vec<u8>, Tag)| other == name.as_bytes();
        self.0.iter().find(is_it).map(|(_, tag)| tag)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Tag> {
        let is_it = |(other, _): &&mut (Vec<u8>, Tag)| other == name.as_bytes();
        self.0.iter_mut().find(is_it).map(|(_, tag)| tag)
    }

    /// Replaces the value of this name in its place, or adds it. Names are
    /// Quadrant's own and plain ASCII.
    pub fn set(&mut self, name: &str, tag: Tag) {
        match self.get_mut(name) {
            Some(old) => *old = tag,
            None => self.0.push((name.as_bytes().to_vec(), tag)),
        }
    }

    pub fn remove(&mut self, name: &str) {
        self.0.retain(|(other, _)| other != name.as_bytes());
    }

    pub fn number(&self, name: &str) -> Option<i64> {
        self.get(name)?.number()
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.number(name).is_some_and(|number| number != 0)
    }

    pub fn text(&self, name: &str) -> Option<String> {
        self.get(name)?.text()
    }

    pub fn compound(&self, name: &str) -> Option<&Self> {
        match self.get(name)? {
            Tag::Compound(compound) => Some(compound),
            _ => None,
        }
    }

    pub fn compound_mut(&mut self, name: &str) -> Option<&mut Self> {
        match self.get_mut(name)? {
            Tag::Compound(compound) => Some(compound),
            _ => None,
        }
    }

    pub fn list_mut(&mut self, name: &str) -> Option<&mut List> {
        match self.get_mut(name)? {
            Tag::List(list) => Some(list),
            _ => None,
        }
    }

    /// The values of a list, which are none if there is no such list.
    pub fn list(&self, name: &str) -> &[Tag] {
        match self.get(name) {
            Some(Tag::List(list)) => &list.values,
            _ => &[],
        }
    }

    fn write(&self, out: &mut Vec<u8>) -> Result<()> {
        for (name, tag) in &self.0 {
            out.push(tag.kind());
            write_string(out, name)?;
            tag.write(out)?;
        }
        out.push(END);
        Ok(())
    }
}

impl Nbt {
    /// A file that isn't packed, with nothing in it.
    pub fn new() -> Self {
        Self {
            name: Vec::new(),
            root: Compound::default(),
            is_packed: false,
        }
    }

    pub fn open(path: &Path) -> Result<Self> {
        let mut raw = Vec::new();
        std::fs::File::open(path)?
            .take(MAX_SIZE + 1)
            .read_to_end(&mut raw)?;
        Self::read(&raw)
    }

    /// Reads a file, which may be packed with gzip.
    pub fn read(raw: &[u8]) -> Result<Self> {
        let is_packed = raw.starts_with(&[0x1f, 0x8b]);
        let mut unpacked = Vec::new();
        let raw = if is_packed {
            GzDecoder::new(raw)
                .take(MAX_SIZE + 1)
                .read_to_end(&mut unpacked)?;
            &unpacked
        } else {
            raw
        };
        if raw.len() as u64 > MAX_SIZE {
            return Err(anyhow!("the file is too large"));
        }
        let mut reader = Reader { raw, values: 0 };
        if reader.byte()? != COMPOUND {
            return Err(anyhow!("the file doesn't start with a compound"));
        }
        let name = reader.string()?;
        let root = reader.compound(0)?;
        Ok(Self {
            name,
            root,
            is_packed,
        })
    }

    pub fn write(&self) -> Result<Vec<u8>> {
        let mut out = vec![COMPOUND];
        write_string(&mut out, &self.name)?;
        self.root.write(&mut out)?;
        if !self.is_packed {
            return Ok(out);
        }
        let mut packer = GzEncoder::new(Vec::new(), Compression::default());
        packer.write_all(&out)?;
        Ok(packer.finish()?)
    }

    /// Replaces the file at `path`, which is the old or the new one whenever
    /// this is cut short.
    pub fn save(&self, path: &Path) -> Result<()> {
        write_file_atomically(path, self.write()?)?;
        Ok(())
    }
}

struct Reader<'a> {
    raw: &'a [u8],
    values: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8]> {
        let (taken, rest) = self
            .raw
            .split_at_checked(length)
            .ok_or_else(|| anyhow!("the file is cut short"))?;
        self.raw = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        Ok(self.take(N)?.try_into()?)
    }

    fn byte(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    fn string(&mut self) -> Result<Vec<u8>> {
        let length = u16::from_be_bytes(self.array()?);
        Ok(self.take(length.into())?.to_vec())
    }

    fn length(&mut self) -> Result<usize> {
        Ok(usize::try_from(i32::from_be_bytes(self.array()?))?)
    }

    fn numbers(&mut self, size: usize) -> Result<Vec<u8>> {
        let length = self.length()?;
        let length = length
            .checked_mul(size)
            .ok_or_else(|| anyhow!("too long"))?;
        Ok(self.take(length)?.to_vec())
    }

    fn compound(&mut self, depth: usize) -> Result<Compound> {
        let mut compound = Compound::default();
        loop {
            let kind = self.byte()?;
            if kind == END {
                return Ok(compound);
            }
            let name = self.string()?;
            compound.0.push((name, self.tag(kind, depth)?));
        }
    }

    fn tag(&mut self, kind: u8, depth: usize) -> Result<Tag> {
        self.values += 1;
        if depth > MAX_DEPTH || self.values > MAX_VALUES {
            return Err(anyhow!("the file has too much in it"));
        }
        Ok(match kind {
            1 => Tag::Byte(i8::from_be_bytes(self.array()?)),
            2 => Tag::Short(i16::from_be_bytes(self.array()?)),
            3 => Tag::Int(i32::from_be_bytes(self.array()?)),
            4 => Tag::Long(i64::from_be_bytes(self.array()?)),
            5 => Tag::Float(self.array()?),
            6 => Tag::Double(self.array()?),
            7 => Tag::ByteArray(self.numbers(1)?),
            STRING => Tag::String(self.string()?),
            LIST => {
                let kind = self.byte()?;
                // Below zero is empty too, as Minecraft takes it.
                let length = i32::from_be_bytes(self.array()?).max(0);
                if kind == END && length > 0 {
                    return Err(anyhow!("a list has nothing but ends"));
                }
                let mut values = Vec::new();
                for _ in 0..length {
                    values.push(self.tag(kind, depth + 1)?);
                }
                Tag::List(List { kind, values })
            }
            COMPOUND => Tag::Compound(self.compound(depth + 1)?),
            11 => Tag::IntArray(self.numbers(4)?),
            12 => Tag::LongArray(self.numbers(8)?),
            other => return Err(anyhow!("there is no kind {other}")),
        })
    }
}

fn write_string(out: &mut Vec<u8>, raw: &[u8]) -> Result<()> {
    out.extend(u16::try_from(raw.len())?.to_be_bytes());
    out.extend(raw);
    Ok(())
}

fn write_array(out: &mut Vec<u8>, raw: &[u8], size: usize) -> Result<()> {
    out.extend(i32::try_from(raw.len() / size)?.to_be_bytes());
    out.extend(raw);
    Ok(())
}

/// Java writes a zero in two bytes, and what needs four in UTF-8 as two halves
/// with three each.
fn encode(text: &str) -> Vec<u8> {
    let mut raw = Vec::with_capacity(text.len());
    for unit in text.encode_utf16() {
        match unit {
            1..=0x7f => raw.push(unit as u8),
            0 | 0x80..=0x7ff => raw.extend([0xc0 | (unit >> 6) as u8, 0x80 | (unit & 0x3f) as u8]),
            _ => raw.extend([
                0xe0 | (unit >> 12) as u8,
                0x80 | (unit >> 6 & 0x3f) as u8,
                0x80 | (unit & 0x3f) as u8,
            ]),
        }
    }
    raw
}

/// What isn't valid becomes a replacement character.
fn decode(raw: &[u8]) -> String {
    let mut units = Vec::with_capacity(raw.len());
    let mut rest = raw;
    let low = |byte: u8| (byte & 0xc0 == 0x80).then_some(u16::from(byte & 0x3f));
    while let [first, after @ ..] = rest {
        let first = u16::from(*first);
        let (unit, length) = match (first, after) {
            (0..=0x7f, _) => (Some(first), 1),
            (0xc0..=0xdf, [second, ..]) => (low(*second).map(|low| (first & 0x1f) << 6 | low), 2),
            (0xe0..=0xef, [second, third, ..]) => {
                let unit = low(*second).zip(low(*third));
                (
                    unit.map(|(second, third)| (first & 0xf) << 12 | second << 6 | third),
                    3,
                )
            }
            _ => (None, 1),
        };
        units.push(unit.unwrap_or(0xfffd));
        rest = &rest[if unit.is_some() { length } else { 1 }..];
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `{"": {kind: value}}` with these raw bytes in the root.
    fn file(inside: &[u8]) -> Vec<u8> {
        let mut raw = vec![COMPOUND, 0, 0];
        raw.extend(inside);
        raw.push(END);
        raw
    }

    #[test]
    fn a_file_is_written_back_byte_by_byte() {
        let mut inside = Vec::new();
        for (kind, value) in [
            (1, vec![0xff]),
            (2, vec![1, 2]),
            (3, vec![0, 0, 0, 7]),
            (4, vec![0, 0, 0, 0, 0, 0, 1, 0]),
            // Not a number that would be the same after reading it as one.
            (5, vec![0x7f, 0xa0, 0, 1]),
            (6, vec![0x7f, 0xf4, 0, 0, 0, 0, 0, 1]),
            (7, vec![0, 0, 0, 2, 9, 9]),
            (STRING, vec![0, 3, 0xff, 0xc0, 0x80]),
            // An empty list keeps the kind it was for.
            (LIST, vec![3, 0, 0, 0, 0]),
            (LIST, vec![STRING, 0, 0, 0, 2, 0, 1, b'a', 0, 0]),
            (COMPOUND, vec![1, 0, 1, b'x', 1, END]),
            (11, vec![0, 0, 0, 1, 0, 0, 0, 1]),
            (12, vec![0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1]),
        ] {
            inside.extend([kind, 0, 1, b'a' + kind]);
            inside.extend(value);
        }
        let raw = file(&inside);
        let read = Nbt::read(&raw).unwrap();
        assert_eq!(read.write().unwrap(), raw);
        assert_eq!(read.root.number("b"), Some(-1));
        assert_eq!(read.root.number("d"), Some(7));

        let packed = Nbt {
            is_packed: true,
            ..read
        };
        let raw = packed.write().unwrap();
        assert!(raw.starts_with(&[0x1f, 0x8b]));
        assert_eq!(Nbt::read(&raw).unwrap(), packed);
    }

    #[test]
    fn text_is_what_java_writes() {
        for text in ["World", "Мій світ", "Dünyam", "\u{0}🌍 é"] {
            assert_eq!(Tag::string(text).text().as_deref(), Some(text));
        }
        assert_eq!(encode("\u{0}"), [0xc0, 0x80]);
        assert_eq!(encode("🌍"), [0xed, 0xa0, 0xbc, 0xed, 0xbc, 0x8d]);
        assert_eq!(decode(&[b'a', 0xff, 0xe0, b'b']), "a\u{fffd}\u{fffd}b");
    }

    #[test]
    fn a_hostile_file_takes_no_memory_and_no_stack() {
        let deep: Vec<u8> = [LIST, 0, 0]
            .into_iter()
            .chain([LIST, 0, 0, 0, 1].into_iter().cycle().take(5 * 100_000))
            .collect();
        let deep_compounds: Vec<u8> = [COMPOUND, 0, 0].into_iter().cycle().take(300_000).collect();
        let bomb = Nbt {
            is_packed: true,
            root: Compound(vec![(vec![], Tag::ByteArray(vec![0; MAX_SIZE as usize]))]),
            ..Nbt::new()
        };
        for raw in [
            vec![],
            vec![1, 0, 0, 1],
            vec![COMPOUND, 0, 5, b'a'],
            file(&[7, 0, 0, 0x7f, 0xff, 0xff, 0xff]),
            file(&[12, 0, 0, 0x7f, 0xff, 0xff, 0xff]),
            file(&[12, 0, 0, 0xff, 0xff, 0xff, 0xff]),
            // Two thousand million ends would be read from nothing.
            file(&[LIST, 0, 0, END, 0x7f, 0xff, 0xff, 0xff]),
            file(&[LIST, 0, 0, COMPOUND, 0x7f, 0xff, 0xff, 0xff]),
            file(&[13, 0, 0]),
            file(&deep),
            file(&deep_compounds),
            bomb.write().unwrap(),
        ] {
            assert!(Nbt::read(&raw).is_err());
        }
        // A compound that is empty takes one byte in a list.
        let mut many = vec![LIST, 0, 0, COMPOUND, 0, 0x40, 0, 0];
        many.resize(many.len() + 0x40_0000, END);
        assert!(Nbt::read(&file(&many)).is_err());
    }
}
