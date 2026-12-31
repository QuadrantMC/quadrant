//! Skins and capes.

use quadrant_core::account::minecraft::{
    cloud_skins::SkinId,
    skin_image::{SkinImage, SkinModel},
    skins::{Skin, SkinRef},
};

use super::*;
use crate::testing::{Looks, skin, uuid};

const UPLOAD: &str = "POST /minecraft/profile/skins";

/// Notch, who wears `worn` and owns two capes.
async fn dressed(worn: Option<u8>) -> Setup {
    let setup = Setup::new();
    let looks = Looks {
        skin: worn.map(|shade| (skin(shade), "SLIM")),
        capes: vec!["migrator", "vanilla"],
        cape: Some("migrator".to_string()),
    };
    setup.fake.cloud().looks.insert("Notch", looks);
    connect(setup.minecraft(), None).await.unwrap();
    setup
}

impl Setup {
    fn add(&self, shade: u8) -> Skin {
        let image = SkinImage::read(&skin(shade)).unwrap();
        let skins = self.minecraft().skins();
        skins.add("Mine", &image, Some(SkinModel::Classic)).unwrap()
    }

    fn looks(&self) -> Looks {
        self.fake.cloud().looks["Notch"].clone()
    }

    fn changes(&self) -> Vec<String> {
        std::mem::take(&mut self.fake.cloud().changes)
    }
}

fn wearing(skin: &Skin) -> Outfit {
    Outfit {
        skin: Some(skin.as_seen()),
        cape: None,
    }
}

#[tokio::test]
async fn what_a_player_wears_is_kept_when_they_are_connected() {
    let setup = dressed(Some(1)).await;
    let minecraft = setup.minecraft();
    let kept = minecraft.skins().list().unwrap();
    assert_eq!(kept.len(), 1);
    assert!(!kept[0].name().contains("Notch"), "it can be hidden");
    assert_eq!(kept[0].model, SkinModel::Slim, "as it is worn");
    let head = minecraft.head(uuid(NOTCH)).unwrap();
    assert_eq!(head.pixels[..4], [1, 0, 0, 255]);
    assert!(minecraft.head(uuid(JEB)).is_none());

    let wardrobe = minecraft.wardrobe(setup.id()).await.unwrap();
    assert_eq!(wardrobe.skin.unwrap().file, kept[0].file);
    assert_eq!(wardrobe.look.skin.unwrap().model, SkinModel::Slim);
    assert_eq!(wardrobe.look.capes.len(), 2);
    assert_eq!(wardrobe.capes.len(), 2, "with their pictures");
    assert!(!wardrobe.is_paused);
    assert!(setup.changes().is_empty());
}

#[tokio::test]
async fn a_player_connected_elsewhere_is_seen_when_their_head_is_asked_for() {
    let setup = dressed(Some(1)).await;
    let minecraft = setup.minecraft();
    let player = uuid(NOTCH);
    let seen = minecraft.head(player);
    // As on a computer that has never met them.
    minecraft.skins().forget_players().unwrap();
    assert!(minecraft.head(player).is_none());
    assert_eq!(minecraft.see_head(setup.id()).await.unwrap(), seen);
    assert_eq!(minecraft.head(player), seen, "it is kept");
}

#[tokio::test]
async fn a_player_without_a_skin_of_their_own_has_no_head_to_show() {
    let setup = dressed(None).await;
    let head = setup.minecraft().see_head(setup.id()).await.unwrap();
    assert_eq!(head, None);
}

#[tokio::test]
async fn an_outfit_changes_only_what_is_different() {
    let setup = dressed(Some(1)).await;
    let minecraft = setup.minecraft();
    let mine = setup.add(2);

    let outfit = Outfit {
        cape: Some(Some("vanilla".to_string())),
        ..wearing(&mine)
    };
    let wardrobe = minecraft.wear(setup.id(), outfit.clone()).await.unwrap();
    assert_eq!(wardrobe.skin.as_ref().unwrap().file, mine.file);
    assert_eq!(wardrobe.look.cape().unwrap().id, "vanilla");
    assert_eq!(
        setup.changes(),
        [UPLOAD, "PUT /minecraft/profile/capes/active"]
    );
    assert_eq!(setup.looks().skin.unwrap().1, "CLASSIC");
    // The library knows it with its cape from now on.
    let kept = minecraft.skins().get(&mine.as_seen()).unwrap();
    assert_eq!(kept.cape.as_deref(), Some("vanilla"));

    minecraft.wear(setup.id(), outfit).await.unwrap();
    assert!(setup.changes().is_empty(), "they wear it already");

    let no_cape = Outfit {
        skin: None,
        cape: Some(None),
    };
    minecraft.wear(setup.id(), no_cape).await.unwrap();
    assert_eq!(setup.changes(), ["DELETE /minecraft/profile/capes/active"]);
    assert_eq!(setup.looks().cape, None);
}

#[tokio::test]
async fn a_skin_that_was_put_on_elsewhere_isnt_lost() {
    let setup = dressed(None).await;
    let minecraft = setup.minecraft();
    let mine = setup.add(2);
    // Put on at minecraft.net.
    let theirs = SkinImage::read(&skin(3)).unwrap();
    let set = |looks: &mut Looks| looks.skin = Some((skin(3), "CLASSIC"));
    set(setup.fake.cloud().looks.get_mut("Notch").unwrap());

    minecraft.wear(setup.id(), wearing(&mine)).await.unwrap();

    let kept = minecraft.skins().list().unwrap();
    assert!(kept.iter().any(|skin| skin.image == theirs));
    assert_eq!(kept.len(), 2);

    let wardrobe = minecraft.take_off_skin(setup.id()).await.unwrap();
    assert!(wardrobe.skin.is_none() && setup.looks().skin.is_none());
    assert!(minecraft.head(uuid(NOTCH)).is_none());
    assert_eq!(minecraft.skins().list().unwrap().len(), 2);
}

#[tokio::test]
async fn a_worn_skin_that_was_edited_can_be_put_on() {
    let setup = dressed(Some(1)).await;
    let minecraft = setup.minecraft();
    let worn = minecraft.skins().list().unwrap().remove(0);
    let folder = minecraft.skins().folder().unwrap();
    std::fs::write(folder.join(&worn.file), skin(2)).unwrap();

    let wardrobe = minecraft.wardrobe(setup.id()).await.unwrap();
    assert_ne!(wardrobe.skin.unwrap().file, worn.file);
    minecraft.wear(setup.id(), wearing(&worn)).await.unwrap();
    assert!(setup.changes().is_empty(), "what was seen is worn already");
    let mut listed = minecraft.skins().list().unwrap().into_iter();
    let edited = listed.find(|skin| skin.file == worn.file).unwrap();
    minecraft.wear(setup.id(), wearing(&edited)).await.unwrap();
    assert_eq!(setup.changes(), [UPLOAD]);
    let theirs = SkinImage::read(&skin(1)).unwrap();
    let kept = minecraft.skins().list().unwrap();
    assert!(kept.iter().any(|skin| skin.image == theirs), "it is kept");
}

#[tokio::test]
async fn a_skin_that_cant_be_kept_isnt_replaced() {
    let setup = dressed(None).await;
    let minecraft = setup.minecraft();
    let mine = setup.add(2);
    // Its picture is no longer a skin, so it couldn't be saved.
    let set = |looks: &mut Looks| looks.skin = Some((b"\x89PNG".to_vec(), "CLASSIC"));
    set(setup.fake.cloud().looks.get_mut("Notch").unwrap());

    let refused = minecraft.wear(setup.id(), wearing(&mine)).await;
    assert_eq!(code(&refused.unwrap_err()), Some(ErrorCode::NotASkin));
    assert!(setup.changes().is_empty());
}

#[tokio::test]
async fn after_too_many_changes_minecraft_is_left_alone() {
    let setup = dressed(Some(1)).await;
    let mine = setup.add(2);
    setup.fake.cloud().refuses_changes = Some(429);
    let worn = setup.minecraft().wear(setup.id(), wearing(&mine)).await;
    assert!(matches!(worn, Err(MinecraftError::TooManyChanges)));
    assert_eq!(setup.changes(), [UPLOAD], "it isn't tried again");

    setup.fake.cloud().refuses_changes = None;
    // Neither a restart nor signing in again ends the pause.
    let host = setup.fixture.folders.host();
    host.minecraft().skins().forget_players().unwrap();
    let id = setup.id();
    let worn = host.minecraft().wear(id, wearing(&mine)).await;
    assert!(matches!(worn, Err(MinecraftError::TooManyChanges)));
    let taken_off = host.minecraft().take_off_skin(id).await;
    assert!(matches!(taken_off, Err(MinecraftError::TooManyChanges)));
    assert!(setup.changes().is_empty());
    assert!(host.minecraft().wardrobe(id).await.unwrap().is_paused);

    setup.fake.cloud().player = Some(JEB);
    let jeb = connect(host.minecraft(), None).await.unwrap().id;
    let wardrobe = host.minecraft().wear(jeb, wearing(&mine)).await.unwrap();
    assert!(!wardrobe.is_paused, "the pause is Notch's");
}

#[tokio::test]
async fn one_change_is_made_at_a_time() {
    let setup = dressed(Some(1)).await;
    let mine = setup.add(2);
    let minecraft = setup.minecraft();
    let changing = minecraft.skins().start_changing().unwrap();
    let refused = minecraft.wear(setup.id(), wearing(&mine)).await;
    assert_eq!(code(&refused.unwrap_err()), Some(ErrorCode::Busy));
    drop(changing);
    minecraft.wear(setup.id(), wearing(&mine)).await.unwrap();
}

#[tokio::test]
async fn nobody_wears_what_isnt_there() {
    let setup = dressed(Some(1)).await;
    let minecraft = setup.minecraft();
    let wear = async |skin: Option<SkinRef>, cape: Option<&str>| {
        let outfit = Outfit {
            skin,
            cape: cape.map(|cape| Some(cape.to_string())),
        };
        code(&minecraft.wear(setup.id(), outfit).await.unwrap_err())
    };
    let elsewhere = SkinRef {
        file: "../skins/Notch.png".to_string(),
        id: SkinId::of(&SkinImage::read(&skin(9)).unwrap()),
    };
    let missing = wear(Some(elsewhere), None).await;
    assert_eq!(missing, Some(ErrorCode::SkinMissing));
    let mine = setup.add(2);
    for skin in [None, Some(mine.as_seen())] {
        let not_theirs = wear(skin, Some("cape of somebody else")).await;
        assert_eq!(not_theirs, Some(ErrorCode::InvalidRequest));
    }
    assert!(setup.changes().is_empty());
}

#[tokio::test]
async fn signing_out_keeps_the_skins_and_forgets_who_wore_them() {
    let setup = dressed(Some(1)).await;
    let host = &setup.fixture.host;
    host.clear_account_token().await.unwrap();
    assert_eq!(host.minecraft().skins().list().unwrap().len(), 1);
    assert!(host.minecraft().head(uuid(NOTCH)).is_none());
}
