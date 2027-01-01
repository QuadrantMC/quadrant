//! What the new files need, and who is asked for it.

use super::*;

#[tokio::test]
async fn what_the_new_files_need_is_looked_for_too() {
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[
            (
                "iris",
                &[("iris-new", "1.21.1", "release", &["sodium", "gone"])],
            ),
            ("sodium", &[("sodium-new", "1.21.1", "release", &[])]),
            ("menu", &[("menu-new", "1.21.1", "release", &["down"])]),
            ("gone", &[("gone-old", "1.20.1", "release", &[])]),
            ("down", &[]),
        ],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![entry("iris"), entry("menu")], &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let plan = plan_move(&pack, &target(), None, &only_modrinth())
        .await
        .unwrap();
    let needed: Vec<_> = plan.needed.iter().map(|it| &*it.details.name).collect();
    assert_eq!(needed, ["SODIUM"]);
    let missing: Vec<_> = plan
        .missing
        .iter()
        .map(|it| (&*it.name, &*it.needed_by[0]))
        .collect();
    assert_eq!(missing, [("GONE", "IRIS")]);
    assert_eq!(plan.unchecked, ["MENU"]);
    assert!(plan.is_incomplete());
}

#[test]
fn the_first_neoforge_takes_the_mods_of_forge() {
    let on = |minecraft: &str, loader| MoveTarget {
        minecraft: minecraft.into(),
        loader,
    };
    use ModLoader::{Fabric, Forge, NeoForge, Quilt};
    assert_eq!(on("1.20.1", NeoForge).loaders(), [NeoForge, Forge]);
    assert_eq!(on("1.20.2", NeoForge).loaders(), [NeoForge]);
    assert_eq!(on("1.20.1", Forge).loaders(), [Forge]);
    assert_eq!(on("1.20.1", Quilt).loaders(), [Quilt, Fabric]);
}

#[tokio::test]
async fn a_needed_mod_that_is_off_is_named_and_stays_off() {
    let _guard = set_cache_dir();
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[
            ("iris", &[("iris-new", "1.21.1", "release", &["sodium"])]),
            ("sodium", &[("sodium-new", "1.21.1", "release", &[])]),
        ],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    let files = [("iris-old.jar", ""), ("sodium-old.jar.disabled", "")];
    seed_pack(&mc_folder, vec![entry("iris"), entry("sodium")], &files);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let plan = plan_move(&pack, &target(), None, &only_modrinth()).await;
    let plan = plan.unwrap();
    assert!(plan.needed.is_empty() && plan.missing.is_empty());
    let off: Vec<_> = plan.needed_off.iter().collect();
    assert_eq!((&*off[0].name, &*off[0].because_of[0]), ("SODIUM", "IRIS"));
    assert_eq!(off.len(), 1);
    let (settings, events) = (only_modrinth(), CollectingEvents::default());
    move_modpack(&pack, &plan, "beta", WithoutFile::Off, &settings, &events)
        .await
        .unwrap();
    assert!(
        mc_folder
            .join("modpacks/beta/sodium-new.jar.disabled")
            .is_file()
    );
}

/// Each of twenty mods needs a library of its own. Most of these can't be asked
/// for at first.
#[tokio::test]
async fn what_was_answered_is_not_asked_again() {
    let server = ProviderServer::start().await;
    let names: Vec<_> = (0..20).map(|it| format!("m{it}")).collect();
    let libs: Vec<_> = (0..20).map(|it| format!("lib{it}")).collect();
    let news: Vec<_> = names.iter().map(|it| format!("{it}-new")).collect();
    let needs: Vec<_> = libs.iter().map(|lib| [lib.as_str()]).collect();
    let mods: Vec<[(&str, &str, &str, &[&str]); 1]> = news
        .iter()
        .zip(&needs)
        .map(|(new, needs)| [(new.as_str(), "1.21.1", "release", &needs[..])])
        .collect();
    let good: Files = &[("lib-new", "1.21.1", "release", &[])];
    let mut all: Vec<(&str, Files)> = Vec::new();
    for (name, files) in names.iter().zip(&mods) {
        all.push((name, files));
    }
    for (at, lib) in libs.iter().enumerate() {
        all.push((lib, if at == 0 { good } else { &[] }));
    }
    let asked = serve(&server, &all);
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, names.iter().map(|it| entry(it)).collect(), &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let plan = plan_move(&pack, &target(), None, &only_modrinth()).await;
    let plan = plan.unwrap();
    assert_eq!(plan.unchecked.len(), 19);
    assert_eq!(plan.needed.len(), 1);
    let calls = || -> Vec<_> { asked.iter().map(httpmock::Mock::calls).collect() };
    assert_eq!(calls(), [1; 40]);

    let again = plan_move(&pack, &target(), Some(&plan), &only_modrinth()).await;
    let again = again.unwrap();
    assert_eq!(again.unchecked.len(), 19);
    assert_eq!(fates(&again), fates(&plan));
    assert_eq!(calls(), [[1; 21].as_slice(), &[2; 19]].concat());

    // What was decided about a mod since is looked at again.
    let prereleases = RulesChange {
        prereleases: Some(PrereleaseChoice::Always),
        ..RulesChange::default()
    };
    set_rules(&pack, &[PackItem::of(&entry("m3"))], prereleases).unwrap();
    plan_move(&pack, &target(), Some(&again), &only_modrinth())
        .await
        .unwrap();
    assert_eq!((asked[3].calls(), asked[4].calls()), (2, 1));
    let other = MoveTarget {
        minecraft: "1.20.1".into(),
        ..target()
    };
    let other = plan_move(&pack, &other, Some(&again), &only_modrinth()).await;
    assert!(
        fates(&other.unwrap())
            .iter()
            .all(|(_, it)| *it == Fate::NotYet)
    );
}

#[tokio::test]
async fn a_provider_that_is_asked_too_much_gets_a_pause() {
    let server = ProviderServer::start().await;
    let times = std::sync::atomic::AtomicUsize::new(0);
    let asked = server.mock(move |when, then| {
        when.path("/v2/project/iris/version");
        then.respond_with(move |_| {
            let is_first = times.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
            httpmock::HttpMockResponse::builder()
                .status(if is_first { 429 } else { 200 })
                .header("content-type", "application/json")
                .body("[]")
                .build()
        });
    });
    let (_dir, mc_folder) = setup_mc_folder();
    seed_pack(&mc_folder, vec![entry("iris")], &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let plan = plan_move(&pack, &target(), None, &only_modrinth()).await;
    assert_eq!(fates(&plan.unwrap()), [("IRIS", Fate::NotYet)]);
    assert_eq!(asked.calls(), 2);
}

#[tokio::test]
async fn quilts_own_api_brings_the_one_of_fabric() {
    let server = ProviderServer::start().await;
    serve(
        &server,
        &[
            (
                "iris",
                &[("iris-new", "1.21.1", "release", &["fabric-api"])],
            ),
            ("qsl", &[("qsl-new", "1.21.1", "release", &[])]),
            (
                "fabric-api",
                &[("fabric-api-new", "1.21.1", "release", &[])],
            ),
        ],
    );
    let (_dir, mc_folder) = setup_mc_folder();
    let quilted = InstalledMod {
        slug: "qsl".into(),
        ..entry("qsl")
    };
    seed_pack(&mc_folder, vec![entry("iris"), quilted], &[]);
    let pack = PackDir::open(&mc_folder, "alpha").unwrap();
    let plan = plan_move(&pack, &target(), None, &only_modrinth()).await;
    let plan = plan.unwrap();
    let needed: Vec<_> = plan.needed.iter().map(|it| &*it.details.name).collect();
    assert!(needed.is_empty(), "{needed:?}");
    assert!(plan.missing.is_empty() && plan.unchecked.is_empty());
}
