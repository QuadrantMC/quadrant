use std::io::IsTerminal as _;

use clap::Parser;
use quadrant_core::{account::minecraft::MinecraftError, models::EnvVar, settings::Values};
use quadrant_host::launcher::PlayError;
use serde_json::{Value, json};

use super::*;

#[derive(Debug, Parser)]
struct Typed {
    #[command(subcommand)]
    command: InstanceCommand,
}

fn typed(line: &str) -> Result<InstanceCommand, clap::Error> {
    let words = std::iter::once("instance").chain(line.split_whitespace());
    Ok(Typed::try_parse_from(words)?.command)
}

async fn json(ctx: &Ctx, line: &str) -> Value {
    let report = run(typed(line).unwrap(), ctx).await.unwrap();
    serde_json::from_str(&report.rendered(true).unwrap().unwrap()).unwrap()
}

async fn text(ctx: &Ctx, line: &str) -> String {
    let report = run(typed(line).unwrap(), ctx).await.unwrap();
    report.rendered(false).unwrap().unwrap_or_default()
}

async fn failure(ctx: &Ctx, line: &str) -> String {
    match run(typed(line).unwrap(), ctx).await {
        Ok(_) => panic!("{line} worked"),
        Err(error) => error.to_string(),
    }
}

/// An instance, without asking Mojang which versions there are.
fn existing(ctx: &Ctx, name: &str) -> String {
    let instance = ctx.host.launcher().create(NewInstance {
        name: name.to_string(),
        minecraft_version: "1.21.1".to_string(),
        loader: None,
        options: InstanceOptions::default(),
    });
    instance.unwrap().id().to_string()
}

#[tokio::test]
async fn an_instance_is_changed_copied_and_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Isles");

    let line = format!(
        "set {id} --loader fabric --loader-version 0.16.9 --max-memory 4096 --env A=1 \
         --env B=2=3 --window 1280x720 --server example.org --jvm-args -Dx=y \
         --back-up-worlds off"
    );
    let changed = json(&ctx, &line).await;
    assert_eq!(changed["id"], id.as_str());
    assert_eq!(changed["state"]["kind"], "idle");
    assert!(changed["loader"].to_string().contains("0.16.9"));

    assert_eq!(changed["options"]["backUpWorlds"], false);
    assert!(typed(&format!("set {id} --back-up-worlds maybe")).is_err());

    // One change leaves the others alone.
    let line = format!("set {id} --env A --unset window,jvm-args,back-up-worlds --name Islands");
    json(&ctx, &line).await;
    let instance = ctx.host.launcher().get(&id).unwrap().instance;
    let options = &instance.options;
    let env = options.env.as_ref().unwrap();
    assert_eq!((env[0].name.as_str(), env[0].value.as_str()), ("B", "2=3"));
    assert_eq!((env.len(), options.max_memory), (1, Some(4096)));
    assert!(options.window.is_none() && options.jvm_args.is_none());
    assert_eq!(options.back_up_worlds, None);
    assert!(options.quick_play.is_some());

    // By its name too. Another loader doesn't keep the version of the last one.
    let changed = json(&ctx, "set islands --loader quilt").await;
    assert_eq!(changed["name"], "Islands");
    assert!(changed["loader"].to_string().contains("latest"));
    let changed = json(&ctx, "set islands --loader none").await;
    assert!(changed["loader"].is_null());

    json(&ctx, "duplicate islands Copy").await;
    assert_eq!(json(&ctx, "list").await.as_array().unwrap().len(), 2);
    assert!(text(&ctx, "show copy").await.contains("1.21.1"));
    text(&ctx, "delete copy --yes").await;
    assert_eq!(json(&ctx, "list").await.as_array().unwrap().len(), 1);
}

/// The game gets the variables of one place only.
#[tokio::test]
async fn the_first_variable_joins_those_of_the_settings() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Isles");
    let variable = |name: &str| EnvVar {
        name: name.to_string(),
        value: "1".to_string(),
    };
    let defaults = InstanceOptions {
        env: Some(vec![variable("MANGOHUD"), variable("DEBUG")]),
        ..Default::default()
    };
    let change = |values: &mut Values| defaults.clone().save_as_defaults(values);
    ctx.host.change_settings(change).unwrap();
    json(&ctx, &format!("set {id} --env A=1 --env DEBUG")).await;
    let instance = ctx.host.launcher().get(&id).unwrap().instance;
    assert_eq!(
        instance.options.env,
        Some(vec![variable("MANGOHUD"), variable("A")])
    );
}

#[tokio::test]
async fn a_mistake_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Mine");
    for wrong in [
        "--name Other --loader-version 1.0",
        "--name Other --java /no/such/java",
        "--name Other --max-memory 1",
        "--name Other --modpack missing",
    ] {
        failure(&ctx, &format!("set {id} {wrong}")).await;
        let instance = ctx.host.launcher().get(&id).unwrap().instance;
        assert_eq!(instance.name, "Mine", "{wrong}");
        assert_eq!(instance.options, InstanceOptions::default(), "{wrong}");
    }
    for wrong in [
        "set x --window big",
        "set x --loader rift",
        "set x --world A --server b",
        "play x --demo --password-stdin",
        "play x --demo --offline",
        "play x --demo --account Notch",
        "play x --offline --password-stdin",
    ] {
        assert!(typed(wrong).is_err(), "{wrong}");
    }
}

#[tokio::test]
async fn a_modpack_is_played_with_the_instance_it_is_bound_to() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Mine");
    let made = ctx
        .host
        .create_modpack("Pack".to_string(), "1.21.1".to_string(), ModLoader::Fabric);
    made.await.unwrap();
    let chosen = async |line: &str| {
        let InstanceCommand::Play(args) = typed(line).unwrap() else {
            panic!("{line} plays nothing");
        };
        play::chosen(&args, ctx.host.launcher()).await.unwrap()
    };
    assert_eq!(chosen("play --modpack Pack").await, "Pack");
    text(&ctx, "bind Pack mine").await;
    assert_eq!(chosen("play --modpack Pack").await, id);
    let shown = json(&ctx, "show mine").await;
    assert_eq!(shown["modpack"], "Pack");
    assert_eq!(shown["boundModpacks"][0], "Pack");
    assert_eq!(chosen("play --modpack Pack --new").await, "Pack-2");
    text(&ctx, "unbind Pack").await;
    assert!(json(&ctx, "show mine").await["boundModpacks"].is_null());
    assert_eq!(chosen("play Pack-2 --modpack Pack").await, "Pack-2");
    for wrong in ["play", "play x --new", "play x --modpack y --new"] {
        assert!(typed(wrong).is_err(), "{wrong}");
    }
}

#[tokio::test]
async fn an_instance_can_have_its_own_minecraft_account() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    existing(&ctx, "a");
    let notch = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
    let changed = json(&ctx, &format!("set a --account {notch}")).await;
    assert_eq!(changed["account"], notch);
    // Nobody here is known by a name yet.
    assert!(text(&ctx, "show a").await.contains(notch));
    failure(&ctx, "set a --account Notch").await;
    assert_eq!(json(&ctx, "set a --name b").await["account"], notch);
    assert!(json(&ctx, "set a --account default").await["account"].is_null());
}

#[test]
fn a_missing_password_is_explained_by_what_can_be_typed() {
    let said = |chose_offline| {
        let nobody = MinecraftError::PasswordRequired.into();
        play::in_words(PlayError::Account(nobody), "a", chose_offline).to_string()
    };
    assert!(said(false).contains("pass the password with --password-stdin"));
    assert!(said(true).contains("without --offline"));
}

#[tokio::test]
async fn a_name_that_two_instances_have_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let (first, second) = (existing(&ctx, "Twin!"), existing(&ctx, "Twin!"));
    let refusal = failure(&ctx, "show twin!").await;
    assert!(refusal.contains(&first) && refusal.contains(&second));
    assert!(failure(&ctx, "show nobody").await.contains("nobody"));
}

#[tokio::test]
async fn what_never_ran_has_no_log_and_stops_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Quiet");
    assert_eq!(text(&ctx, &format!("logs {id}")).await, "");
    text(&ctx, &format!("stop {id}")).await;

    let folder = ctx.host.launcher().game_folder(&id).unwrap();
    let world = folder.join("saves/Home");
    std::fs::create_dir_all(&world).unwrap();
    std::fs::write(world.join("level.dat"), "").unwrap();
    let old = folder.join("saves/Old");
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("level.dat_old"), "").unwrap();
    assert!(show::losses(&folder).contains("(Home, Old)"));

    std::fs::remove_dir_all(folder.join("saves")).unwrap();
    std::fs::write(folder.join("saves"), "").unwrap();
    assert!(show::losses(&folder).contains("can't look for them"));
}

#[tokio::test]
async fn an_export_has_what_was_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Isles");
    let game = ctx.host.launcher().game_folder(&id).unwrap();
    for path in [
        "saves/A/level.dat",
        "saves/B/level.dat",
        "screenshots/1.png",
        "backups/automatic/2026-12-31_10-00-00_B.zip",
    ] {
        let path = game.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }
    json(&ctx, &format!("set {id} --env KEY=secret")).await;
    let to = dir.path().join("made/out.zip");
    let export = |parts: &str| format!("export isles -o {} {parts}", to.display());
    let names = || {
        let archive = zip::ZipArchive::new(std::fs::File::open(&to).unwrap()).unwrap();
        let names = archive.file_names().map(|name| name.unwrap().to_string());
        let names = names.filter(|name| name.starts_with(".minecraft"));
        names.collect::<Vec<_>>()
    };

    assert!(
        text(&ctx, &export("--without saves/B"))
            .await
            .contains("out.zip")
    );
    assert_eq!(names(), [".minecraft/saves/A/level.dat"]);
    let line = export("--yes --without worlds --with screenshots");
    text(&ctx, &line).await;
    assert_eq!(names(), [".minecraft/screenshots/1.png"]);

    let line = export("--yes --without worlds --with backups");
    text(&ctx, &line).await;
    let backup = ".minecraft/backups/automatic/2026-12-31_10-00-00_B.zip";
    assert_eq!(names(), [backup]);

    // What another instance has may be left out of this one.
    text(&ctx, &export("--yes --without mods")).await;
    std::fs::remove_file(&to).unwrap();
    let folder = to.parent().unwrap();
    let line = format!("export isles -o {}", folder.display());
    assert!(text(&ctx, &line).await.contains("Isles.zip"));
    assert!(folder.join("Isles.zip").is_file());
    let error = failure(&ctx, &export("--yes --with shaders")).await;
    assert!(error.contains("commands, saves/A"), "{error}");

    let made = json(
        &ctx,
        &format!("import {}", folder.join("Isles.zip").display()),
    )
    .await;
    assert_eq!(
        (&made["name"], &made["minecraftVersion"]),
        (&json!("Isles"), &json!("1.21.1"))
    );
    let game = ctx.host.launcher().game_folder("Isles-2").unwrap();
    assert!(game.join("saves/B/level.dat").is_file());
}

#[tokio::test]
async fn all_instances_move_to_another_folder_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Isles");
    let before = json(&ctx, "folder").await["folder"].clone();
    let to = dir.path().join("elsewhere");
    let line = format!("folder {}", to.display());
    assert!(failure(&ctx, &line).await.contains("--yes"));
    assert_eq!(json(&ctx, "folder").await["folder"], before);

    let moved = json(&ctx, &format!("{line} --yes")).await;
    assert_eq!(moved["folder"], to.to_str().unwrap());
    assert!(to.join(&id).is_dir());
    assert!(text(&ctx, "show isles").await.contains("elsewhere"));
    let inside = format!("folder {} --yes", to.join(&id).display());
    failure(&ctx, &inside).await;

    let moved = json(&ctx, "folder --reset --yes").await;
    assert_eq!(moved["folder"], before);
    assert!(typed("folder here --reset").is_err());
}

#[tokio::test]
async fn a_game_can_get_the_fast_card_and_be_looked_into() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Isles");
    let card = || {
        let instance = ctx.host.launcher().get(&id).unwrap().instance;
        instance.options.graphics_card
    };
    json(&ctx, "set isles --graphics-card fast").await;
    assert_eq!(card(), Some(quadrant_core::models::GraphicsCard::Fast));
    json(&ctx, "set isles --unset graphics-card").await;
    assert_eq!(card(), None);
    assert!(typed("set isles --graphics-card second").is_err());

    assert!(text(&ctx, "recordings isles").await.contains("--record"));
    let failed = failure(&ctx, "profile isles visualvm").await;
    assert!(failed.contains("errorProfilerMissing"), "{failed}");
    assert!(typed("profile isles word").is_err());
}

#[tokio::test]
async fn logs_are_listed_searched_and_explained() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Isles");
    assert!(
        text(&ctx, &format!("logs {id} --list"))
            .await
            .contains("No logs yet")
    );
    assert!(
        failure(&ctx, &format!("crash {id}"))
            .await
            .contains("no logs yet")
    );

    let folder = ctx.host.launcher().game_folder(&id).unwrap();
    std::fs::create_dir_all(folder.join("logs")).unwrap();
    let log = "[10:00:00] [main/INFO]: Starting on 203.0.113.7\n\
        [10:00:01] [main/ERROR]: It broke\n\
        java.lang.OutOfMemoryError: Java heap space\n\
        \tat a.b(C.java:1)\n\
        [10:00:02] [main/INFO]: broke down\n";
    std::fs::write(folder.join("logs/2026-12-30-1.log"), log).unwrap();

    let runs = json(&ctx, &format!("logs {id} --list")).await;
    assert_eq!(runs[0]["name"], "2026-12-30-1.log");
    assert_eq!(runs[0]["kind"], "log");
    let logs = format!("logs {id} --run 2026-12-30-1.log");
    let found = |options: &str| format!("{logs} {options}");
    let errors = json(&ctx, &found("--errors")).await;
    assert_eq!(errors.as_array().unwrap().len(), 3);
    assert_eq!(
        json(&ctx, &found("--search BROKE"))
            .await
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let both = json(&ctx, &found("--search broke --errors")).await;
    assert_eq!(both[0]["text"], "[10:00:01] [main/ERROR]: It broke");
    let last = text(&ctx, &found("-n 1")).await;
    assert_eq!(last.trim_end(), "[10:00:02] [main/INFO]: broke down");
    let missing = failure(&ctx, &format!("logs {id} --run nothing.log")).await;
    assert_eq!(missing, "errorLogMissing");

    // Without a name, it is about the newest there is.
    let why = json(&ctx, &format!("crash {id}")).await;
    assert_eq!(why["run"], "2026-12-30-1.log");
    assert_eq!(why["causes"][0]["kind"], "outOfMemory");
    let why = text(&ctx, &format!("crash {id} --run 2026-12-30-1.log")).await;
    assert!(
        why.contains("out of memory") && why.contains("--max-memory"),
        "{why}"
    );
}

#[tokio::test]
async fn a_log_is_only_shared_after_a_yes() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Isles");
    let folder = ctx.host.launcher().game_folder(&id).unwrap();
    std::fs::create_dir_all(folder.join("logs")).unwrap();
    std::fs::write(folder.join("logs/old.log"), "from 203.0.113.7\n").unwrap();
    let site = httpmock::MockServer::start_async().await;
    unsafe { std::env::set_var("QUADRANT_TEST_MCLOGS_API_BASE", site.base_url()) };
    let taken = site.mock(|when, then| {
        when.method("POST")
            .path("/log")
            .body_includes("from <address>");
        then.status(200)
            .json_body(json!({"success": true, "id": "abc", "token": "secret"}));
    });
    let deleted = site.mock(|when, then| {
        when.method("DELETE")
            .path("/log/abc")
            .header("authorization", "Bearer secret");
        then.status(200).json_body(json!({"success": true}));
    });

    let line = format!("share-log {id} --run old.log");
    let sent = text(&ctx, &format!("{line} --preview")).await;
    assert!(
        sent.contains("from <address>") && !sent.contains("203.0"),
        "{sent}"
    );
    // On a terminal it would wait for an answer.
    if !std::io::stdin().is_terminal() {
        let asked = failure(&ctx, &line).await;
        assert!(
            asked.contains("mclo.gs") && asked.contains("--yes"),
            "{asked}"
        );
    }
    assert_eq!(taken.calls(), 0);

    let link = "https://mclo.gs/abc";
    let shared = text(&ctx, &format!("{line} --yes")).await;
    assert!(shared.starts_with(link), "{shared}");
    assert_eq!(json(&ctx, "shared-logs").await[0]["run"], "old.log");
    assert!(
        !json(&ctx, "shared-logs")
            .await
            .to_string()
            .contains("secret")
    );
    text(&ctx, &format!("unshare-log {link}")).await;
    assert_eq!((taken.calls(), deleted.calls()), (1, 1));
    assert!(
        failure(&ctx, "unshare-log abc")
            .await
            .contains("shared-logs")
    );
}

#[test]
fn each_step_of_a_search_for_a_broken_mod_is_a_command() {
    for right in [
        "find-broken-mod a",
        "find-broken-mod a status",
        "find-broken-mod a start --world Home",
        "find-broken-mod a play --demo --detach",
        "find-broken-mod a answer unsure",
        "find-broken-mod a turn-off sodium.jar",
        "find-broken-mod a other-version",
        "find-broken-mod a stop",
    ] {
        assert!(typed(right).is_ok(), "{right}");
    }
    for wrong in [
        "find-broken-mod",
        "find-broken-mod a answer",
        "find-broken-mod a answer maybe",
        "find-broken-mod a play --world Home",
        "find-broken-mod a play --demo --offline",
    ] {
        assert!(typed(wrong).is_err(), "{wrong}");
    }
}

#[tokio::test]
async fn a_search_for_a_broken_mod_is_begun_read_and_ended() {
    let dir = tempfile::tempdir().unwrap();
    let ctx = Ctx::in_dir(dir.path());
    let id = existing(&ctx, "Mine");
    let line = |step: &str| format!("find-broken-mod {id} {step}");
    assert_eq!(json(&ctx, &line("")).await["state"], "none");
    assert!(
        failure(&ctx, &line("start"))
            .await
            .contains("errorNoModsOn")
    );
    assert!(failure(&ctx, &line("undo")).await.contains("start"));

    let mods = ctx.host.launcher().game_folder(&id).unwrap().join("mods");
    std::fs::create_dir_all(&mods).unwrap();
    for file in ["a.jar", "b.jar"] {
        std::fs::write(mods.join(file), "no jar").unwrap();
    }
    let begun = json(&ctx, &line("start")).await;
    assert_eq!(
        (&begun["state"], &begun["round"]["number"]),
        (&json!("play"), &json!(1))
    );
    assert_eq!(begun["round"]["kind"], "withAll");
    assert_eq!(begun["round"]["mods"].as_array().unwrap().len(), 2);
    assert!(
        text(&ctx, &line("status"))
            .await
            .contains("Round 1, with all mods")
    );
    assert_eq!(json(&ctx, "list").await.as_array().unwrap().len(), 1);
    for (step, says) in [
        ("start", "under way"),
        ("answer yes", "nothing to answer"),
        ("undo", "nothing was answered"),
        ("turn-off", "no mod was found"),
    ] {
        assert!(failure(&ctx, &line(step)).await.contains(says), "{step}");
    }
    text(&ctx, &line("stop")).await;
    assert_eq!(json(&ctx, &line("status")).await["state"], "none");
}
