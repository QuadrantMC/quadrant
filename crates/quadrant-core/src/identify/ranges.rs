//! Which Minecraft versions a mod says it is for. Fabric and Quilt write it
//! as `>=1.20 <1.21`, Forge and NeoForge as Maven's `[1.20,1.21)`.

use std::cmp::Ordering;

/// A version as its numbers. `None` for a snapshot, which has none.
fn numbers(version: &str) -> Option<Vec<u32>> {
    let release = version.split(['-', '+', ' ']).next()?;
    release
        .split('.')
        .map(|part| part.parse().ok())
        .collect::<Option<Vec<_>>>()
        .filter(|parts| !parts.is_empty())
}

fn compare(a: &[u32], b: &[u32]) -> Ordering {
    let at = |parts: &[u32], index: usize| parts.get(index).copied().unwrap_or_default();
    (0..a.len().max(b.len()))
        .map(|index| at(a, index).cmp(&at(b, index)))
        .find(|order| order.is_ne())
        .unwrap_or(Ordering::Equal)
}

fn starts_with(version: &[u32], start: &[u32]) -> bool {
    (0..start.len()).all(|index| version.get(index).copied().unwrap_or_default() == start[index])
}

/// Whether Fabric's `predicate` allows `version`. `None` when either can't be
/// read, so that nobody is warned for no reason.
pub(super) fn fabric_allows(predicate: &str, version: &str) -> Option<bool> {
    let version = numbers(version)?;
    let mut allows = true;
    for term in predicate.split_whitespace() {
        allows &= term_allows(term, &version)?;
    }
    Some(allows)
}

fn term_allows(term: &str, version: &[u32]) -> Option<bool> {
    if term == "*" {
        return Some(true);
    }
    let operator_end = term.find(|c: char| !matches!(c, '<' | '>' | '=' | '~' | '^'))?;
    let (operator, wanted) = term.split_at(operator_end);
    let bare = wanted
        .strip_suffix(".x")
        .or_else(|| wanted.strip_suffix(".X"))
        .or_else(|| wanted.strip_suffix(".*"));
    if let Some(start) = bare {
        return Some(starts_with(version, &numbers(start)?));
    }
    let wanted = numbers(wanted)?;
    let order = compare(version, &wanted);
    Some(match operator {
        "" | "=" => order.is_eq(),
        ">" => order.is_gt(),
        ">=" => order.is_ge(),
        "<" => order.is_lt(),
        "<=" => order.is_le(),
        "~" => order.is_ge() && starts_with(version, &wanted[..wanted.len().min(2)]),
        "^" => order.is_ge() && starts_with(version, &wanted[..1]),
        _ => return None,
    })
}

/// Whether Maven's `range` allows `version`. A version without brackets is only
/// a recommendation there.
pub(super) fn maven_allows(range: &str, version: &str) -> Option<bool> {
    let version = numbers(version)?;
    let mut rest = range.trim();
    if !rest.starts_with(['[', '(']) {
        return Some(true);
    }
    let mut allows = false;
    while !rest.is_empty() {
        let end = rest.find([']', ')'])?;
        let (part, after) = (&rest[1..end], &rest[end + 1..]);
        let (from_included, to_included) = (rest.starts_with('['), rest[end..].starts_with(']'));
        let (from, to) = part.split_once(',').unwrap_or((part, part));
        let bound = |text: &str| match text.trim() {
            "" => Some(None),
            text => numbers(text).map(Some),
        };
        let from = bound(from)?.is_none_or(|from| {
            let order = compare(&version, &from);
            order.is_gt() || from_included && order.is_eq()
        });
        let to = bound(to)?.is_none_or(|to| {
            let order = compare(&version, &to);
            order.is_lt() || to_included && order.is_eq()
        });
        allows |= from && to;
        rest = after.trim_start_matches([',', ' ']);
        if !rest.is_empty() && !rest.starts_with(['[', '(']) {
            return None;
        }
    }
    Some(allows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_fabric_mods_write() {
        for (predicate, version, expected) in [
            ("*", "1.21.1", Some(true)),
            ("1.21.1", "1.21.1", Some(true)),
            ("1.21.1", "1.21", Some(false)),
            ("1.21.0", "1.21", Some(true)),
            (">=1.20", "1.21.1", Some(true)),
            (">=1.20 <1.21", "1.20.6", Some(true)),
            (">=1.20 <1.21", "1.21", Some(false)),
            (">=1.20- <1.21-", "1.20.1", Some(true)),
            ("~1.20.1", "1.20.4", Some(true)),
            ("~1.20.1", "1.20", Some(false)),
            ("~1.20.1", "1.21", Some(false)),
            ("^1.20.1", "1.21", Some(true)),
            ("1.20.x", "1.20.4", Some(true)),
            ("1.20.x", "1.21", Some(false)),
            (">26.3", "26.4.1", Some(true)),
            (">=1.21-alpha.24.3.a", "24w14a", None),
            ("${minecraft}", "1.21", None),
            ("", "1.21", Some(true)),
        ] {
            assert_eq!(
                fabric_allows(predicate, version),
                expected,
                "{predicate:?} {version}"
            );
        }
    }

    #[test]
    fn what_forge_mods_write() {
        for (range, version, expected) in [
            ("[1.20,1.21)", "1.20.1", Some(true)),
            ("[1.20,1.21)", "1.21", Some(false)),
            ("[1.20.1]", "1.20.1", Some(true)),
            ("[1.20.1]", "1.20.2", Some(false)),
            ("[1.20.1,)", "1.21.1", Some(true)),
            ("(,1.20.1]", "1.19.2", Some(true)),
            ("(1.20.1,)", "1.20.1", Some(false)),
            ("[1.18.2],[1.19.2,1.20)", "1.19.4", Some(true)),
            ("[1.18.2],[1.19.2,1.20)", "1.18.1", Some(false)),
            ("1.20.1", "1.12.2", Some(true)),
            ("[1.20", "1.20", None),
            ("[${mc},)", "1.20", None),
        ] {
            assert_eq!(
                maven_allows(range, version),
                expected,
                "{range:?} {version}"
            );
        }
    }
}
