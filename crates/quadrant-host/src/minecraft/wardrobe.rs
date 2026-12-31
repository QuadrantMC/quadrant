//! What the players of the connected accounts wear, and changing it. Core's
//! `account::minecraft::skins` keeps the skins, `looks` asks Minecraft.

use std::collections::HashMap;

use futures::future::join_all;
use quadrant_core::{
    account::minecraft::{
        ConnectionId, MinecraftError,
        looks::{Look, Mirror},
        skin_image::{CapeImage, Picture},
        skins::{Skin, SkinChange, SkinRef, Skins},
        xbox::MinecraftSession,
    },
    error::ErrorCode,
};
use uuid::Uuid;

use super::{Minecraft, Result};

/// What a player wears, and what they could.
#[derive(Debug, Clone)]
pub struct Wardrobe {
    pub look: Look,
    /// The skin of the library that they wear, unless it is one of the game's.
    pub skin: Option<Skin>,
    /// The pictures of the player's capes, by the capes' ids.
    pub capes: HashMap<String, CapeImage>,
    /// Whether Minecraft asked for a pause, so a change would fail with
    /// [`MinecraftError::TooManyChanges`].
    pub is_paused: bool,
}

/// What to put on. `None` leaves what is worn.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outfit {
    /// A skin of the library.
    pub skin: Option<SkinRef>,
    /// The id of a cape that the player owns, or none.
    pub cape: Option<Option<String>>,
}

impl Minecraft {
    /// The skins kept on this computer.
    pub fn skins(&self) -> &Skins {
        &self.skins
    }

    /// The head of a player as this computer last saw it.
    pub fn head(&self, player: Uuid) -> Option<Picture> {
        Some(self.skins.worn_by(player)?.image.head())
    }

    /// [`Self::head`] of the connected player, whose skin is asked for first.
    /// `None` for one who wears none of their own.
    pub async fn see_head(&self, id: ConnectionId) -> Result<Option<Picture>> {
        let (id, session) = self.session_at(id).await?;
        let sign_in = self.kept.sign_in();
        let look = self.mirror(&session).look().await;
        let skin = self.worn_skin(&self.heed(sign_in, id, look)?).await?;
        Ok(skin.map(|skin| skin.image.head()))
    }

    /// Asks Minecraft what the player wears. A skin that isn't in the library
    /// yet is added to it.
    pub async fn wardrobe(&self, id: ConnectionId) -> Result<Wardrobe> {
        let (id, session) = self.session_at(id).await?;
        let sign_in = self.kept.sign_in();
        let look = self.mirror(&session).look().await;
        self.open_wardrobe(self.heed(sign_in, id, look)?).await
    }

    /// Puts on what of `outfit` the player doesn't wear yet. What they wore is
    /// in the library then. Nothing is tried twice, and once Minecraft says
    /// that there were too many changes, none is sent for some minutes.
    pub async fn wear(&self, id: ConnectionId, outfit: Outfit) -> Result<Wardrobe> {
        self.change_look(id, async |mirror, mut look| {
            let player = look.profile.uuid;
            let is_theirs = |id: &String| look.capes.iter().any(|cape| cape.id == *id);
            if !outfit.cape.iter().flatten().all(is_theirs) {
                return Err(anyhow::Error::from(ErrorCode::InvalidRequest).into());
            }
            let worn = self.worn_skin(&look).await?;
            let chosen = match outfit.skin {
                Some(seen) => Some(self.library(move |skins| skins.get(&seen)).await?),
                None => None,
            };
            if let Some(chosen) = &chosen {
                let is_worn = worn.is_some_and(|worn| worn.image == chosen.image)
                    && look.skin.as_ref().map(|skin| skin.model) == Some(chosen.model);
                if !is_worn {
                    look = mirror.wear_skin(&chosen.image, chosen.model).await?;
                    if let Some(worn) = look.skin.clone() {
                        let chosen = chosen.clone();
                        self.library(move |skins| skins.saw(player, &worn, &chosen.image))
                            .await?;
                    }
                }
            }
            if let Some(cape) = outfit.cape {
                if look.cape().map(|worn| &worn.id) != cape.as_ref() {
                    look = mirror.wear_cape(cape.as_deref()).await?;
                }
                if let Some(chosen) = chosen {
                    let change = SkinChange {
                        cape: Some(cape),
                        ..SkinChange::default()
                    };
                    let noted = self.library(move |skins| skins.change(&chosen.as_seen(), change));
                    // The player wears both, whatever became of the file.
                    if let Err(error) = noted.await {
                        log::warn!("Couldn't note the cape that a skin is worn with: {error}");
                    }
                }
            }
            Ok(look)
        })
        .await
    }

    /// Goes back to the skin that the game gives the player.
    pub async fn take_off_skin(&self, id: ConnectionId) -> Result<Wardrobe> {
        self.change_look(id, async |mirror, look| {
            self.worn_skin(&look).await?;
            mirror.take_off_skin().await
        })
        .await
    }

    async fn change_look(
        &self,
        id: ConnectionId,
        change: impl AsyncFnOnce(&Mirror<'_>, Look) -> Result<Look>,
    ) -> Result<Wardrobe> {
        let (id, session) = self.session_at(id).await?;
        let sign_in = self.kept.sign_in();
        let player = session.profile.uuid;
        let _changing = self.skins.start_changing()?;
        if self.skins.is_paused(player) {
            return Err(MinecraftError::TooManyChanges);
        }
        let mirror = self.mirror(&session);
        let changed = async { change(&mirror, mirror.look().await?).await };
        match self.heed(sign_in, id, changed.await) {
            Ok(look) => self.open_wardrobe(look).await,
            Err(MinecraftError::Failed(error))
                if error.downcast_ref() == Some(&ErrorCode::RateLimited) =>
            {
                log::warn!("Leaving Minecraft alone with changes for a while: {error:#}");
                self.library(move |skins| skins.pause(player)).await?;
                Err(MinecraftError::TooManyChanges)
            }
            Err(error) => Err(error),
        }
    }

    fn mirror<'a>(&'a self, session: &'a MinecraftSession) -> Mirror<'a> {
        Mirror {
            session,
            user_agent: &self.user_agent,
        }
    }

    async fn open_wardrobe(&self, look: Look) -> Result<Wardrobe> {
        let skin = self.worn_skin(&look).await?;
        let pictures = look.capes.iter().map(async |cape| {
            let picture = cape.texture.as_ref()?.cape().await;
            let picture = picture
                .inspect_err(|error| log::warn!("Couldn't get the picture of a cape: {error}"))
                .ok()?;
            Some((cape.id.clone(), picture))
        });
        let capes = join_all(pictures).await.into_iter().flatten().collect();
        Ok(Wardrobe {
            is_paused: self.skins.is_paused(look.profile.uuid),
            look,
            skin,
            capes,
        })
    }

    /// The skin of `look`, which is in the library afterwards.
    async fn worn_skin(&self, look: &Look) -> Result<Option<Skin>> {
        let player = look.profile.uuid;
        let Some(worn) = look.skin.clone() else {
            self.library(move |skins| skins.saw_nothing(player)).await?;
            return Ok(None);
        };
        let known = {
            let worn = worn.clone();
            self.library(move |skins| Ok(skins.known(player, &worn)))
        };
        if let Some(known) = known.await? {
            return Ok(Some(known));
        }
        let image = worn.texture.skin().await?;
        let skin = self.library(move |skins| skins.saw(player, &worn, &image));
        Ok(Some(skin.await?))
    }

    /// Has what the player wears in the library, and so their head for the list
    /// of accounts. It is only a picture, so failing at it is no failure.
    pub(super) async fn keep_skin(&self, session: &MinecraftSession) {
        let kept = async {
            let look = self.mirror(session).look().await?;
            self.worn_skin(&look).await
        };
        if let Err(error) = kept.await {
            log::warn!("Couldn't see what a player wears: {error}");
        }
    }

    /// Works on the library away from the async workers.
    async fn library<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Skins) -> quadrant_core::Result<T> + Send + 'static,
    ) -> Result<T> {
        let skins = self.skins.clone();
        let done = tokio::task::spawn_blocking(move || work(&skins)).await;
        Ok(done.map_err(anyhow::Error::from)??)
    }
}
