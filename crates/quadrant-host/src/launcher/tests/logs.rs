//! What is left of a game to read, and sharing it with a stand-in for mclo.gs.

use std::sync::LazyLock;

use httpmock::{Method::DELETE, Mock};
use quadrant_core::launcher::{
    crash::NextStep,
    logs::{Run, RunKind},
};

use super::*;

/// The site for every test here. Each test shares an instance of its own name.
static SITE: LazyLock<MockServer> = LazyLock::new(|| {
    let server = MockServer::start();
    unsafe { std::env::set_var("QUADRANT_TEST_MCLOGS_API_BASE", server.base_url()) };
    server
});

fn takes<'a>(id: &str, content: &str) -> Mock<'a> {
    let (id, content) = (id.to_string(), content.to_string());
    LazyLock::force(&SITE).mock(|when, then| {
        when.method(POST).path("/log").body_includes(content);
        then.status(200).json_body(json!({
            "success": true, "id": id, "token": format!("{id}token"), "expires": 1_900_000_000,
        }));
    })
}

fn deletes<'a>(id: &str) -> Mock<'a> {
    let id = id.to_string();
    LazyLock::force(&SITE).mock(|when, then| {
        when.method(DELETE)
            .path(format!("/log/{id}"))
            .header("authorization", format!("Bearer {id}token"));
        then.status(200).json_body(json!({"success": true}));
    })
}

impl Games {
    async fn plays(&mut self, play: &str) {
        self.does(play);
        // The times of files are coarser than the clock.
        tokio::time::sleep(Duration::from_millis(20)).await;
        self.demo().await.unwrap();
        self.end().await;
    }

    fn game_folder(&self) -> std::path::PathBuf {
        self.launcher.game_folder("a").unwrap()
    }

    async fn runs(&self) -> Vec<Run> {
        self.launcher.runs("a").await.unwrap()
    }

    async fn text_of(&self, run: &str) -> String {
        let lines = self.launcher.read_run("a", run).await.unwrap();
        lines.into_iter().map(|line| line.text + "\n").collect()
    }

    fn shared_file(&self) -> std::path::PathBuf {
        self.folders.path().join("data/shared-logs.json")
    }
}

fn names(runs: &[Run]) -> Vec<&str> {
    runs.iter().map(|run| run.name.as_str()).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_game_older_ones_and_reports_are_there_to_read() {
    let mut games = Games::new();
    assert!(games.runs().await.is_empty());
    let missing = games.launcher.read_run("a", LAST_RUN).await;
    assert_eq!(code(missing), "errorLogMissing");

    games.plays("crash").await;
    let old = games.game_folder().join("logs/2020-01-02-1.log");
    fs::write(
        &old,
        "[10:00:00] [main/INFO]: a\n[10:05:00] [main/INFO]: b\n",
    )
    .unwrap();
    let runs = games.runs().await;
    // The game's own log is that of the last game, which is listed already.
    assert_eq!(runs[0].kind, RunKind::Last);
    assert_eq!(names(&runs), [LAST_RUN, "crash-1.txt", "2020-01-02-1.log"]);
    assert_eq!(runs[0].report.as_deref(), Some("crash-1.txt"));
    assert_eq!(runs[2].report, None);
    let started = games.launcher.get("a").unwrap().instance.last_played;
    let waited = started.unwrap() - runs[0].begun.unwrap();
    assert!((0..60).contains(&waited.num_seconds()), "{waited}");
    let minutes = |run: &Run| (run.ended - run.begun.unwrap()).num_minutes();
    assert_eq!(minutes(&runs[2]), 5);

    assert!(games.text_of(LAST_RUN).await.contains("variables: crash"));
    assert_eq!(games.text_of("crash-1.txt").await, "why\n");
    for elsewhere in [
        "../crash-reports/crash-1.txt",
        "/etc/hostname",
        "output.log",
    ] {
        let refused = games.launcher.read_run("a", elsewhere).await;
        assert_eq!(code(refused), "errorLogMissing", "{elsewhere}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_game_that_never_started_leaves_the_log_before_it_in_the_list() {
    let mut games = Games::new();
    games.plays("quick").await;
    let own = games.game_folder().join("logs/latest.log");
    let before = std::time::SystemTime::now() - Duration::from_secs(60);
    let own = fs::File::options().append(true).open(own).unwrap();
    own.set_modified(before).unwrap();
    games
        .launcher
        .edit("a", |instance| {
            instance.options.pre_launch = Some("sh -c 'echo no; exit 3'".to_string());
        })
        .unwrap();
    assert!(games.demo().await.is_err());
    let runs = games.runs().await;
    assert_eq!(names(&runs), [LAST_RUN, "latest.log"]);
    assert_eq!(games.text_of("latest.log").await, "log\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_crash_is_explained_from_its_report_and_its_log() {
    let mut games = Games::new();
    games.plays("crash").await;
    let report = games.game_folder().join("crash-reports/crash-1.txt");
    let why = "---- Minecraft Crash Report ----\nDescription: Rendering overlay\n\n\
        java.lang.OutOfMemoryError: Java heap space\n";
    let written = report.metadata().unwrap().modified().unwrap();
    fs::write(&report, why).unwrap();
    let file = fs::File::options().append(true).open(&report).unwrap();
    file.set_modified(written).unwrap();

    for run in [LAST_RUN, "crash-1.txt"] {
        let found = games.launcher.explain_crash("a", run).await.unwrap();
        assert_eq!(found.description.as_deref(), Some("Rendering overlay"));
        assert_eq!(found.causes[0].next_step, NextStep::MoreMemory, "{run}");
    }
    let preview = |with_report| games.launcher.preview_share("a", LAST_RUN, with_report);
    assert!(preview(true).await.unwrap().text().contains("heap space"));
    assert!(!preview(false).await.unwrap().text().contains("heap space"));

    // It isn't the next game's.
    games.plays("quick").await;
    let found = games.launcher.explain_crash("a", LAST_RUN).await.unwrap();
    assert!(found.is_empty(), "{found:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_log_is_kept_with_its_token_until_it_is_deleted() {
    let mut games = Games::new();
    games.plays("shared-and-deleted").await;
    let preview = games.launcher.preview_share("a", LAST_RUN, true).await;
    let preview = preview.unwrap();
    assert!(preview.text().contains("variables: shared-and-deleted"));
    assert_eq!(preview.facts()[0].value, "1.21.1");

    let (taken, deleted) = (takes("abc", "shared-and-deleted"), deletes("abc"));
    let shared = games.launcher.share("a", LAST_RUN, &preview).await.unwrap();
    assert_eq!(shared.url, "https://mclo.gs/abc");
    assert_eq!((taken.calls(), deleted.calls()), (1, 0));
    // The token is only in the file.
    let told = serde_json::to_string(&shared).unwrap();
    assert!(!told.contains("abctoken"), "{told}");
    let kept = fs::read_to_string(games.shared_file()).unwrap();
    assert!(kept.contains("abctoken"));

    // Another start of Quadrant deletes it, even after the instance.
    games.launcher.delete("a").await.unwrap();
    let next = games.other();
    assert_eq!(
        next.launcher.shared_logs().unwrap(),
        std::slice::from_ref(&shared)
    );
    next.launcher.unshare(&shared.url).await.unwrap();
    assert_eq!(deleted.calls(), 1);
    assert!(games.launcher.shared_logs().unwrap().is_empty());
    let gone = next.launcher.unshare("abc").await;
    assert_eq!(code(gone), "errorLogMissing");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_log_whose_token_cannot_be_kept_is_not_left_on_the_site() {
    let mut games = Games::new();
    games.plays("shared-in-vain").await;
    let preview = games.launcher.preview_share("a", LAST_RUN, true).await;
    let preview = preview.unwrap();
    let (taken, deleted) = (takes("lost", "shared-in-vain"), deletes("lost"));

    // Not ours to throw away, whatever is wrong with it.
    fs::write(games.shared_file(), "not a list").unwrap();
    assert!(games.launcher.share("a", LAST_RUN, &preview).await.is_err());
    assert_eq!(taken.calls(), 0);
    let kept = fs::read_to_string(games.shared_file()).unwrap();
    assert_eq!(kept, "not a list");

    fs::remove_file(games.shared_file()).unwrap();
    // Its lock can't be taken.
    let lock = games.folders.path().join("data/.shared-logs.lock");
    fs::remove_file(&lock).ok();
    fs::create_dir(&lock).unwrap();
    assert!(games.launcher.share("a", LAST_RUN, &preview).await.is_err());
    assert_eq!((taken.calls(), deleted.calls()), (1, 1));
}
