//! Which of two versions of a loader is the newer one.

use std::cmp::Ordering;

/// Compares `0.31.0-beta.9`, `0.4.8+build.155`, `14.23.5.2860` and the like:
/// by their numbers, with what comes before a release before it.
pub(super) fn compare(a: &str, b: &str) -> Ordering {
    Key::of(a).cmp(&Key::of(b))
}

/// Whether `version` calls itself a beta or something of that kind.
pub(super) fn is_prerelease(version: &str) -> bool {
    !Key::of(version).is_release
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    numbers: Vec<u64>,
    is_release: bool,
    prerelease: Vec<Part>,
    build: Vec<Part>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Number(u64),
    Text(String),
}

impl Key {
    fn of(version: &str) -> Self {
        let (version, build) = version.split_once('+').unwrap_or((version, ""));
        let (numbers, prerelease) = version.split_once('-').unwrap_or((version, ""));
        Self {
            numbers: numbers
                .split('.')
                .map(|number| number.parse().unwrap_or(0))
                .collect(),
            is_release: prerelease.is_empty(),
            prerelease: parts(prerelease),
            build: parts(build),
        }
    }
}

fn parts(text: &str) -> Vec<Part> {
    text.split(['.', '-'])
        .filter(|part| !part.is_empty())
        .map(|part| {
            part.parse()
                .map_or_else(|_| Part::Text(part.to_string()), Part::Number)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_are_in_the_order_they_came_out_in() {
        let in_order = [
            "0.4.8+build.99",
            "0.4.8+build.155",
            "0.20.0-beta.9",
            "0.20.0-beta.10",
            "0.20.0",
            "0.20.1-beta.1",
            "14.23.5.999",
            "14.23.5.2860",
            "26.1.0.0-alpha.9+snapshot-6",
            "26.1.0.0-alpha.15+pre-3",
            "26.1.0.0-beta",
        ];
        for pair in in_order.windows(2) {
            assert_eq!(compare(pair[0], pair[1]), Ordering::Less, "{pair:?}");
        }
        assert!(is_prerelease("21.4.0-beta") && !is_prerelease("0.4.8+build.155"));
    }
}
