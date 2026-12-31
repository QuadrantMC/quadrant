use std::{fs, io::Write as _, time::SystemTime};

use flate2::{Compression, write::GzEncoder};

use super::*;
use crate::error::user_facing;

fn write(game: &Path, path: &str, text: &str) {
    let path = game.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    if path.extension().is_some_and(|extension| extension == "gz") {
        let file = fs::File::create(path).unwrap();
        let mut packed = GzEncoder::new(file, Compression::fast());
        packed.write_all(text.as_bytes()).unwrap();
        packed.finish().unwrap();
    } else {
        fs::write(path, text).unwrap();
    }
}

fn local(day: &str, time: &str) -> Option<DateTime<Utc>> {
    at(day.parse().unwrap(), time.parse().unwrap())
}

#[test]
fn every_log_and_report_is_listed_with_its_times() {
    let game = tempfile::tempdir().unwrap();
    let game = game.path();
    assert!(runs(game).is_empty());
    let log = |from: &str, to: &str| {
        format!("Loading\n[{from}] [main/INFO]: a\nx\n[{to}] [main/INFO]: b\n\tat c\n")
    };
    write(
        game,
        "logs/2026-12-30-1.log.gz",
        &log("10:30:00", "11:42:00"),
    );
    write(
        game,
        "logs/2026-12-29-2.log.gz",
        &log("23:50:00", "00:10:00"),
    );
    write(game, "logs/debug-1.log.gz", "nothing with a time");
    write(game, "logs/latest.log", "[00:00:00] [main/INFO]: a");
    write(game, "crash-reports/crash-1.txt", "why");
    write(game, "hs_err_pid12.log", "#");
    for other in [
        "logs/notes.txt",
        "crash-reports/a.log",
        "server.log",
        "logs/telemetry/a.log",
    ] {
        write(game, other, "");
    }

    let runs = runs(game);
    let mut names: Vec<_> = runs
        .iter()
        .map(|run| (run.name.as_str(), run.kind))
        .collect();
    assert_eq!(names.pop(), Some(("2026-12-29-2.log.gz", RunKind::Log)));
    assert_eq!(names.pop(), Some(("2026-12-30-1.log.gz", RunKind::Log)));
    names.sort_by_key(|(name, _)| *name);
    assert_eq!(
        names,
        [
            ("crash-1.txt", RunKind::CrashReport),
            ("debug-1.log.gz", RunKind::Debug),
            ("hs_err_pid12.log", RunKind::JavaCrash),
            ("latest.log", RunKind::Log),
        ]
    );
    let of = |name: &str| runs.iter().find(|run| run.name == name).unwrap();
    let packed = of("2026-12-30-1.log.gz");
    assert_eq!(packed.begun, local("2026-12-30", "10:30:00"));
    assert_eq!(Some(packed.ended), local("2026-12-30", "11:42:00"));
    let over_midnight = of("2026-12-29-2.log.gz");
    assert_eq!(over_midnight.begun, local("2026-12-29", "23:50:00"));
    assert_eq!(Some(over_midnight.ended), local("2026-12-30", "00:10:00"));
    let latest = of("latest.log");
    let written = fs::metadata(&latest.path).unwrap().modified().unwrap();
    assert_eq!(latest.ended, DateTime::<Utc>::from(written));
    assert!(latest.begun.unwrap() <= latest.ended);
    assert!(of("crash-1.txt").begun.is_none() && of("debug-1.log.gz").begun.is_none());
}

#[test]
fn only_what_is_listed_can_be_named() {
    let game = tempfile::tempdir().unwrap();
    let game = game.path();
    write(game, "logs/latest.log", "a");
    write(game, "options.txt", "secret");
    assert!(find(game, LATEST).is_ok());
    for name in [
        "options.txt",
        "../options.txt",
        "logs/latest.log",
        "",
        "none.log",
    ] {
        let error = user_facing(find(game, name).unwrap_err());
        assert_eq!(error.to_string(), "errorLogMissing", "{name}");
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(game.join("options.txt"), game.join("logs/x.log")).unwrap();
        assert!(find(game, "x.log").is_err());
    }
}

fn write_at(game: &Path, path: &str, text: &str, seconds: u64) -> DateTime<Utc> {
    write(game, path, text);
    let time = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(seconds);
    let file = fs::File::options().write(true).open(game.join(path));
    file.unwrap().set_modified(time).unwrap();
    time.into()
}

#[test]
fn a_run_has_the_report_of_its_own_crash() {
    let game = tempfile::tempdir().unwrap();
    let game = game.path();
    let at = |path: &str, seconds: u64| write_at(game, path, "no time", seconds);
    at("logs/crashed.log", 10_000);
    at("crash-reports/its.txt", 10_030);
    at("logs/fine.log", 20_000);
    at("crash-reports/later.txt", 20_500);
    let runs = runs(game);
    let report_of = |name: &str| {
        let run = runs.iter().find(|run| run.name == name).unwrap();
        run.report.as_deref()
    };
    assert_eq!(report_of("crashed.log"), Some("its.txt"));
    assert_eq!(report_of("fine.log"), None);
    assert_eq!(report_of("its.txt"), None);
}

#[test]
fn the_newest_report_is_found_and_none_from_before() {
    let game = tempfile::tempdir().unwrap();
    let game = game.path();
    let set = |path: &str, seconds: u64| write_at(game, path, "", seconds);
    set("crash-reports/a.txt", 100);
    let since = set("hs_err_pid1.log", 200);
    set("logs/latest.log", 300);
    assert_eq!(newest_report(game, since).unwrap().name, "hs_err_pid1.log");
    let later = since + chrono::TimeDelta::seconds(1);
    assert_eq!(newest_report(game, later), None);
}
