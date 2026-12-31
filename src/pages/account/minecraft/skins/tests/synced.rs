//! The skins of someone whose Quadrant ID may keep a few of them.

use std::sync::{Arc, Mutex};

use httpmock::{HttpMockRequest, HttpMockResponse};
use quadrant_core::account::minecraft::cloud_skins::SkinId;

use super::*;
use crate::i18n::t_count;

const SKINS: &str = "/quadrant/skins";

/// What the account of a test keeps, the oldest first.
#[derive(Clone, Default)]
struct Account(Arc<Mutex<Keeps>>);

#[derive(Default)]
struct Keeps {
    limit: usize,
    skins: Vec<Value>,
    pictures: Vec<Vec<u8>>,
    /// Every request but the ones that only read.
    changes: Vec<String>,
    is_down: bool,
    /// How long a change to a skin takes after it is made.
    delay: std::time::Duration,
}

impl Account {
    /// Has the server keep up to `limit` skins for `token`.
    fn serve(token: &'static str, limit: usize) -> Self {
        let account = Self::default();
        account.with(|keeps| keeps.limit = limit);
        let answering = account.clone();
        stand_in().mock(|when, then| {
            when.path_prefix(SKINS)
                .header("authorization", format!("Bearer {token}"));
            then.respond_with(move |request| {
                let answer = answering.with(|keeps| keeps.answer(request));
                if request.method_str() == "PATCH" {
                    std::thread::sleep(answering.with(|keeps| keeps.delay));
                }
                answer
            });
        });
        account
    }

    fn with<R>(&self, work: impl FnOnce(&mut Keeps) -> R) -> R {
        work(&mut self.0.lock().unwrap())
    }

    /// Adds a skin as the website does.
    fn add(&self, name: &str, picture: Vec<u8>) {
        self.with(|keeps| keeps.add(name, "classic", picture));
    }

    fn names(&self) -> Vec<String> {
        let name = |skin: &Value| skin["name"].as_str().unwrap().to_string();
        self.with(|keeps| keeps.skins.iter().map(name).collect())
    }
}

impl Keeps {
    fn add(&mut self, name: &str, model: &str, picture: Vec<u8>) -> Value {
        let id = SkinId::of(&SkinImage::read(&picture).unwrap());
        let at = "2026-12-31T00:00:00Z";
        let skin = json!({
            "id": id, "name": name, "model": model, "created_at": at, "updated_at": at,
        });
        self.skins.push(skin.clone());
        self.pictures.push(picture);
        skin
    }

    fn answer(&mut self, request: &HttpMockRequest) -> HttpMockResponse {
        let answer = |status: u16, code: &str, body: Vec<u8>| {
            let answer = HttpMockResponse::builder().status(status);
            answer
                .header("x-quadrant-error-code", code)
                .body(body)
                .build()
        };
        let say = |status, said: Value| answer(status, "", said.to_string().into_bytes());
        if self.is_down {
            return say(503, Value::Null);
        }
        let method = request.method_str().to_string();
        let id = request.uri().path()[SKINS.len()..]
            .trim_start_matches('/')
            .to_string();
        if method != "GET" {
            self.changes.push(method.clone());
        }
        if method == "POST" {
            if self.skins.len() >= self.limit {
                return answer(409, "skin_limit_reached", Vec::new());
            }
            let query: std::collections::HashMap<_, _> =
                request.query_params().into_iter().collect();
            let picture = request.body_ref().to_vec();
            return say(201, self.add(&query["name"], &query["model"], picture));
        }
        if id.is_empty() {
            let (limit, skins) = (self.limit, &self.skins);
            let list = json!({ "account_id": "user-1", "limit": limit, "skins": skins });
            return say(200, list);
        }
        let Some(at) = self.skins.iter().position(|skin| skin["id"] == *id) else {
            return answer(404, "skin_not_found", Vec::new());
        };
        match method.as_str() {
            "GET" => answer(200, "", self.pictures[at].clone()),
            "DELETE" => {
                self.skins.remove(at);
                self.pictures.remove(at);
                answer(204, "", Vec::new())
            }
            _ => {
                let change: Value = serde_json::from_slice(request.body_ref()).unwrap();
                for (key, value) in change.as_object().unwrap() {
                    self.skins[at][key] = value.clone();
                }
                say(200, self.skins[at].clone())
            }
        }
    }
}

/// The page over "Autumn", without Minecraft, once it synced.
fn open_synced(token: &'static str, cx: &mut TestAppContext) -> App {
    let mut app = open_offline(token, cx);
    app.wait_shown("skins-synced");
    wait_idle(&mut app);
    app
}

fn open_offline(token: &'static str, cx: &mut TestAppContext) -> App {
    serve(token, POST, TOKEN, 503, Value::Null);
    let mut app = open(token, "server", cx);
    app.wait_shown("skins-try-again");
    app.wait_shown("skin-0");
    app
}

fn count(app: &mut App) -> Option<(usize, usize)> {
    on_page(app, |page| match page.cloud {
        Cloud::Keeps { count, limit } => Some((count, limit)),
        Cloud::Unknown | Cloud::Unavailable => None,
    })
}

fn shown_name(app: &mut App) -> Option<String> {
    on_page(app, |page| page.shown().map(|skin| skin.name().to_string()))
}

/// Shows the page again, as it is on every visit.
fn visit(app: &mut App) {
    app.page.update(&mut app.cx, |page, cx| page.revalidate(cx));
    app.cx.run_until_parked();
}

#[gpui::test]
fn a_skin_is_synced_until_that_is_stopped(cx: &mut TestAppContext) {
    let account = Account::serve("syncs", 2);
    account.add("Robot", png(64, 40));
    let mut app = open_synced("syncs", cx);
    // The account's own came by itself, and nothing was sent.
    app.wait_shown("skin-synced-1");
    assert_eq!(names(&app), ["Autumn", "Robot"]);
    assert!(!app.shows("skin-synced-0"));
    assert_eq!(count(&mut app), Some((1, 2)));
    assert!(account.with(|keeps| keeps.changes.is_empty()));

    app.click("skin-0");
    app.click("skin-sync");
    app.wait_shown("skin-stop-syncing");
    app.wait_shown("skin-synced-0");
    assert_eq!(count(&mut app), Some((2, 2)));
    assert_eq!(account.names(), ["Robot", "Autumn"]);

    wait_idle(&mut app);
    app.click("skin-stop-syncing");
    app.wait_shown("skin-sync");
    assert!(!app.shows("skin-synced-0"));
    assert_eq!(count(&mut app), Some((1, 2)));
    assert_eq!(account.names(), ["Robot"]);
    assert_eq!(names(&app), ["Autumn", "Robot"], "it stays here");
    assert_eq!(app.told(), None, "the page shows all of it");
}

#[gpui::test]
fn no_more_than_the_limit_is_offered(cx: &mut TestAppContext) {
    let account = Account::serve("full", 1);
    let mut app = open_synced("full", cx);
    app.click("skin-0");
    app.wait_shown("skin-sync");
    // The website was faster.
    account.add("Robot", png(64, 41));
    app.click("skin-sync");
    app.wait_shown("skin-sync-full");
    assert!(!app.shows("skin-sync") && !app.shows("skin-synced-0"));
    let limit = t_count("errorSkinLimitReached", 1, &[]);
    assert_eq!(app.told(), Some(limit));
    app.wait_shown("skin-synced-1");
    assert_eq!(names(&app), ["Autumn", "Robot"]);

    // Its own can be stopped, which makes room.
    wait_idle(&mut app);
    app.click("skin-1");
    app.click("skin-stop-syncing");
    app.wait("the room", |app| count(app) == Some((0, 1)));
    wait_idle(&mut app);
    app.click("skin-0");
    app.wait_shown("skin-sync");
}

#[gpui::test]
fn a_synced_skin_changes_and_goes_at_the_account_too(cx: &mut TestAppContext) {
    let account = Account::serve("follows", 3);
    account.add("Autumn", png(64, 9));
    let mut app = open_synced("follows", cx);
    app.wait_shown("skin-synced-0");
    app.click("skin-0");
    app.click("skin-more");
    app.wait_shown("skin-menu-rename");
    app.click("skin-menu-rename");
    app.write("skin-name", "Leaves");
    app.click("confirm");
    app.wait("the new name", |_| account.names() == ["Leaves"]);
    wait_idle(&mut app);

    app.wait_shown("skin-more");
    app.click("skin-more");
    app.wait_shown("skin-menu-delete");
    app.click("skin-menu-delete");
    app.wait_shown("skin-delete-synced");
    app.click("confirm");
    app.wait("it to go", |_| account.names().is_empty());
    app.wait("the count", |app| count(app) == Some((0, 3)));
    assert!(names(&app).is_empty());
}

#[gpui::test]
fn deleting_a_skin_that_isnt_synced_says_nothing_of_the_account(cx: &mut TestAppContext) {
    let account = Account::serve("own", 3);
    let mut app = open_synced("own", cx);
    app.click("skin-0");
    app.click("skin-more");
    app.wait_shown("skin-menu-delete");
    app.click("skin-menu-delete");
    app.wait_shown("confirm");
    assert!(!app.shows("skin-delete-synced"));
    app.click("confirm");
    app.wait("it to go", |app| names(app).is_empty());
    wait_idle(&mut app);
    assert!(account.with(|keeps| keeps.changes.is_empty()));
}

#[gpui::test]
fn a_change_during_a_sync_is_sent_after_it(cx: &mut TestAppContext) {
    let account = Account::serve("meanwhile", 3);
    account.add("Autumn", png(64, 9));
    let mut app = open_synced("meanwhile", cx);
    app.wait_shown("skin-synced-0");
    account.with(|keeps| keeps.delay = std::time::Duration::from_millis(400));
    let rename = |app: &mut App, from: &str, to: &str| {
        let file = from.to_string();
        let change = SkinChange {
            name: Some(to.to_string()),
            ..SkinChange::default()
        };
        app.cx
            .update(|_, cx| InFlight::start(Op::Change { file, change }, cx));
        app.wait("the name here", |app| names(app) == [to]);
    };
    rename(&mut app, "Autumn.png", "Leaves");
    app.wait("the first name", |_| account.names() == ["Leaves"]);
    // That sync read the library already.
    rename(&mut app, "Leaves.png", "Winter");
    assert!(
        app.cx
            .read(|cx| InFlight::<Op>::is_any(cx, |op| matches!(op, Op::Sync)))
    );
    app.wait("the last name", |_| account.names() == ["Winter"]);
    wait_idle(&mut app);
    assert_eq!(names(&app), ["Winter"]);
}

#[gpui::test]
fn a_sync_that_fails_says_so_and_can_be_tried_again(cx: &mut TestAppContext) {
    let account = Account::serve("down", 3);
    account.with(|keeps| keeps.is_down = true);
    let mut app = open_offline("down", cx);
    app.wait_shown("skins-sync-again");
    assert_eq!(app.told(), None, "nobody asked for it");
    assert!(!app.shows("skins-synced") && !app.shows("skin-sync"));
    // The library works on.
    app.click("skin-0");
    app.wait_shown("skin-slim");

    account.with(|keeps| keeps.is_down = false);
    app.click("skins-sync-again");
    app.wait_shown("skin-sync");
    assert!(!app.shows("skins-sync-again"));

    // What the user asked for is told, and only that.
    wait_idle(&mut app);
    account.with(|keeps| keeps.is_down = true);
    app.click("skin-sync");
    app.wait("the failure", |app| app.told().is_some());
    wait_idle(&mut app);
    assert!(!app.shows("skins-sync-again"));
    assert!(app.shows("skin-sync") && !app.shows("skin-synced-0"));
}

#[gpui::test]
fn a_server_from_before_synced_skins_shows_nothing_of_them(cx: &mut TestAppContext) {
    let mut app = open_offline("before-sync", cx);
    app.click("skin-0");
    app.wait_shown("skin-slim");
    wait_idle(&mut app);
    assert!(on_page(&mut app, |page| matches!(
        page.cloud,
        Cloud::Unavailable
    )));
    for part in [
        "skins-synced",
        "skin-sync",
        "skin-sync-full",
        "skins-sync-again",
    ] {
        assert!(!app.shows(part), "{part}");
    }
    assert_eq!(app.told(), None);
}

#[gpui::test]
fn the_picked_skin_stays_picked_when_the_website_renames_it(cx: &mut TestAppContext) {
    let account = Account::serve("renamed", 3);
    account.add("Autumn", png(64, 9));
    account.add("Robot", png(64, 42));
    let mut app = open_synced("renamed", cx);
    app.wait_shown("skin-synced-1");
    app.click("skin-0");
    assert_eq!(shown_name(&mut app).as_deref(), Some("Autumn"));
    account.with(|keeps| keeps.skins[0]["name"] = "Winter".into());
    visit(&mut app);
    app.wait("the new name", |app| names(app) == ["Robot", "Winter"]);
    wait_idle(&mut app);
    app.wait("the picked one", |app| {
        shown_name(app).as_deref() == Some("Winter")
    });
}

#[gpui::test]
fn a_sync_keeps_the_pictures_that_are_shown(cx: &mut TestAppContext) {
    let account = Account::serve("steady", 3);
    account.add("Autumn", png(64, 9));
    let mut app = open_synced("steady", cx);
    app.click("skin-0");
    let pictures = |app: &mut App| {
        on_page(app, |page| {
            let Loadable::Ready(library) = &page.library else {
                panic!("the library is shown");
            };
            let figures = page.figures.as_ref().unwrap();
            [library[0].figure.clone(), figures.front.clone()]
        })
    };
    let before = pictures(&mut app);
    account.add("Robot", png(64, 43));
    visit(&mut app);
    app.wait_shown("skin-synced-1");
    wait_idle(&mut app);
    let after = pictures(&mut app);
    assert!(before[0].is(&after[0]) && before[1].is(&after[1]));
}

#[cfg(target_os = "linux")]
#[test]
fn synced_skins_fit_every_window() {
    test_app::at_every_size(|locale, page| {
        for (token, limit, part) in [
            ("fits-sync", 5, "skin-sync"),
            ("fits-stop", 5, "skin-stop-syncing"),
            ("fits-full", 1, "skin-sync-full"),
        ] {
            let mut cx = test_app::with_real_text();
            let account = Account::serve(token, limit);
            match part {
                "skin-stop-syncing" => account.add("Autumn", png(64, 9)),
                _ => account.add("Robot", png(64, 44)),
            }
            let mut app = open_offline(token, &mut cx);
            app.cx.simulate_resize(gpui::size(page, gpui::px(700.)));
            app.wait_shown("skins-synced");
            wait_idle(&mut app);
            app.click("skin-0");
            app.wait_shown(part);
            let look = app.cx.debug_bounds("skins-look").unwrap();
            let bounds = app.cx.debug_bounds(part).unwrap();
            assert!(
                bounds.left() >= look.left() && bounds.right() <= look.right(),
                "{locale:?} {page} {part}: {bounds:?} in {look:?}"
            );
            let count = app.cx.debug_bounds("skins-synced").unwrap();
            assert!(count.right() <= page, "{locale:?} {page}: {count:?}");
        }
    });
}
