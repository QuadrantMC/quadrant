//! The language Quadrant speaks: the one that was chosen, else the first of
//! the system's that Quadrant has, else English.

/// The codes of the languages in `locales/`, which the setting
/// [`LOCALE`](crate::settings::LOCALE) keeps.
pub const SHIPPED: [&str; 3] = ["en", "uk", "tr"];

const ENGLISH: &str = SHIPPED[0];

/// The language to use while `chosen` is the setting. One that Quadrant doesn't
/// have is English, since somebody asked for something else than the system's.
pub fn for_setting(chosen: Option<&str>) -> &'static str {
    match chosen.map(str::trim).filter(|code| !code.is_empty()) {
        Some(code) => shipped(code).unwrap_or(ENGLISH),
        None => of_system(),
    }
}

/// The language for who has chosen none.
pub fn of_system() -> &'static str {
    // A test reads the same texts on every computer.
    if cfg!(any(test, feature = "test-support")) {
        return ENGLISH;
    }
    first_shipped(sys_locale::get_locales())
}

fn first_shipped(wanted: impl Iterator<Item = String>) -> &'static str {
    wanted
        .into_iter()
        .find_map(|code| shipped(&code))
        .unwrap_or(ENGLISH)
}

/// `code` without its region, if Quadrant has that language.
fn shipped(code: &str) -> Option<&'static str> {
    let language = code.split(['-', '_', '.', '@']).next()?;
    SHIPPED
        .into_iter()
        .find(|shipped| shipped.eq_ignore_ascii_case(language))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_language_of_the_system_that_quadrant_has_is_used() {
        for (system, language) in [
            (&["uk-UA", "en-US"][..], "uk"),
            (&["de-DE", "tr", "en"], "tr"),
            (&["tr_TR.UTF-8"], "tr"),
            (&["ukrainian", "C", "de"], "en"),
            (&[], "en"),
        ] {
            let system = system.iter().map(ToString::to_string);
            assert_eq!(first_shipped(system), language);
        }
    }

    #[test]
    fn a_choice_wins_over_the_system() {
        for (chosen, language) in [
            (Some("tr-TR"), "tr"),
            (Some("uk"), "uk"),
            (Some("xx"), "en"),
            (Some(" "), of_system()),
            (None, of_system()),
        ] {
            assert_eq!(for_setting(chosen), language, "{chosen:?}");
        }
    }
}
