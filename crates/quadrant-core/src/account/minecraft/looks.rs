//! How a player looks to others: the skin and the cape they wear, and changing
//! them. The user's computer asks Minecraft's services for it, never the
//! Quadrant API.
//!
//! Minecraft is said to lock accounts for a while whose changes it had to
//! refuse again and again. So nothing here asks twice for a change.

use anyhow::anyhow;
use once_cell::sync::Lazy;
use reqwest::{Client, Method, Response, StatusCode, redirect::Policy};
use serde::Deserialize;
use serde_json::json;
use url::Url;
use uuid::Uuid;

use super::{
    MinecraftError,
    skin_image::{CapeImage, MAX_FILE, SkinImage, SkinModel},
    xbox::{MinecraftSession, Profile, answer, minecraft_url, refused, test_base, unreadable},
};
use crate::{account::client::HTTP_CLIENT, error::ErrorCode, http::shared_client_builder};

type Result<T> = std::result::Result<T, MinecraftError>;

const PROFILE: &str = "/minecraft/profile";
const SKINS: &str = "/minecraft/profile/skins";
const WORN_SKIN: &str = "/minecraft/profile/skins/active";
const WORN_CAPE: &str = "/minecraft/profile/capes/active";
/// Has the pictures of all skins and capes, and what is asked of it says
/// nothing of who asks.
const TEXTURES: &str = "textures.minecraft.net";

/// Goes only where it is sent, since the address comes from an answer.
static TEXTURE_CLIENT: Lazy<Client> = Lazy::new(|| {
    shared_client_builder()
        .redirect(Policy::none())
        .build()
        .expect("failed to build the HTTP client for skins")
});

/// Where the picture of a skin or a cape is. Its last part names what is in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture(Url);

impl Texture {
    /// Takes only an address among Minecraft's own pictures.
    pub fn at(address: &str) -> Option<Self> {
        let mut url = Url::parse(address).ok()?;
        if let Some(base) = test_base()
            && address.starts_with(&base)
        {
            return Some(Self(url));
        }
        let is_theirs = matches!(url.scheme(), "http" | "https")
            && url.host_str() == Some(TEXTURES)
            && url.port().is_none()
            && url.path().starts_with("/texture/");
        // Minecraft's services still write `http`.
        (is_theirs && url.set_scheme("https").is_ok()).then_some(Self(url))
    }

    /// The same for the same picture.
    pub fn name(&self) -> &str {
        self.0.path().rsplit('/').next().unwrap_or_default()
    }

    pub async fn skin(&self) -> Result<SkinImage> {
        Ok(SkinImage::read(&self.file().await?)?)
    }

    pub async fn cape(&self) -> Result<CapeImage> {
        Ok(CapeImage::read(&self.file().await?)?)
    }

    async fn file(&self) -> Result<Vec<u8>> {
        let mut response = TEXTURE_CLIENT.get(self.0.clone()).send().await?;
        if !response.status().is_success() {
            return Err(match refused(self.0.path(), response.status(), None) {
                // Nobody is asked for here, so it isn't about the account.
                MinecraftError::Refused(said) => {
                    anyhow!(said).context(ErrorCode::BadResponse).into()
                }
                error => error,
            });
        }
        let mut file = Vec::new();
        while let Some(part) = response.chunk().await? {
            if file.len() + part.len() > MAX_FILE {
                return Err(unreadable(self.0.path()));
            }
            file.extend_from_slice(&part);
        }
        Ok(file)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WornSkin {
    pub texture: Texture,
    pub model: SkinModel,
}

/// One of the capes that the player owns.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cape {
    pub id: String,
    pub name: String,
    pub is_worn: bool,
    pub texture: Option<Texture>,
}

/// What Minecraft says of a player's looks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Look {
    pub profile: Profile,
    /// `None` for one of the game's own skins, where Minecraft names none.
    pub skin: Option<WornSkin>,
    pub capes: Vec<Cape>,
}

impl Look {
    pub fn cape(&self) -> Option<&Cape> {
        self.capes.iter().find(|cape| cape.is_worn)
    }
}

#[derive(Deserialize)]
struct Answer {
    id: String,
    name: String,
    #[serde(default)]
    skins: Vec<AnsweredSkin>,
    #[serde(default)]
    capes: Vec<AnsweredCape>,
}

#[derive(Deserialize)]
struct AnsweredSkin {
    state: String,
    url: String,
    #[serde(default)]
    variant: String,
}

#[derive(Deserialize)]
struct AnsweredCape {
    id: String,
    state: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    alias: String,
}

const ACTIVE: &str = "ACTIVE";

impl Answer {
    fn look(self) -> Option<Look> {
        let skin = self.skins.into_iter().find(|skin| skin.state == ACTIVE);
        let capes = self.capes.into_iter().map(|cape| Cape {
            is_worn: cape.state == ACTIVE,
            texture: Texture::at(&cape.url),
            name: if cape.alias.is_empty() {
                cape.id.clone()
            } else {
                cape.alias
            },
            id: cape.id,
        });
        Some(Look {
            profile: Profile {
                uuid: Uuid::parse_str(&self.id).ok()?,
                name: self.name,
            },
            skin: skin.and_then(|skin| {
                let is_slim = skin.variant.eq_ignore_ascii_case(SkinModel::Slim.name());
                Some(WornSkin {
                    texture: Texture::at(&skin.url)?,
                    model: if is_slim {
                        SkinModel::Slim
                    } else {
                        SkinModel::Classic
                    },
                })
            }),
            capes: capes.collect(),
        })
    }
}

/// Asks Minecraft as the player of a session.
pub struct Mirror<'a> {
    pub session: &'a MinecraftSession,
    pub user_agent: &'a str,
}

impl Mirror<'_> {
    pub async fn look(&self) -> Result<Look> {
        look_of(self.ask(Method::GET, PROFILE, None).await?).await
    }

    /// Puts on a skin and returns the look it makes.
    pub async fn wear_skin(&self, skin: &SkinImage, model: SkinModel) -> Result<Look> {
        let form = Form::new(skin.to_png()?, model);
        self.changed(self.ask(Method::POST, SKINS, Some(form)).await?)
            .await
    }

    /// Goes back to the skin that the game gives the player.
    pub async fn take_off_skin(&self) -> Result<Look> {
        self.changed(self.ask(Method::DELETE, WORN_SKIN, None).await?)
            .await
    }

    /// Shows the cape with this id, or none.
    pub async fn wear_cape(&self, cape: Option<&str>) -> Result<Look> {
        let response = match cape {
            Some(id) => {
                let body = Form {
                    content_type: "application/json".to_string(),
                    body: json!({ "capeId": id }).to_string().into_bytes(),
                };
                self.ask(Method::PUT, WORN_CAPE, Some(body)).await?
            }
            None => self.ask(Method::DELETE, WORN_CAPE, None).await?,
        };
        self.changed(response).await
    }

    /// The new look out of the answer to a change that worked. Where that
    /// doesn't say, it is asked for, which changes nothing.
    async fn changed(&self, response: Response) -> Result<Look> {
        let status = response.status();
        if !status.is_success() {
            return Err(refused(response.url().path(), status, None));
        }
        match look_of(response).await {
            Ok(look) => Ok(look),
            Err(_) => self.look().await,
        }
    }

    async fn ask(&self, method: Method, path: &str, body: Option<Form>) -> Result<Response> {
        let mut request = HTTP_CLIENT
            .request(method, minecraft_url(path))
            .header("User-Agent", self.user_agent)
            .bearer_auth(self.session.access_token.expose());
        if let Some(Form { content_type, body }) = body {
            request = request.header("Content-Type", content_type).body(body);
        }
        Ok(request.send().await?)
    }
}

async fn look_of(response: Response) -> Result<Look> {
    if response.status() == StatusCode::NOT_FOUND {
        return Err(MinecraftError::NoMinecraft);
    }
    let said: Answer = answer(response).await?;
    said.look().ok_or_else(|| unreadable(PROFILE))
}

struct Form {
    content_type: String,
    body: Vec<u8>,
}

impl Form {
    /// A skin as `multipart/form-data`.
    fn new(png: Vec<u8>, model: SkinModel) -> Self {
        // Too long to be in the picture by chance.
        let boundary = format!("quadrant-{}", Uuid::new_v4().simple());
        let model = model.name();
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"variant\"\r\n\r\n{model}\r\n\
             --{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"skin.png\"\r\n\
             Content-Type: image/png\r\n\r\n"
        )
        .into_bytes();
        body.extend(png);
        body.extend(format!("\r\n--{boundary}--\r\n").into_bytes());
        Self {
            content_type: format!("multipart/form-data; boundary={boundary}"),
            body,
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use httpmock::Method::{DELETE, GET, POST, PUT};

    use super::{super::secret::Secret, super::skin_image::tests::png, *};
    use crate::{account::client::testing::Api, error::user_facing};

    const TEST_BASE: &str = "QUADRANT_TEST_MINECRAFT_API_BASE";

    /// Minecraft's services and pictures in one server.
    struct Services(Api);

    impl Services {
        fn start() -> Self {
            let api = Api::start();
            unsafe { std::env::set_var(TEST_BASE, api.base_url()) };
            Self(api)
        }
    }

    impl Drop for Services {
        fn drop(&mut self) {
            unsafe { std::env::remove_var(TEST_BASE) };
        }
    }

    fn session() -> MinecraftSession {
        MinecraftSession {
            access_token: Secret::new("minecraft-token".into()),
            profile: Profile {
                uuid: Uuid::nil(),
                name: "Notch".into(),
            },
            expires_at: Utc::now(),
        }
    }

    fn profile() -> serde_json::Value {
        json!({
            "id": "069a79f444e94726a5befca90e38aaf5",
            "name": "Notch",
            "skins": [
                { "id": "1", "state": "INACTIVE", "variant": "CLASSIC",
                  "url": "http://textures.minecraft.net/texture/old" },
                { "id": "2", "state": "ACTIVE", "variant": "SLIM",
                  "url": "http://textures.minecraft.net/texture/worn" },
            ],
            "capes": [
                { "id": "c1", "state": "INACTIVE", "alias": "Migrator",
                  "url": "http://textures.minecraft.net/texture/cape" },
                { "id": "c2", "state": "ACTIVE", "url": "http://example.com/texture/cape" },
            ],
            "profileActions": {},
        })
    }

    #[tokio::test]
    async fn a_look_has_the_worn_skin_and_every_cape() {
        let services = Services::start();
        services.0.mock(|when, then| {
            when.method(GET)
                .path(PROFILE)
                .header("authorization", "Bearer minecraft-token");
            then.status(200).json_body(profile());
        });
        let session = session();
        let mirror = Mirror {
            session: &session,
            user_agent: "test-agent",
        };
        let look = mirror.look().await.unwrap();
        assert_eq!(look.profile.name, "Notch");
        let skin = look.skin.as_ref().unwrap();
        assert_eq!(skin.model, SkinModel::Slim);
        assert_eq!(skin.texture.name(), "worn");
        assert_eq!(
            skin.texture.0.as_str(),
            "https://textures.minecraft.net/texture/worn"
        );
        assert_eq!(look.capes[0].name, "Migrator");
        let worn = look.cape().unwrap();
        assert_eq!((worn.id.as_str(), worn.name.as_str()), ("c2", "c2"));
        assert_eq!(worn.texture, None, "it isn't at Minecraft's");
    }

    #[test]
    fn a_picture_comes_only_from_minecrafts_own() {
        for address in [
            "https://textures.minecraft.net.example.com/texture/a",
            "https://example.com/texture/a",
            "https://textures.minecraft.net:8443/texture/a",
            "https://textures.minecraft.net/other/a",
            "file:///texture/a",
            "",
        ] {
            assert_eq!(Texture::at(address), None, "{address}");
        }
    }

    #[tokio::test]
    async fn a_change_is_sent_once_and_answers_with_the_new_look() {
        let services = Services::start();
        let session = session();
        let mirror = Mirror {
            session: &session,
            user_agent: "test-agent",
        };
        let skin = SkinImage::read(&png(64, 64, |_, _| [1, 2, 3, 255])).unwrap();
        let upload = services.0.mock(|when, then| {
            when.method(POST)
                .path(SKINS)
                .header_includes("content-type", "multipart/form-data; boundary=quadrant-")
                .body_includes("name=\"variant\"\r\n\r\nslim\r\n")
                .body_includes("name=\"file\"; filename=\"skin.png\"");
            then.status(200).json_body(profile());
        });
        let look = mirror.wear_skin(&skin, SkinModel::Slim).await.unwrap();
        assert_eq!(look.skin.unwrap().texture.name(), "worn");
        upload.assert();

        let cape = services.0.mock(|when, then| {
            when.method(PUT)
                .path(WORN_CAPE)
                .json_body(json!({ "capeId": "c1" }));
            then.status(200).json_body(profile());
        });
        mirror.wear_cape(Some("c1")).await.unwrap();
        cape.assert();

        // One that says nothing is followed by a question, not by the change.
        let read = services.0.mock(|when, then| {
            when.method(GET).path(PROFILE);
            then.status(200).json_body(profile());
        });
        for path in [WORN_SKIN, WORN_CAPE] {
            services.0.mock(|when, then| {
                when.method(DELETE).path(path);
                then.status(204);
            });
        }
        mirror.take_off_skin().await.unwrap();
        mirror.wear_cape(None).await.unwrap();
        assert_eq!(read.calls(), 2);
    }

    #[tokio::test]
    async fn a_refused_change_isnt_asked_for_again() {
        let services = Services::start();
        let refusal = services.0.mock(|when, then| {
            when.method(POST).path(SKINS);
            then.status(429);
        });
        let session = session();
        let mirror = Mirror {
            session: &session,
            user_agent: "test-agent",
        };
        let skin = SkinImage::read(&png(64, 64, |_, _| [1, 2, 3, 255])).unwrap();
        let error = mirror
            .wear_skin(&skin, SkinModel::Classic)
            .await
            .unwrap_err();
        refusal.assert();
        let MinecraftError::Failed(error) = error else {
            panic!("{error:?}");
        };
        assert_eq!(error.downcast_ref(), Some(&ErrorCode::RateLimited));
        assert_eq!(user_facing(error).to_string(), "errorRateLimited");
    }

    #[tokio::test]
    async fn a_picture_is_bounded_and_read_from_where_it_was_said_to_be() {
        let services = Services::start();
        let base = services.0.base_url();
        let file = png(64, 64, |_, _| [1, 2, 3, 255]);
        services.0.mock(|when, then| {
            when.path("/texture/skin");
            then.status(200).body(&file);
        });
        services.0.mock(|when, then| {
            when.path("/texture/huge");
            then.status(200).body(vec![0; MAX_FILE + 1]);
        });
        services.0.mock(|when, then| {
            when.path("/texture/elsewhere");
            then.status(302)
                .header("location", format!("{base}/texture/skin"));
        });
        let at = |name: &str| Texture::at(&format!("{base}/texture/{name}")).unwrap();
        assert_eq!(
            at("skin").skin().await.unwrap(),
            SkinImage::read(&file).unwrap()
        );
        assert!(at("huge").skin().await.is_err());
        assert!(at("elsewhere").skin().await.is_err());
        let gone = at("gone").skin().await.unwrap_err();
        let MinecraftError::Failed(error) = gone else {
            panic!("a picture is nobody's account: {gone:?}");
        };
        assert_eq!(user_facing(error).to_string(), "errorBadResponse");
    }
}
