//! Reading a log however long it is.

use std::{
    collections::VecDeque,
    fs::File,
    io::{Read, Seek as _, SeekFrom},
    path::Path,
};

use chrono::NaiveTime;
use flate2::read::MultiGzDecoder;

use super::{line, lines};
use crate::{
    Result,
    models::{LogLevel, LogLine},
};

/// What is read of a log: its start, which says what runs, and its end, which
/// says how it went.
const MAX_HEAD: usize = 5 * 1024 * 1024;
const MAX_TAIL: usize = 20 * 1024 * 1024;
/// Where unpacking gives up. It is far more than any log, and little enough to
/// not take long.
const MAX_UNPACKED: u64 = 1024 * 1024 * 1024;
/// How much of a log has its first and its last time in it.
const MARGIN: usize = 64 * 1024;

/// The lines of the log or report at `path`, packed or not. One with more than
/// 25 MB misses its middle, and says so there.
pub fn read(path: &Path) -> Result<Vec<LogLine>> {
    let mut parts = parts(path, MAX_HEAD, MAX_TAIL)?;
    if parts.left_out == 0 {
        parts.head.append(&mut parts.tail);
        return Ok(lines(&String::from_utf8_lossy(&parts.head)));
    }
    let head = String::from_utf8_lossy(&parts.head);
    let tail = String::from_utf8_lossy(&parts.tail);
    // Neither the line that was cut nor what is left of it: half a token in it
    // couldn't be recognised.
    let head = head.rsplit_once('\n').map_or("", |(whole, _)| whole);
    let tail = tail.split_once('\n').map_or("", |(_, whole)| whole);
    let mut read = lines(head);
    let megabytes = parts.left_out.div_ceil(1024 * 1024);
    read.push(LogLine {
        level: Some(LogLevel::Warning),
        text: format!("[Quadrant] {megabytes} MB of this log are left out here"),
    });
    read.extend(lines(tail));
    Ok(read)
}

/// The times of the first and the last message in the log at `path`.
pub(super) fn times(path: &Path) -> Option<(NaiveTime, NaiveTime)> {
    let parts = parts(path, MARGIN, MARGIN).ok()?;
    let head = String::from_utf8_lossy(&parts.head);
    let tail = String::from_utf8_lossy(&parts.tail);
    let time = |line: &str| Some(line::head(line)?.0);
    let first = head.lines().find_map(time)?;
    let last = tail.lines().rev().find_map(time);
    let last = last.or_else(|| head.lines().rev().find_map(time))?;
    Some((first, last))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Parts {
    head: Vec<u8>,
    left_out: u64,
    tail: Vec<u8>,
}

fn parts(path: &Path, max_head: usize, max_tail: usize) -> std::io::Result<Parts> {
    let mut file = File::open(path)?;
    if path.extension().is_some_and(|extension| extension == "gz") {
        return Ok(unpacked(MultiGzDecoder::new(file), max_head, max_tail));
    }
    let length = file.metadata()?.len();
    let mut parts = Parts::default();
    file.by_ref()
        .take(max_head as u64)
        .read_to_end(&mut parts.head)?;
    let after_head = parts.head.len() as u64;
    let tail_at = length.saturating_sub(max_tail as u64).max(after_head);
    file.seek(SeekFrom::Start(tail_at))?;
    parts.left_out = tail_at - after_head;
    // The game may go on writing.
    file.take(max_tail as u64).read_to_end(&mut parts.tail)?;
    Ok(parts)
}

/// A packed log has no end to start from. What is damaged is read until there.
fn unpacked(mut log: impl Read, max_head: usize, max_tail: usize) -> Parts {
    let mut parts = Parts::default();
    let mut tail = VecDeque::new();
    let mut buffer = vec![0; 64 * 1024];
    let mut total = 0;
    while total < MAX_UNPACKED {
        let read = match log.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                log::warn!("The rest of a packed log can't be read: {error}");
                break;
            }
        };
        total += read as u64;
        let room = max_head - parts.head.len();
        let (head, rest) = buffer[..read].split_at(read.min(room));
        parts.head.extend_from_slice(head);
        tail.extend(rest);
        let extra = tail.len().saturating_sub(max_tail);
        tail.drain(..extra);
        parts.left_out += extra as u64;
    }
    parts.tail = tail.into();
    parts
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use flate2::{Compression, write::GzEncoder};

    use super::*;

    fn pack(text: &[u8]) -> Vec<u8> {
        let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
        packed.write_all(text).unwrap();
        packed.finish().unwrap()
    }

    #[test]
    fn a_long_log_keeps_its_start_and_its_end_packed_or_not() {
        let dir = tempfile::tempdir().unwrap();
        let text: Vec<u8> = (0..200_000).map(|at| b'a' + (at % 26) as u8).collect();
        for (name, written) in [("a.log", text.clone()), ("a.log.gz", pack(&text))] {
            let path = dir.path().join(name);
            std::fs::write(&path, written).unwrap();
            for (max_head, max_tail) in [(10, 20), (100_000, 99_999), (0, 5)] {
                let parts = parts(&path, max_head, max_tail).unwrap();
                assert_eq!(parts.head, text[..max_head], "{name}");
                assert_eq!(parts.tail, text[text.len() - max_tail..], "{name}");
                let left_out = text.len() - max_head - max_tail;
                assert_eq!(parts.left_out, left_out as u64, "{name}");
            }
            for (max_head, max_tail) in [(1_000_000, 5), (199_990, 10), (5, 1_000_000)] {
                let mut parts = parts(&path, max_head, max_tail).unwrap();
                assert_eq!(parts.left_out, 0);
                parts.head.append(&mut parts.tail);
                assert_eq!(parts.head, text, "{name}");
            }
        }
    }

    #[test]
    fn the_cut_is_told_of_and_takes_no_half_line_along() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.log");
        let line = format!("[12:00:00] [main/INFO]: {}\n", "x".repeat(975));
        std::fs::write(&path, line.repeat(27_000)).unwrap();
        let read = read(&path).unwrap();
        let odd: Vec<_> = read
            .iter()
            .filter(|read| read.text != line.trim_end())
            .collect();
        assert_eq!(odd.len(), 1);
        assert!(odd[0].text.contains("1 MB of this log"), "{}", odd[0].text);
    }

    #[test]
    fn a_damaged_packed_log_is_read_as_far_as_it_goes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.log.gz");
        let text: String = (0..20_000).map(|at| format!("line {at}\n")).collect();
        let packed = pack(text.as_bytes());
        std::fs::write(&path, &packed[..packed.len() / 2]).unwrap();
        let read = read(&path).unwrap();
        assert!(read.len() > 100 && read.len() < 20_000, "{}", read.len());
        assert_eq!(read[1].text, "line 1");
    }
}
