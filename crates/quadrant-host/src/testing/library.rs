//! A stand-in for the library that the API keeps per account. Core's tests are
//! about its rules, so this one takes every change.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex, MutexGuard},
};

use httpmock::{HttpMockRequest, HttpMockResponse, MockServer};
use serde_json::{Value, json};

type Before = Box<dyn FnOnce() + Send>;

#[derive(Default)]
pub(crate) struct LibraryApi {
    /// By the access token, and then by kind and key. Another token is refused.
    pub(crate) accounts: HashMap<&'static str, BTreeMap<(String, String), Value>>,
    revision: i64,
    /// Whether it is from before the library.
    pub(crate) is_older: bool,
    /// What happens right before the next change is made.
    pub(crate) before: Option<Before>,
    /// What it was asked, with the token that asked.
    pub(crate) asked: Vec<String>,
}

pub(crate) struct FakeLibrary(Arc<Mutex<LibraryApi>>);

impl FakeLibrary {
    pub(crate) fn on(server: &MockServer) -> Self {
        let api = Arc::new(Mutex::new(LibraryApi::default()));
        api.lock()
            .unwrap()
            .accounts
            .insert("access", BTreeMap::new());
        let answering = api.clone();
        server.mock(|when, then| {
            when.path("/quadrant/library");
            then.respond_with(move |request| answering.lock().unwrap().answer(request));
        });
        Self(api)
    }

    pub(crate) fn api(&self) -> MutexGuard<'_, LibraryApi> {
        self.0.lock().unwrap()
    }

    /// The keys of what the account with this token keeps.
    pub(crate) fn keys(&self, token: &str) -> Vec<String> {
        let api = self.api();
        api.accounts[token]
            .keys()
            .map(|(_, key)| key.clone())
            .collect()
    }
}

impl LibraryApi {
    fn answer(&mut self, request: &HttpMockRequest) -> HttpMockResponse {
        let headers = request.headers_vec();
        let named = |name: &str| {
            let found = headers
                .iter()
                .find(|(known, _)| known.eq_ignore_ascii_case(name));
            found.map(|(_, value)| value.clone()).unwrap_or_default()
        };
        let token = named("authorization")
            .trim_start_matches("Bearer ")
            .to_string();
        let method = request.method_str().to_string();
        self.asked.push(format!("{method} {token}"));
        let empty = |status: u16| HttpMockResponse::builder().status(status).build();
        if self.is_older {
            return empty(404);
        }
        if method == "POST"
            && let Some(before) = self.before.take()
        {
            before();
        }
        let Some(items) = self.accounts.get_mut(token.as_str()) else {
            return empty(401);
        };
        let body = match method.as_str() {
            "GET" => json!({
                "account_id": token, "revision": self.revision,
                "items": items.iter().map(|((kind, key), value)| json!({
                    "kind": kind, "key": key, "value": value, "revision": 1,
                })).collect::<Vec<_>>(),
            }),
            "DELETE" => {
                items.clear();
                return empty(204);
            }
            _ => {
                self.revision += 1;
                let body: Value = serde_json::from_slice(request.body_ref()).unwrap();
                let mut applied = Vec::new();
                for change in body["changes"].as_array().unwrap() {
                    let text = |field: &str| change[field].as_str().unwrap().to_string();
                    let key = (text("kind"), text("key"));
                    applied.push(json!({ "kind": key.0, "key": key.1, "revision": 1 }));
                    match &change["value"] {
                        Value::Null => drop(items.remove(&key)),
                        value => drop(items.insert(key, value.clone())),
                    }
                }
                json!({ "revision": self.revision, "applied": applied, "conflicts": [] })
            }
        };
        HttpMockResponse::builder()
            .status(200)
            .body(body.to_string())
            .build()
    }
}
