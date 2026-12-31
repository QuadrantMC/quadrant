//! The skins that a Quadrant ID keeps, for every computer and the website. The
//! picture of one never changes and is what it goes by, so the same picture is
//! the same skin wherever it came from. [`super::skins`] brings them in line
//! with the library of this computer.

use anyhow::anyhow;
use reqwest::{Method, RequestBuilder, Response, StatusCode, header::CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{
    ERROR_CODE_HEADER,
    skin_image::{MAX_FILE, SkinImage, SkinModel},
};
use crate::{
    Result,
    account::client::{AccountClient, json, refusal},
    error::ErrorCode,
    ports::SecretStore,
};

const PATH: &str = "quadrant/skins";
/// The longest name the API takes, in characters.
const MAX_NAME: usize = 60;

/// The SHA-512 of a skin's pixels, in lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct SkinId(String);

impl SkinId {
    pub fn of(image: &SkinImage) -> Self {
        Self(image.fingerprint())
    }
}

/// An id becomes part of an address, so nothing else may pass for one.
impl TryFrom<String> for SkinId {
    type Error = &'static str;

    fn try_from(id: String) -> Result<Self, Self::Error> {
        let is_id = id.len() == 128 && id.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'));
        is_id.then_some(Self(id)).ok_or("not the id of a skin")
    }
}

/// A skin that the account keeps.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CloudSkin {
    pub id: SkinId,
    /// Two skins can have the same one, and it can be one that no file can have.
    pub name: String,
    pub model: SkinModel,
}

/// Everything the account keeps, the oldest first.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CloudSkins {
    pub account_id: String,
    /// How many it may have. It can have more, from a time when it might.
    pub limit: usize,
    pub skins: Vec<CloudSkin>,
}

/// `name` as the API takes it: without what it refuses, and not too long.
pub fn name_to_send(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).collect();
    let name: String = name.trim().chars().take(MAX_NAME).collect();
    match name.trim_end() {
        "" => "Skin".to_string(),
        name => name.to_string(),
    }
}

/// Each of these fails with [`ErrorCode::SkinSyncUnavailable`] at an API from
/// before synced skins. `None` means that the account has no such skin, any more.
impl<S: SecretStore> AccountClient<S> {
    pub async fn cloud_skins(&self) -> Result<CloudSkins> {
        let answer = self.skins(Method::GET, "", |request| request).await?;
        json(answer.ok_or(ErrorCode::BadResponse)?).await
    }

    /// The picture, which is the one that the id stands for.
    pub async fn cloud_skin_image(&self, id: &SkinId) -> Result<Option<SkinImage>> {
        let path = format!("/{}", id.0);
        let answer = self.skins(Method::GET, &path, |request| request).await?;
        let Some(mut answer) = answer else {
            return Ok(None);
        };
        let mut file = Vec::new();
        let unexpected =
            || anyhow!("the picture of a synced skin is another").context(ErrorCode::BadResponse);
        while let Some(part) = answer.chunk().await? {
            if file.len() + part.len() > MAX_FILE {
                return Err(unexpected());
            }
            file.extend_from_slice(&part);
        }
        let image = SkinImage::read(&file).map_err(|_| unexpected())?;
        if SkinId::of(&image) != *id {
            return Err(unexpected());
        }
        Ok(Some(image))
    }

    /// Has the account keep `image`, and returns it as the account has it then:
    /// one that it had already keeps its name and model. Fails with
    /// [`ErrorCode::SkinLimitReached`] when it may have no more.
    pub async fn add_cloud_skin(
        &self,
        name: &str,
        model: SkinModel,
        image: &SkinImage,
    ) -> Result<CloudSkin> {
        let png = image.to_png()?;
        let query = [
            ("name", name_to_send(name)),
            ("model", model.name().to_string()),
        ];
        let send = |request: RequestBuilder| {
            let request = request.query(&query).header(CONTENT_TYPE, "image/png");
            request.body(png.clone())
        };
        let answer = self.skins(Method::POST, "", send).await?;
        let added: CloudSkin = json(answer.ok_or(ErrorCode::BadResponse)?).await?;
        if added.id != SkinId::of(image) {
            return Err(anyhow!("another skin was added").context(ErrorCode::BadResponse));
        }
        Ok(added)
    }

    /// Changes what is given of it.
    pub async fn change_cloud_skin(
        &self,
        id: &SkinId,
        name: Option<&str>,
        model: Option<SkinModel>,
    ) -> Result<Option<CloudSkin>> {
        let mut body = Map::new();
        if let Some(name) = name {
            body.insert("name".into(), name_to_send(name).into());
        }
        if let Some(model) = model {
            body.insert("model".into(), model.name().into());
        }
        let body = Value::Object(body);
        let path = format!("/{}", id.0);
        let send = |request: RequestBuilder| request.json(&body);
        match self.skins(Method::PATCH, &path, send).await? {
            Some(answer) => json(answer).await.map(Some),
            None => Ok(None),
        }
    }

    /// The account doesn't have it afterwards. Computers keep their copies.
    pub async fn delete_cloud_skin(&self, id: &SkinId) -> Result<()> {
        let path = format!("/{}", id.0);
        self.skins(Method::DELETE, &path, |request| request).await?;
        Ok(())
    }

    async fn skins(
        &self,
        method: Method,
        path: &str,
        build: impl Fn(RequestBuilder) -> RequestBuilder,
    ) -> Result<Option<Response>> {
        let path = format!("{PATH}{path}");
        let response = self.send(method, &path, build).await?;
        let status = response.status();
        if status.is_success() {
            return Ok(Some(response));
        }
        let header = response.headers().get(ERROR_CODE_HEADER);
        let named = header.and_then(|code| code.to_str().ok().map(str::to_string));
        let body = response.text().await?;
        let code = match (status, named.as_deref()) {
            (_, Some("skin_not_found")) => return Ok(None),
            (_, Some("skin_limit_reached")) => ErrorCode::SkinLimitReached,
            (_, Some("not_a_skin")) => ErrorCode::NotASkin,
            (StatusCode::NOT_FOUND, None) => ErrorCode::SkinSyncUnavailable,
            _ => return Err(refusal(&path, status, &body)),
        };
        Err(refusal(&path, status, &body).context(code))
    }
}

#[cfg(test)]
pub(super) mod tests {
    use httpmock::Method::{DELETE, GET, PATCH, POST};
    use serde_json::json;

    use super::{super::skin_image::tests::png, *};
    use crate::account::client::testing::{Api, MemorySecrets, client};

    pub fn image(red: u8) -> SkinImage {
        SkinImage::read(&png(64, 64, |_, _| [red, 0, 0, 255])).unwrap()
    }

    fn skin(red: u8, name: &str) -> Value {
        json!({
            "id": SkinId::of(&image(red)), "name": name, "model": "slim",
            "created_at": "2026-12-31T00:00:00Z", "updated_at": "2026-12-31T00:00:00Z",
        })
    }

    fn at(id: &SkinId) -> String {
        format!("/quadrant/skins/{}", id.0)
    }

    fn code(error: &anyhow::Error) -> Option<ErrorCode> {
        error.downcast_ref().copied()
    }

    #[test]
    fn an_id_is_what_every_quadrant_makes_of_the_pixels() {
        let is_clear = |x, y| (54..=55).contains(&x) && (20..=31).contains(&y);
        let opaque = |x: u32, y: u32| [x as u8, y as u8, 7, 255];
        let id = |file: Vec<u8>| SkinId::of(&SkinImage::read(&file).unwrap()).0;
        assert_eq!(
            id(png(64, 64, opaque)),
            "02acb49e698fe22bdde7cfa2c65fbed0f7ba55c8f8fb69aa6ef734ec57875c43753b8c620ec0fdcd037b12244243b5b8c1ad70e6d7bd1626ff23b8347d123836"
        );
        let slim = png(64, 64, |x, y| {
            let [red, green, blue, alpha] = opaque(x, y);
            [red, green, blue, if is_clear(x, y) { 0 } else { alpha }]
        });
        assert_eq!(
            SkinImage::read(&slim).unwrap().guessed_model(),
            SkinModel::Slim
        );
        assert_eq!(
            id(slim),
            "fc7c6ad363f2eefec8e7b2d26a15609ec49144e1ca8f367731ad5e2effde6d70a911f7670112fc04ea27ee70878de92bef9f0b69c88a9032cf2ef1d2c1f5e6cf"
        );
        assert_eq!(
            id(png(64, 32, opaque)),
            "33b30a222b1a212c8ec60ba306f94f491bcfbfb495ed60ec110dc6a796feb0bcacbdb4e73a1b4f182f5b207239562cff42465fccd8fe25536e22e3e5be274aa2"
        );
    }

    #[test]
    fn a_name_is_sent_as_the_account_takes_it() {
        let long = format!("{} tail", "ї".repeat(59));
        for (name, sent) in [
            ("Autumn", "Autumn"),
            (" two  words ", "two  words"),
            ("tab\there\u{7f}", "tabhere"),
            (long.as_str(), &"ї".repeat(59)),
            ("\n", "Skin"),
            ("", "Skin"),
        ] {
            assert_eq!(name_to_send(name), sent, "{name:?}");
        }
    }

    #[tokio::test]
    async fn the_accounts_skins_are_read_in_their_order() {
        let api = Api::start();
        let answer = |skins: Value| json!({ "account_id": "user-1", "limit": 5, "skins": skins });
        let mut list = api.mock(|when, then| {
            when.method(GET)
                .path("/quadrant/skins")
                .header("authorization", "Bearer access");
            then.status(200)
                .json_body(answer(json!([skin(2, "B"), skin(1, "a/b")])));
        });
        let client = client(&MemorySecrets::signed_in());
        let there = client.cloud_skins().await.unwrap();
        assert_eq!((there.account_id.as_str(), there.limit), ("user-1", 5));
        let names: Vec<_> = there.skins.iter().map(|skin| skin.name.as_str()).collect();
        assert_eq!(names, ["B", "a/b"]);
        assert_eq!(there.skins[0].model, SkinModel::Slim);
        list.delete();

        // No id leads anywhere else.
        let mut odd = skin(1, "A");
        odd["id"] = "../../account/info/get".into();
        api.mock(|when, then| {
            when.method(GET).path("/quadrant/skins");
            then.status(200).json_body(answer(json!([odd])));
        });
        let error = client.cloud_skins().await.unwrap_err();
        assert_eq!(code(&error), Some(ErrorCode::BadResponse));
    }

    #[tokio::test]
    async fn a_skin_is_sent_with_its_name_and_model() {
        let api = Api::start();
        let added = api.mock(|when, then| {
            when.method(POST)
                .path("/quadrant/skins")
                .query_param("name", "Осінь & co")
                .query_param("model", "slim")
                .header("content-type", "image/png");
            then.status(201).json_body(skin(1, "Осінь & co"));
        });
        let id = SkinId::of(&image(1));
        let renamed = api.mock(|when, then| {
            when.method(PATCH)
                .path(at(&id))
                .json_body(json!({ "name": "Winter" }));
            then.status(200).json_body(skin(1, "Winter"));
        });
        let deleted = api.mock(|when, then| {
            when.method(DELETE).path(at(&id));
            then.status(204);
        });
        let client = client(&MemorySecrets::signed_in());

        let skin = client
            .add_cloud_skin("Осінь & co", SkinModel::Slim, &image(1))
            .await
            .unwrap();
        assert_eq!(skin.id, id);
        let changed = client.change_cloud_skin(&id, Some("Winter"), None).await;
        assert_eq!(changed.unwrap().unwrap().name, "Winter");
        client.delete_cloud_skin(&id).await.unwrap();
        for request in [added, renamed, deleted] {
            request.assert();
        }
    }

    #[tokio::test]
    async fn only_the_picture_of_the_id_is_taken() {
        let api = Api::start();
        let client = client(&MemorySecrets::signed_in());
        let id = SkinId::of(&image(1));
        for (body, is_it) in [
            (image(1).to_png().unwrap(), true),
            (image(2).to_png().unwrap(), false),
            (b"<html>".to_vec(), false),
            (vec![0; MAX_FILE + 1], false),
        ] {
            let mut picture = api.mock(|when, then| {
                when.method(GET).path(at(&id));
                then.status(200).body(body);
            });
            match client.cloud_skin_image(&id).await {
                Ok(read) => assert!(is_it && read == Some(image(1))),
                Err(error) => assert!(!is_it && code(&error) == Some(ErrorCode::BadResponse)),
            }
            picture.delete();
        }
    }

    #[tokio::test]
    async fn a_refusal_tells_an_older_api_from_a_skin_that_is_gone() {
        let api = Api::start();
        let client = client(&MemorySecrets::signed_in());
        for (status, header, expected) in [
            (404, None, Some(Some(ErrorCode::SkinSyncUnavailable))),
            (404, Some("skin_not_found"), None),
            (
                409,
                Some("skin_limit_reached"),
                Some(Some(ErrorCode::SkinLimitReached)),
            ),
            (400, Some("not_a_skin"), Some(Some(ErrorCode::NotASkin))),
            (429, None, Some(Some(ErrorCode::RateLimited))),
            (503, None, Some(Some(ErrorCode::Server))),
            (400, Some("invalid_skin_name"), Some(None)),
        ] {
            let mut refused = api.mock(|when, then| {
                when.method(PATCH);
                let then = then.status(status).body("Said in words");
                if let Some(header) = header {
                    then.header("x-quadrant-error-code", header);
                }
            });
            let changed = client
                .change_cloud_skin(&SkinId::of(&image(1)), Some("x"), None)
                .await;
            match changed {
                Ok(changed) => assert!(changed.is_none() && expected.is_none()),
                Err(error) => assert_eq!(Some(code(&error)), expected, "{status} {header:?}"),
            }
            refused.delete();
        }
    }
}
