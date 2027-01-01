//! Computers and the account between them, with the API's own rules.

use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use chrono::{DateTime, TimeDelta, Utc};
use httpmock::{
    HttpMockResponse,
    Method::{DELETE, GET, POST},
};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::super::*;
use crate::{
    account::client::{
        Pinned,
        testing::{Api, MemorySecrets, client},
    },
    favorites::{Favorite, Favorites},
    models::{InstalledMod, ModSource, ModType, Note, modpack_path},
    modpacks::{items::PackItem, notes::change_note},
    pack_dir::{PackDir, notes::TEST_CLOCK},
    providers::Project,
    settings::Values,
    test_support::MemorySettings,
};

pub const PACK: &str = "0190a0a0-0000-7000-8000-000000000001";
pub const NOTES: &str = ".quadrantNotes.json";

type Meanwhile = Box<dyn FnOnce(&mut Kept) + Send>;

/// What the API keeps, and what goes wrong with it.
#[derive(Default)]
pub struct Kept {
    pub account: String,
    pub revision: i64,
    pub cleared: Option<i64>,
    pub epoch: Option<String>,
    /// What time it is for the API.
    pub now: DateTime<Utc>,
    /// How many changes are refused with this status.
    pub fail_with: Option<u16>,
    pub left: BTreeMap<String, i64>,
    pub items: BTreeMap<(String, String), (Value, i64)>,
    pub joined: BTreeSet<String>,
    /// How many favorites there can be.
    pub room: usize,
    /// Changes that are made, whose answer never arrives.
    pub cut_answers: usize,
    pub posts: usize,
    pub gets: usize,
    pub lists: usize,
    /// Done once before the next change is looked at.
    pub meanwhile: Option<Meanwhile>,
}

impl Kept {
    pub fn put(&mut self, kind: &str, key: &str, value: Option<Value>) {
        self.revision += 1;
        let key = (kind.to_string(), key.to_string());
        match value {
            Some(value) => drop(self.items.insert(key, (value, self.revision))),
            None => drop(self.items.remove(&key)),
        }
    }

    pub fn leave(&mut self, pack: &str) {
        self.revision += 1;
        self.items
            .retain(|(kind, key), _| kind == "favorite" || !key.starts_with(pack));
        self.left.insert(pack.to_string(), self.revision);
        self.joined.remove(pack);
    }

    pub fn change(&mut self, body: &[u8]) -> HttpMockResponse {
        self.posts += 1;
        if let Some(meanwhile) = self.meanwhile.take() {
            meanwhile(self);
        }
        if let Some(status) = self.fail_with {
            return HttpMockResponse::builder().status(status).build();
        }
        let body: Value = serde_json::from_slice(body).unwrap();
        let changes = body["changes"].as_array().unwrap();
        assert!(changes.len() <= 500);
        let (mut items, next) = (self.items.clone(), self.revision + 1);
        let (mut applied, mut conflicts, mut refused) = (Vec::new(), Vec::new(), Vec::new());
        for change in changes {
            let text = |field: &str| change[field].as_str().unwrap().to_string();
            let key = (text("kind"), text("key"));
            let named = json!({ "kind": key.0, "key": key.1 });
            let now = items.get(&key).cloned();
            let value = Some(change["value"].clone()).filter(|value| !value.is_null());
            let pack = key.1.split('/').next().unwrap();
            if value.is_some() && key.0 != "favorite" && !self.joined.contains(pack) {
                refused.push(named);
                continue;
            }
            let is_same = now.as_ref().map(|now| &now.0) == value.as_ref();
            if !is_same && now.as_ref().map(|now| now.1) != change["base"].as_i64() {
                conflicts.push(json!({
                    "kind": key.0, "key": key.1,
                    "value": now.as_ref().map(|now| &now.0),
                    "revision": now.as_ref().map(|now| now.1),
                }));
                continue;
            }
            let revision = match now {
                Some(now) if is_same => now.1,
                _ => next,
            };
            applied.push(json!({ "kind": key.0, "key": key.1, "revision": revision }));
            match value {
                Some(value) => drop(items.insert(key, (value, revision))),
                None => drop(items.remove(&key)),
            }
        }
        let refuse = |status: u16, code: &str| {
            HttpMockResponse::builder()
                .status(status)
                .header("x-quadrant-error-code", code)
                .body("No")
                .build()
        };
        let text = |value: &Value| value["note"]["text"].as_str().unwrap_or("").to_string();
        if items
            .values()
            .any(|(value, _)| text(value).chars().count() > 4100 || text(value) == "invalid")
        {
            return refuse(400, "invalid_library_item");
        }
        if items.keys().filter(|(kind, _)| kind == "favorite").count() > self.room {
            return refuse(409, "library_full");
        }
        if items != self.items {
            self.revision = next;
        }
        self.items = items;
        if self.cut_answers > 0 {
            self.cut_answers -= 1;
            return HttpMockResponse::builder()
                .status(200)
                .body("{\"revision\":")
                .build();
        }
        answer(json!({
            "revision": self.revision, "applied": applied,
            "conflicts": conflicts, "refused": refused,
        }))
    }
}

fn answer(body: Value) -> HttpMockResponse {
    HttpMockResponse::builder()
        .status(200)
        .body(body.to_string())
        .build()
}

/// The API with the library and the list of synced modpacks.
pub struct Cloud {
    pub kept: Arc<Mutex<Kept>>,
    pub api: Api,
}

impl Cloud {
    pub fn start() -> Self {
        let api = Api::start();
        let kept = Arc::new(Mutex::new(Kept {
            account: "user-1".into(),
            joined: [PACK.to_string()].into(),
            room: 500,
            revision: 1,
            epoch: Some("first".into()),
            now: Utc::now(),
            ..Kept::default()
        }));
        let of = kept.clone();
        api.mock(|when, then| {
            when.method(GET).path("/quadrant/library");
            then.respond_with(move |request| {
                let mut kept = of.lock().unwrap();
                let etag = format!("\"{}-{:?}\"", kept.revision, kept.epoch);
                let has = request.headers_vec();
                if has.iter().any(|(name, value)| {
                    name.eq_ignore_ascii_case("if-none-match") && *value == etag
                }) {
                    return HttpMockResponse::builder()
                        .status(304)
                        .header("date", kept.now.to_rfc2822())
                        .build();
                }
                kept.gets += 1;
                let items = kept.items.iter().map(|((kind, key), (value, revision))| {
                    json!({ "kind": kind, "key": key, "value": value, "revision": revision })
                });
                let body = json!({
                    "account_id": kept.account, "revision": kept.revision,
                    "cleared": kept.cleared, "epoch": kept.epoch, "left": kept.left,
                    "items": items.collect::<Vec<_>>(),
                });
                HttpMockResponse::builder()
                    .status(200)
                    .header("etag", etag)
                    .header("date", kept.now.to_rfc2822())
                    .body(body.to_string())
                    .build()
            });
        });
        let of = kept.clone();
        api.mock(|when, then| {
            when.method(POST).path("/quadrant/library");
            then.respond_with(move |request| of.lock().unwrap().change(request.body_ref()));
        });
        let of = kept.clone();
        api.mock(|when, then| {
            when.method(DELETE).path("/quadrant/library");
            then.respond_with(move |_| {
                let mut kept = of.lock().unwrap();
                kept.revision += 1;
                kept.items.clear();
                kept.cleared = Some(kept.revision);
                HttpMockResponse::builder().status(204).build()
            });
        });
        let of = kept.clone();
        api.mock(|when, then| {
            when.method(GET).path("/quadrant/sync/get");
            then.respond_with(move |_| {
                let mut kept = of.lock().unwrap();
                kept.lists += 1;
                let packs = kept.joined.iter().map(|id| {
                    json!({
                        "name": "pack", "minecraft_version": "1.21.1", "mod_loader": "Fabric",
                        "mods": "[]", "owners": [], "last_synced": 1, "modpack_id": id,
                    })
                });
                answer(packs.collect())
            });
        });
        Self { kept, api }
    }

    pub fn with<T>(&self, work: impl FnOnce(&mut Kept) -> T) -> T {
        work(&mut self.kept.lock().unwrap())
    }

    pub fn note(&self, key: &str) -> Option<Value> {
        self.with(|kept| {
            let mut items = kept.items.iter();
            let found = items.find(|((kind, of), _)| kind != "favorite" && of == key);
            found.map(|(_, (value, _))| value["note"].clone())
        })
    }

    pub fn favorites(&self) -> Vec<String> {
        self.with(|kept| {
            let keys = kept.items.keys().filter(|(kind, _)| kind == "favorite");
            keys.map(|(_, key)| key.clone()).collect()
        })
    }
}

#[derive(Clone)]
pub struct Settings(Arc<MemorySettings>);

impl SettingsStore for Settings {
    fn get_value(&self, key: &str) -> Result<Option<Value>> {
        self.0.get_value(key)
    }

    fn entries(&self) -> Result<Values> {
        self.0.entries()
    }

    fn edit(&self, change: impl FnOnce(&mut Values)) -> Result<()> {
        self.0.edit(change)
    }
}

pub struct Computer {
    pub library: Library,
    pub settings: Settings,
    pub account: AccountClient<Pinned>,
    pub dir: TempDir,
    /// That of the sign-in.
    pub login: String,
    clock: Cell<DateTime<Utc>>,
}

impl Drop for Computer {
    fn drop(&mut self) {
        TEST_CLOCK.set(None);
    }
}

pub fn named_mod(id: &str) -> InstalledMod {
    InstalledMod {
        name: id.into(),
        slug: id.into(),
        mod_type: ModType::Mod.into(),
        ..InstalledMod::minimal(id.into(), ModSource::Modrinth, String::new())
    }
}

pub fn mod_key(id: &str) -> String {
    format!("{PACK}/modrinth:{id}")
}

impl Computer {
    /// With the synced modpack and the mods `a` and `b` in it.
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let it = Self {
            library: Library::new(dir.path()),
            settings: Settings(Arc::new(MemorySettings::default())),
            account: client(&MemorySecrets::signed_in()).pinned().unwrap(),
            dir,
            login: "login".into(),
            clock: Cell::new(Utc::now()),
        };
        it.install();
        it
    }

    pub fn pack(&self) -> PathBuf {
        modpack_path(self.dir.path(), "pack")
    }

    pub fn install(&self) {
        std::fs::create_dir_all(self.pack()).unwrap();
        self.have_mods(&["a", "b"]);
        let link = json!({ "last_synced": 1, "modpack_id": PACK });
        std::fs::write(self.pack().join("quadrantSync.json"), link.to_string()).unwrap();
    }

    pub fn have_mods(&self, ids: &[&str]) {
        let mods: Vec<_> = ids.iter().map(|id| named_mod(id)).collect();
        let manifest = json!({
            "modConfigVersion": "2", "quadrantVersion": "27", "name": "pack",
            "version": "1.21.1", "modLoader": "Fabric", "mods": mods,
        });
        std::fs::write(self.pack().join("modConfigV2.json"), manifest.to_string()).unwrap();
    }

    pub fn sync_for(
        &self,
        is_current: bool,
    ) -> SyncFor<Settings, impl Fn() -> bool + Clone + use<>> {
        SyncFor {
            settings: self.settings.clone(),
            mc_folder: self.dir.path().to_path_buf(),
            login: self.login.clone(),
            is_current: move || is_current,
            now: self.clock.get(),
        }
    }

    pub async fn try_sync(&self) -> Result<Synced> {
        self.library.sync(&self.account, self.sync_for(true)).await
    }

    pub async fn sync(&self) -> Synced {
        let synced = self.try_sync().await.unwrap();
        assert!(synced.failed.is_none(), "{:?}", synced.failed);
        synced
    }

    pub fn is_on(&self) -> bool {
        self.settings.get(&SYNC_LIBRARY).unwrap()
    }

    /// As the user does in Settings.
    pub fn turn_on(&self) {
        let edit = |values: &mut Values| {
            SYNC_LIBRARY.write(values, true);
            let of = LibraryOf {
                asked: Some(self.login.clone()),
                ..LIBRARY_OF.read(values)
            };
            LIBRARY_OF.write(values, of);
        };
        self.settings.edit(edit).unwrap();
    }

    pub fn place(&self, id: Option<&str>) -> Place {
        let item = id.map(|id| PackItem::of(&named_mod(id)));
        self.library
            .place_of(self.dir.path(), &self.open(), item.as_ref())
    }

    /// What is done with it happens at the time of this computer.
    pub fn open(&self) -> PackDir {
        TEST_CLOCK.set(Some(self.clock.get()));
        PackDir::open(self.dir.path(), "pack").unwrap()
    }

    pub fn write(&self, id: Option<&str>, text: &str, tags: &[&str]) {
        let note = Note {
            text: text.into(),
            tags: tags.iter().map(ToString::to_string).collect(),
        };
        let item = id.map(|id| PackItem::of(&named_mod(id)));
        change_note(&self.open(), item.as_ref(), |it| *it = note).unwrap();
    }

    pub fn text(&self, id: Option<&str>) -> String {
        let pack = self.open();
        let mut notes = pack.notes();
        notes.keep_only(&pack.manifest().unwrap().unwrap().mods);
        match id {
            None => notes.pack.text,
            Some(id) => notes
                .of(&named_mod(id))
                .map_or(String::new(), |it| it.text.clone()),
        }
    }

    /// What the host does from time to time.
    pub fn tidy(&self, now: DateTime<Utc>) {
        self.clock.set(now);
        self.library.delete_old_notes(self.dir.path(), now).unwrap();
    }

    pub fn favorites(&self) -> Vec<String> {
        let favorites = Favorites::read(&self.settings.entries().unwrap());
        let mut ids: Vec<_> = favorites.iter().map(|it| it.id.clone()).collect();
        ids.sort();
        ids
    }

    pub fn like(&self, id: &str, second: i64) {
        let added = DateTime::UNIX_EPOCH + TimeDelta::seconds(second);
        let favorite = Favorite::new(&Project::from(&named_mod(id)), added).unwrap();
        self.edit_favorites(|all| all.add(favorite).unwrap());
    }

    pub fn unlike(&self, id: &str) {
        self.edit_favorites(|all| all.remove(&Project::from(&named_mod(id))));
    }

    pub fn edit_favorites(&self, change: impl FnOnce(&mut Favorites)) {
        let edit = |values: &mut Values| {
            let mut favorites = Favorites::read(values);
            change(&mut favorites);
            favorites.write(values);
        };
        self.settings.edit(edit).unwrap();
    }
}
