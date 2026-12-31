use super::*;

/// The one the player turned off is still the modpack's, and theirs beside it
/// isn't.
#[test]
fn the_player_has_a_file_beside_the_modpacks_that_is_off() {
    let game = Game::new();
    seed_first(&game);
    game.apply("first");
    let look = |name: &str| game.root().join("resourcepacks").join(name);
    fs::rename(look("Look.zip"), look("Look.zip.disabled")).unwrap();
    game.write("resourcepacks/Look.zip", "the player's");
    game.refresh();
    assert!(look("Look.zip.disabled").exists());
    assert_eq!(
        game.absent().kept_out,
        [FileInPack::read("resourcepacks/Look.zip").unwrap()]
    );
    let of_pack = game
        .game_dir()
        .content_of_modpack(ContentKind::ResourcePack);
    assert!(!of_pack("Look.zip"), "the player can delete their own");
    game.unapply();
    game.has(&[("resourcepacks/Look.zip", "the player's")]);
}

/// Most systems have one file for both names, and there the old name must not
/// be taken back after the new one was put.
#[test]
fn a_file_whose_name_only_changed_its_case_stays() {
    let pack = |game: &Game, name: &str, text: &str| {
        game.pack(
            "first",
            vec![entry(ModType::ResourcePack, "look", name)],
            &[(&format!("resourcepacks/{name}"), text)],
        );
    };
    for text in ["look 1", "look 2"] {
        let before = |game: &Game| {
            pack(game, "Look.zip", "look 1");
            game.apply("first");
            pack(game, "look.zip", text);
        };
        let after = [OWN[0], OWN[1], ("resourcepacks/look.zip", text)];
        survives_every_cut(before, Game::refresh, &after);
    }
}

#[test]
fn what_cant_be_put_there_is_missing_and_comes_later() {
    let game = game_with_own_files();
    // A folder can't be made where a file is.
    game.write("shaderpacks", "in the way");
    for _ in 0..2 {
        game.apply("first");
        let absent = game.absent();
        assert_eq!(
            absent.missing,
            [FileInPack::read("shaderpacks/Glow.zip").unwrap()]
        );
        assert_eq!(absent.kept_out.len(), 1);
    }
    game.has(&PLACED[..4]);
    fs::remove_file(game.root().join("shaderpacks")).unwrap();
    game.refresh();
    game.has(&PLACED);
    assert_eq!(game.absent().missing, []);
}

/// Another program had them open.
#[test]
fn what_a_modpack_left_behind_is_nobodys_and_goes_later() {
    let game = game_with_own_files();
    game.apply("first");
    let mods = game.root().join("mods");
    assert!(!game.game_dir().has_leftovers());
    fs::remove_file(&mods)
        .or_else(|_| fs::remove_dir(&mods))
        .unwrap();
    assert!(game.game_dir().has_leftovers());
    let of_pack = game
        .game_dir()
        .content_of_modpack(ContentKind::ResourcePack);
    assert!(!of_pack("Look.zip"));
    game.refresh();
    game.has(&OWN);
}
