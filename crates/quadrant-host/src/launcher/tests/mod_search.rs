//! Searching for a broken mod with whole games.

use quadrant_core::{
    launcher::broken_mod::{Answer, Crash, RoundKind, Verdict, Waits},
    on_off::find_file,
    recently_deleted::RecentlyDeleted,
};

use super::*;
use crate::{
    launcher::{mod_search::erase_lost, process::Process, record::Record},
    testing::jar_about,
};

const MODS: [&str; 4] = ["bad", "good", "needs-bad", "other"];

/// With `needs-bad`, which doesn't work without `bad`.
fn put_mods(folder: &Path) {
    fs::create_dir_all(folder).unwrap();
    for name in MODS {
        let depends = match name {
            "needs-bad" => json!({ "bad": "*" }),
            _ => json!({}),
        };
        let jar = jar_about(&json!({
            "schemaVersion": 1, "id": name, "name": name, "version": "1", "depends": depends,
        }));
        fs::write(folder.join(format!("{name}.jar")), jar).unwrap();
    }
}

impl Games {
    fn with_mods(play: &str) -> Self {
        let games = Self::new();
        games.does(play);
        let folder = games.launcher.game_folder("a").unwrap();
        put_mods(&folder.join("mods"));
        fs::create_dir_all(folder.join("saves/Home")).unwrap();
        fs::write(folder.join("saves/Home/level.dat"), "world").unwrap();
        games
    }

    async fn play_round(&mut self) {
        self.launcher.play("mod-search", demo()).await.unwrap();
        self.end().await;
        // The time of a file tells which report is of this game.
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    fn search(&self) -> SearchInfo {
        self.launcher.search_of("a").unwrap().unwrap()
    }

    fn verdict(&self) -> Option<Verdict> {
        self.search().search.rounds.search().verdict().cloned()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn crashes_answer_by_themselves_until_the_mod_is_found() {
    let mut games = Games::with_mods("bad-mod");
    let played = games.launcher.get("a").unwrap().instance;
    let search = games.launcher.start_search("a", None).await.unwrap();
    assert_eq!((&search.of[..], &search.stand_in[..]), ("a", "mod-search"));
    assert!(games.launcher.start_search("a", None).await.is_err());
    let list = games.launcher.list().unwrap();
    assert_eq!((list.instances.len(), list.searches.len()), (1, 1));

    let mut kinds = Vec::new();
    while let Some(round) = games.search().search.rounds.search().round() {
        kinds.push(round.kind);
        games.play_round().await;
        let waits = games.search().search.rounds.waits().clone();
        if waits == (Waits::ForAnAnswer { crash: None }) {
            let answered = games.launcher.answer_round("a", Answer::Gone);
            answered.await.unwrap();
        }
    }
    assert_eq!(kinds[..2], [RoundKind::WithAll, RoundKind::WithNone]);
    let Some(Verdict::Found { mods, with, .. }) = games.verdict() else {
        panic!("{:?}", games.verdict());
    };
    assert_eq!((mods, with), (vec![0], vec![]));
    assert_eq!(games.launcher.get("a").unwrap().instance, played);
    let world = games.launcher.game_folder("a").unwrap().join("saves/Home");
    assert!(world.join("level.dat").is_file());

    games.launcher.end_search("a").await.unwrap();
    assert!(games.launcher.search_of("a").unwrap().is_none());
    assert!(games.launcher.list().unwrap().searches.is_empty());
    assert!(
        !games
            .folders
            .path()
            .join("data/instances/mod-search")
            .exists()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_is_only_taken_after_a_game_and_can_be_taken_back() {
    let mut games = Games::with_mods("quick");
    games.launcher.start_search("a", None).await.unwrap();
    let launcher = games.launcher.clone();
    let too_early = launcher.answer_round("a", Answer::StillThere).await;
    assert_eq!(code(too_early), "errorInvalidRequest");
    games.play_round().await;
    let told = launcher.answer_round("a", Answer::StillThere).await;
    assert_eq!(told.unwrap().search.rounds.search().told().len(), 1);
    let undone = launcher.undo_answer("a").await.unwrap();
    assert_eq!(
        undone.search.rounds.waits(),
        &Waits::ForAnAnswer { crash: None }
    );
    launcher.answer_round("a", Answer::Gone).await.unwrap();
    assert_eq!(games.verdict(), Some(Verdict::NotHere));
    let over = launcher.play("mod-search", demo()).await;
    assert!(over.is_err(), "there is nothing left to play");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_game_that_only_ends_with_an_error_code_answers_nothing() {
    let mut games = Games::with_mods("no-reason");
    games.launcher.start_search("a", None).await.unwrap();
    for told in 0..2 {
        games.play_round().await;
        let rounds = games.search().search.rounds;
        assert_eq!(rounds.search().told().len(), told);
        let crash = Some(Crash::default());
        assert_eq!(rounds.waits(), &Waits::ForAnAnswer { crash });
        let answered = games.launcher.answer_round("a", Answer::StillThere).await;
        answered.unwrap();
    }
    assert_eq!(games.verdict(), Some(Verdict::NotTheMods));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_round_goes_on_while_quadrant_is_closed() {
    let games = Games::with_mods("wait");
    games.launcher.start_search("a", None).await.unwrap();
    games.launcher.play("mod-search", demo()).await.unwrap();
    let mut next = games.other();
    next.folders = Folders::new();
    let search = || next.launcher.search_of("a").unwrap().unwrap();
    assert!(matches!(search().state, InstanceState::Running { .. }));
    assert_eq!(search().search.rounds.waits(), &Waits::ForTheGame);
    let answer = next.launcher.answer_round("a", Answer::Gone).await;
    assert_eq!(code(answer), "errorInstanceRunning");
    next.launcher
        .stop("mod-search", Stop::Politely)
        .await
        .unwrap();
    while search().search.rounds.waits() == &Waits::ForTheGame {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    next.launcher
        .answer_round("a", Answer::StillThere)
        .await
        .unwrap();
    assert_eq!(games.search().search.rounds.search().told().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_quadrant_notes_the_crash_of_a_game_that_nobody_saw_the_end_of() {
    let mut games = Games::with_mods("bad-mod");
    games.launcher.start_search("a", None).await.unwrap();
    let game = games.launcher.play("mod-search", demo()).await.unwrap();
    games.end().await;
    games.launcher.undo_answer("a").await.unwrap();
    // As a Quadrant leaves it that is closed before its game.
    let folder = games.launcher.inner.instances.run_folder("mod-search");
    let folder = folder.unwrap();
    let path = folder.with_file_name("search.json");
    let text = fs::read_to_string(&path).unwrap();
    fs::write(&path, text.replace("forAnAnswer", "forTheGame")).unwrap();
    let mut record = Record {
        process: Process::default(),
        game,
    };
    record.write(&folder).unwrap();
    // The end was noted already, and only the record stayed.
    let next = games.other();
    let search = next.launcher.search_of("a").unwrap().unwrap().search;
    assert_eq!(search.rounds.search().told().len(), 0);

    record.game.started -= chrono::Duration::milliseconds(1);
    record.write(&folder).unwrap();
    let next = games.other();
    let search = next.launcher.search_of("a").unwrap().unwrap().search;
    let told = search.rounds.search().told();
    assert_eq!(told.len(), 1, "{search:?}");
    let error = told[0].crash.clone().unwrap().error.unwrap();
    assert!(error.contains("IllegalStateException"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_goes_with_its_instance_and_its_game() {
    let games = Games::with_mods("wait");
    let world = games.launcher.start_search("a", Some("gone".into())).await;
    assert!(world.is_err());
    assert!(games.launcher.search_of("a").unwrap().is_none());
    games.launcher.start_search("a", None).await.unwrap();
    games.launcher.play("mod-search", demo()).await.unwrap();
    games.launcher.move_to_deleted("a").await.unwrap();
    let folder = games.folders.path().join("data/instances");
    assert!(!folder.join("mod-search").exists());
    let deleted = RecentlyDeleted::of(&folder).list();
    assert_eq!(deleted.len(), 1, "a temporary one isn't kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_that_cant_be_read_is_erased_by_the_next_quadrant() {
    let games = Games::with_mods("quick");
    games.launcher.start_search("a", None).await.unwrap();
    let folder = games.folders.path().join("data/instances/mod-search");
    erase_lost(&games.launcher.inner.instances);
    assert!(folder.exists());
    fs::write(folder.join("search.json"), "{}").unwrap();
    erase_lost(&games.launcher.inner.instances);
    assert!(!folder.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_found_is_turned_off_with_what_needs_it() {
    let fixture = Fixture::new();
    fixture.accept_pushes();
    let (host, folders) = (&fixture.host, &fixture.folders);
    let launcher = host.launcher();
    folders.write_pack(&[]);
    put_mods(folders.pack_file("x").parent().unwrap());
    let own = NewInstance {
        name: "own".into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    };
    let own = launcher.create(own).unwrap().id().to_string();
    put_mods(&launcher.game_folder(&own).unwrap().join("mods"));
    let of_pack = launcher.for_modpack(PACK).unwrap().id().to_string();

    for id in [&own, &of_pack] {
        launcher.start_search(id, None).await.unwrap();
        let off = host.turn_off_found(id, 0).await.unwrap();
        assert_eq!(off, ["bad", "needs-bad"]);
        let mods = launcher.game_folder(id).unwrap().join("mods");
        for name in MODS {
            let is_on = mods.join(format!("{name}.jar")).is_file();
            assert_eq!(is_on, !name.contains("bad"), "{name} in {id}");
        }
        assert!(launcher.search_of(id).unwrap().is_none());
    }

    // The mods of another modpack are left alone.
    launcher.start_search(&of_pack, None).await.unwrap();
    launcher.detach_modpack(&of_pack).await.unwrap();
    assert!(host.turn_off_found(&of_pack, 0).await.is_err());
    assert!(folders.pack_file("good.jar").is_file());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_search_without_a_clear_end_stays_for_the_other_mods() {
    let fixture = Fixture::new();
    let (host, launcher) = (&fixture.host, fixture.host.launcher());
    let new = NewInstance {
        name: "own".into(),
        minecraft_version: "1.21.1".into(),
        loader: None,
        options: InstanceOptions::default(),
    };
    let own = launcher.create(new).unwrap().id().to_string();
    let folder = launcher.game_folder(&own).unwrap().join("mods");
    put_mods(&folder);
    let search = launcher.start_search(&own, None).await.unwrap();
    let mut answers = vec![Answer::Gone, Answer::StillThere];
    let instances = &launcher.inner.instances;
    while search_of(launcher, &own)
        .search
        .rounds
        .search()
        .verdict()
        .is_none()
    {
        let answer = answers.pop().unwrap_or(Answer::Unclear);
        let went = instances.go_on_searching(&search.stand_in, |rounds| {
            rounds.ended(None);
            rounds.answer(answer)
        });
        went.unwrap();
    }
    let search = search_of(launcher, &own);
    let suspects = search.search.rounds.search().suspects();
    let Some(Verdict::OneOf { mods, .. }) = search.search.rounds.search().verdict() else {
        panic!("{search:?}");
    };
    assert!(search.changed.is_empty());
    let (first, last) = (mods[0], *mods.last().unwrap());
    assert_ne!(first, last);

    host.turn_off_found(&own, first).await.unwrap();
    assert_eq!(search_of(launcher, &own).changed[&first], SuspectNow::Off);
    let file = find_file(&folder, &suspects[last].file).unwrap();
    fs::remove_file(file.path).unwrap();
    assert_eq!(search_of(launcher, &own).changed[&last], SuspectNow::Gone);
}

fn search_of(launcher: &Launcher, id: &str) -> SearchInfo {
    launcher.search_of(id).unwrap().unwrap()
}
