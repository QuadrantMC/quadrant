//! A stand-in for the API's synced skins, with an account per access token.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex, MutexGuard},
};

use httpmock::{HttpMockRequest, HttpMockResponse, MockServer};
use quadrant_core::account::minecraft::{cloud_skins::SkinId, skin_image::SkinImage};
use serde_json::{Value, json};

const SKINS: &str = "/quadrant/skins";

#[derive(Clone)]
pub(crate) struct KeptSkin {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) model: String,
    picture: Vec<u8>,
}

pub(crate) struct KeptSkins {
    id: &'static str,
    pub(crate) limit: usize,
    /// The oldest first.
    pub(crate) skins: Vec<KeptSkin>,
}

impl KeptSkins {
    /// The names and models, in their order.
    pub(crate) fn told(&self) -> Vec<(&str, &str)> {
        let skins = self.skins.iter();
        skins
            .map(|skin| (skin.name.as_str(), skin.model.as_str()))
            .collect()
    }
}

type Before = Box<dyn FnOnce(&mut Api) + Send>;

#[derive(Default)]
pub(crate) struct Api {
    /// By their access tokens. Another token is refused.
    pub(crate) accounts: HashMap<&'static str, KeptSkins>,
    /// Whether it is from before synced skins.
    pub(crate) is_older: bool,
    pub(crate) is_down: bool,
    /// What happens right before the next request with this method.
    pub(crate) before: Option<(&'static str, Before)>,
    /// What it was asked, with the token that asked.
    pub(crate) asked: Vec<String>,
}

pub(crate) struct FakeSkins(Arc<Mutex<Api>>);

impl FakeSkins {
    /// Where `access` may have three skins.
    pub(crate) fn on(server: &MockServer) -> Self {
        let api = Arc::new(Mutex::new(Api::default()));
        let answering = api.clone();
        server.mock(|when, then| {
            when.path_prefix(SKINS);
            then.respond_with(move |request| answering.lock().unwrap().answer(request));
        });
        let fake = Self(api);
        fake.add_account("access");
        fake
    }

    pub(crate) fn api(&self) -> MutexGuard<'_, Api> {
        self.0.lock().unwrap()
    }

    pub(crate) fn add_account(&self, token: &'static str) {
        let nothing = KeptSkins {
            id: token,
            limit: 3,
            skins: Vec::new(),
        };
        self.api().accounts.insert(token, nothing);
    }

    /// Changes what `access` has, as the website does.
    pub(crate) fn change(&self, change: impl FnOnce(&mut Vec<KeptSkin>)) {
        change(&mut self.api().accounts.get_mut("access").unwrap().skins);
    }

    pub(crate) fn give(&self, token: &str, skin: KeptSkin) {
        let mut api = self.api();
        api.accounts.get_mut(token).unwrap().skins.push(skin);
    }

    /// The names and models of what `access` has.
    pub(crate) fn told(&self) -> Vec<(String, String)> {
        let api = self.api();
        let told = api.accounts["access"].told().into_iter();
        told.map(|(name, model)| (name.to_string(), model.to_string()))
            .collect()
    }

    /// The methods of the requests since the last time.
    pub(crate) fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.api().asked)
    }
}

impl Api {
    fn answer(&mut self, request: &HttpMockRequest) -> HttpMockResponse {
        let method = request.method_str().to_string();
        if self.before.as_ref().is_some_and(|(at, _)| *at == method)
            && let Some((_, before)) = self.before.take()
        {
            before(self);
        }
        let bearer = request.headers_vec().iter().find_map(|(name, value)| {
            let token = value.strip_prefix("Bearer ")?;
            name.eq_ignore_ascii_case("authorization").then_some(token)
        });
        let bearer = bearer.unwrap_or_default().to_string();
        self.asked.push(format!("{method} {bearer}"));
        if self.is_down {
            return answer(503, None, "");
        }
        if self.is_older {
            return answer(404, None, "");
        }
        let Some(account) = self.accounts.get_mut(bearer.as_str()) else {
            return answer(401, None, "Invalid or expired session");
        };
        let uri = request.uri();
        let id = uri.path()[SKINS.len()..].trim_start_matches('/');
        account.answer(&method, id, request)
    }
}

impl KeptSkins {
    fn answer(&mut self, method: &str, id: &str, request: &HttpMockRequest) -> HttpMockResponse {
        if method == "POST" {
            return self.add(request);
        }
        if id.is_empty() {
            let skins: Vec<_> = self.skins.iter().map(describe).collect();
            let list = json!({ "account_id": self.id, "limit": self.limit, "skins": skins });
            return answer(200, None, &list.to_string());
        }
        let Some(at) = self.skins.iter().position(|skin| skin.id == id) else {
            return answer(404, Some("skin_not_found"), "Skin not found");
        };
        match method {
            "GET" => HttpMockResponse::builder()
                .status(200)
                .body(self.skins[at].picture.clone())
                .build(),
            "DELETE" => {
                self.skins.remove(at);
                answer(204, None, "")
            }
            "PATCH" => {
                let body: Value = serde_json::from_slice(request.body_ref()).unwrap();
                let skin = &mut self.skins[at];
                if let Some(name) = body["name"].as_str() {
                    if !is_name(name) {
                        return answer(400, Some("invalid_skin_name"), "Bad name");
                    }
                    skin.name = name.to_string();
                }
                if let Some(model) = body["model"].as_str() {
                    skin.model = model.to_string();
                }
                answer(200, None, &describe(skin).to_string())
            }
            _ => answer(405, None, ""),
        }
    }

    fn add(&mut self, request: &HttpMockRequest) -> HttpMockResponse {
        let query: HashMap<_, _> = request.query_params().into_iter().collect();
        let picture = request.body_ref().to_vec();
        let skin = kept(&picture, &query["name"], &query["model"]);
        if let Some(known) = self.skins.iter().find(|known| known.id == skin.id) {
            return answer(200, None, &describe(known).to_string());
        }
        if !is_name(&skin.name) {
            return answer(400, Some("invalid_skin_name"), "Bad name");
        }
        if self.skins.len() >= self.limit {
            let limit = self.limit;
            let said = format!("You can sync at most {limit} skins. Delete one first.");
            return answer(409, Some("skin_limit_reached"), &said);
        }
        let added = answer(201, None, &describe(&skin).to_string());
        self.skins.push(skin);
        added
    }
}

/// A skin as it comes from the website.
pub(crate) fn kept(picture: &[u8], name: &str, model: &str) -> KeptSkin {
    let id = SkinId::of(&SkinImage::read(picture).unwrap());
    let id = serde_json::to_value(id).unwrap();
    KeptSkin {
        id: id.as_str().unwrap().to_string(),
        name: name.to_string(),
        model: model.to_string(),
        picture: picture.to_vec(),
    }
}

fn is_name(name: &str) -> bool {
    name == name.trim()
        && (1..=60).contains(&name.chars().count())
        && !name.contains(char::is_control)
}

fn describe(skin: &KeptSkin) -> Value {
    json!({
        "id": skin.id, "name": skin.name, "model": skin.model,
        "created_at": "2026-12-31T00:00:00Z", "updated_at": "2026-12-31T00:00:00Z",
    })
}

fn answer(status: u16, code: Option<&str>, body: &str) -> HttpMockResponse {
    let answer = HttpMockResponse::builder().status(status);
    let answer = match code {
        Some(code) => answer.header("x-quadrant-error-code", code),
        None => answer,
    };
    answer.body(body.to_string()).build()
}
