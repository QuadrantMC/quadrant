//! How names and versions of mods are put into words.

use gpui::SharedString;

use crate::i18n::{describe, t_count, t_with};

/// How many names a sentence has at most.
const NAMED: usize = 5;

/// "Sodium", "Sodium and Iris", "Sodium, Iris, Lithium, Mod Menu and 12 more".
pub fn names<'a>(names: impl IntoIterator<Item = &'a str>) -> String {
    let names: Vec<_> = names.into_iter().collect();
    match names.as_slice() {
        [] => String::new(),
        [only] => (*only).to_string(),
        [first @ .., last] if names.len() <= NAMED => {
            t_with("namesAnd", &[("names", &first.join(", ")), ("last", last)]).to_string()
        }
        _ => {
            let named = names[..NAMED - 1].join(", ");
            format!(
                "{named} {}",
                t_count("andMore", names.len() - (NAMED - 1), &[])
            )
        }
    }
}

/// `version` of a mod without the Minecraft version at its end, which is the
/// modpack's anyway: "0.8.14" for "0.8.14+mc1.21.1".
pub fn short_version(version: &str, minecraft: &str) -> SharedString {
    let short = version.rsplit_once(['+', '-']).filter(|(number, end)| {
        let game = end.strip_prefix("mc").unwrap_or(end);
        !number.is_empty() && game.contains('.') && minecraft.starts_with(game)
    });
    short
        .map_or(version, |(number, _)| number)
        .to_string()
        .into()
}

/// The words for an error whose key or words the host wrote down.
pub fn reason(reason: &str) -> SharedString {
    describe(anyhow::anyhow!(reason.to_string()))
}

/// What differs between the names of an old and a new file of a mod, which is
/// the versions: "0.6.13" and "0.7.2". The names themselves where that says
/// nothing.
pub fn versions(old: &str, new: &str) -> (String, String) {
    let split = |whole: &str| -> Vec<String> {
        let name = [".jar", ".zip"]
            .into_iter()
            .find_map(|it| whole.strip_suffix(it));
        let name = name.unwrap_or(whole);
        let mut parts = vec![String::new()];
        for char in name.chars() {
            if matches!(char, '-' | '_' | '+' | ' ') {
                parts.push(String::new());
            }
            parts.last_mut().expect("it has one").push(char);
        }
        parts
    };
    let (before, after) = (split(old), split(new));
    let same = |pairs: &mut dyn Iterator<Item = (&String, &String)>| {
        pairs.take_while(|(a, b)| a == b).count()
    };
    let start = same(&mut before.iter().zip(&after));
    let end = same(
        &mut before[start..]
            .iter()
            .rev()
            .zip(after[start..].iter().rev()),
    );
    let middle = |parts: &[String]| {
        let text = parts[start..parts.len() - end].concat();
        text.trim_start_matches(['-', '_', '+', ' ']).to_string()
    };
    let (from, to) = (middle(&before), middle(&after));
    let is_version = |text: &str| text.contains(|char: char| char.is_ascii_digit());
    if is_version(&from) && is_version(&to) {
        (from, to)
    } else {
        (old.to_string(), new.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_of_names_is_cut() {
        let all = ["A", "B", "C", "D", "E", "F", "G"];
        assert_eq!(names(all[..1].iter().copied()), "A");
        assert_eq!(names(all[..2].iter().copied()), "A and B");
        assert_eq!(names(all[..5].iter().copied()), "A, B, C, D and E");
        assert_eq!(names(all), "A, B, C, D and 3 more");
    }

    #[test]
    fn a_version_goes_without_the_minecraft_version_of_the_modpack() {
        for (version, short) in [
            ("0.8.14+mc1.21.1", "0.8.14"),
            ("0.103.0+1.21.1", "0.103.0"),
            ("5.2.4.1+mc1.21", "5.2.4.1"),
            ("1.12.0-mc1.21.1", "1.12.0"),
            // Says something: it's for another one, or a build.
            ("0.8.14+mc1.21.4", "0.8.14+mc1.21.4"),
            ("1.8.14-beta.1", "1.8.14-beta.1"),
            ("2.0-1", "2.0-1"),
            ("1.21.1", "1.21.1"),
        ] {
            assert_eq!(short_version(version, "1.21.1"), short);
        }
    }

    #[test]
    fn the_versions_are_what_differs_between_the_files() {
        let of = |old, new| versions(old, new);
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(
            of(
                "sodium-fabric-0.6.13+mc1.21.1.jar",
                "sodium-fabric-0.7.2+mc1.21.1.jar"
            ),
            pair("0.6.13", "0.7.2")
        );
        assert_eq!(
            of(
                "jei-1.21.1-neoforge-19.21.0.247.jar",
                "jei-1.21.1-neoforge-19.22.jar"
            ),
            pair("19.21.0.247", "19.22")
        );
        assert_eq!(
            of("iris-1.8.8.jar", "iris-1.9.0-beta.2.jar"),
            pair("1.8.8", "1.9.0-beta.2")
        );
        assert_eq!(
            of("Faithful 32x - 1.21.zip", "Faithful 32x - 1.21.4.zip"),
            pair("1.21", "1.21.4")
        );
        // Renamed, or the same name again.
        assert_eq!(of("old.jar", "new.jar"), pair("old.jar", "new.jar"));
        assert_eq!(of("a-1.0.jar", "a-1.0.jar"), pair("a-1.0.jar", "a-1.0.jar"));
    }
}
