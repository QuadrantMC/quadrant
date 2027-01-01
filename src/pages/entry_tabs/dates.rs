//! Days and times in words.

use chrono::{DateTime, Datelike as _, Local, NaiveDate, Utc};
use gpui::SharedString;

#[cfg(feature = "launcher")]
use crate::i18n::t_count;
use crate::i18n::{t, t_with};

const MONTHS: [&str; 12] = [
    "dayInJanuary",
    "dayInFebruary",
    "dayInMarch",
    "dayInApril",
    "dayInMay",
    "dayInJune",
    "dayInJuly",
    "dayInAugust",
    "dayInSeptember",
    "dayInOctober",
    "dayInNovember",
    "dayInDecember",
];

fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// "12 December", with the year if it isn't this one.
fn date(day: NaiveDate) -> SharedString {
    let date = t_with(
        MONTHS[day.month0() as usize],
        &[("day", &day.day().to_string())],
    );
    match day.year() == today().year() {
        true => date,
        false => format!("{date} {}", day.year()).into(),
    }
}

/// "Today", "Yesterday" or the date.
pub fn day(day: NaiveDate) -> SharedString {
    match (today() - day).num_days() {
        0 => t("today"),
        1 => t("yesterday"),
        _ => date(day),
    }
}

/// The day of a moment, on this computer's calendar.
pub fn day_of(at: DateTime<Utc>) -> NaiveDate {
    at.with_timezone(&Local).date_naive()
}

/// "11:21", on this computer's clock.
pub fn time(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%H:%M").to_string()
}

/// When something was played, in days, since the hour hardly matters.
#[cfg(feature = "launcher")]
pub fn played(at: DateTime<Utc>) -> SharedString {
    let day = day_of(at);
    match (today() - day).num_days() {
        ..=0 => t("playedToday"),
        1 => t("playedYesterday"),
        days @ 2..=30 => t_count("playedDaysAgo", days as usize, &[]),
        _ => t_with("playedOn", &[("date", &date(day))]),
    }
}

#[cfg(test)]
mod tests {
    use chrono::Days;

    use super::*;
    use crate::i18n::{Locale, tests::in_locale};

    #[test]
    fn a_day_is_named_in_every_language() {
        let old = NaiveDate::from_ymd_opt(2024, 12, 5).unwrap();
        for (locale, named) in [
            (Locale::ENGLISH, ["Today", "Yesterday", "5 December 2024"]),
            (Locale::named("uk"), ["Сьогодні", "Учора", "5 грудня 2024"]),
            (Locale::named("tr"), ["Bugün", "Dün", "5 Aralık 2024"]),
        ] {
            in_locale(locale, || {
                let yesterday = today() - Days::new(1);
                assert_eq!([today(), yesterday, old].map(day), named);
            });
        }
    }

    #[cfg(feature = "launcher")]
    #[test]
    fn a_game_was_played_so_many_days_ago() {
        in_locale(Locale::ENGLISH, || {
            let ago = |days| played(Utc::now() - chrono::TimeDelta::days(days));
            assert_eq!(ago(0), "Played today");
            assert_eq!(ago(3), "Played 3 days ago");
            assert!(ago(400).starts_with("Played on "));
        });
    }
}
