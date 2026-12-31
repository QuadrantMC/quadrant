use httpmock::{Method::DELETE, prelude::*};

use super::*;
use crate::error::user_facing;

/// The site for every test here, which all send something of their own.
static SERVER: LazyLock<MockServer> = LazyLock::new(|| {
    let server = MockServer::start();
    unsafe { std::env::set_var("QUADRANT_TEST_MCLOGS_API_BASE", server.base_url()) };
    server
});

fn lines(texts: impl IntoIterator<Item = impl Into<String>>) -> Vec<LogLine> {
    let texts = texts.into_iter();
    texts
        .map(|text| LogLine {
            level: None,
            text: text.into(),
        })
        .collect()
}

fn preview(log: &[LogLine], report: Option<&[LogLine]>) -> Preview {
    Preview::new(
        log,
        report,
        &Private::with_home(Vec::new(), None),
        Vec::new(),
    )
}

#[test]
fn the_log_and_the_report_become_one_text_without_names() {
    let log = lines(["Setting user: Alex_1", "b"]);
    let report = lines(["Alex_1 did it"]);
    let both = preview(&log, Some(&report));
    assert_eq!(
        both.text(),
        "Setting user: <player>\nb\n\n[Quadrant] The crash report:\n\n<player> did it\n"
    );
    assert_eq!(preview(&log, None).text(), "Setting user: <player>\nb\n");
    assert_eq!(preview(&[], Some(&report)).text(), "Alex_1 did it\n");
    assert!(preview(&[], None).is_empty());
}

#[test]
fn what_is_too_long_loses_its_middle_and_never_the_report() {
    let log = lines((0..60_000).map(|at| format!("line {at}")));
    let report = lines((0..200).map(|at| format!("report {at}")));
    let cut = preview(&log, Some(&report));
    let sent: Vec<_> = cut.text().lines().collect();
    assert!(
        sent.len() <= MAX_LINES && sent.len() > MAX_LINES - 20,
        "{}",
        sent.len()
    );
    assert_eq!((sent[0], sent[sent.len() - 1]), ("line 0", "report 199"));
    assert!(sent.contains(&"line 59999") && !sent.contains(&"line 20000"));
    let note = format!("[Quadrant] {} lines are left out here", cut.left_out());
    assert_eq!(sent[10_000], note);
    let there = sent.iter().filter(|line| line.starts_with("line ")).count();
    assert_eq!(there + cut.left_out(), 60_000);

    let long = "x".repeat(1000);
    let cut = preview(&lines((0..20_000).map(|_| long.as_str())), Some(&report));
    assert!(cut.text().len() <= MAX_BYTES && cut.text().len() > MAX_BYTES - 10_000);
    assert!(cut.text().ends_with("report 199\n"));

    let whole = lines((0..24_900).map(|at| format!("line {at}")));
    assert_eq!(preview(&whole, None).left_out(), 0);
}

#[tokio::test]
async fn a_log_is_shared_as_it_was_shown_and_deleted_with_its_token() {
    let mut shown = preview(&lines(["shared log"]), None);
    shown.facts.push(Fact {
        key: "minecraft",
        label: "Minecraft",
        value: "1.21.1".to_string(),
    });
    let sent = SERVER.mock(|when, then| {
        when.method(POST).path("/log").json_body(json!({
            "content": "shared log\n",
            "source": "Quadrant",
            "metadata": [{"key": "minecraft", "label": "Minecraft", "value": "1.21.1"}],
        }));
        then.status(200).json_body(json!({
            "success": true, "id": "WnMMikq", "url": "https://elsewhere.example/x",
            "token": "78351fafe4", "expires": 1777373979, "source": null,
        }));
    });
    let shared = upload(&shown).await.unwrap();
    sent.assert();
    // Its address is made here: an answer could name any site.
    assert_eq!(shared.url, "https://mclo.gs/WnMMikq");
    assert_eq!(shared.expires.unwrap().timestamp(), 1_777_373_979);

    let deleted = SERVER.mock(|when, then| {
        when.method(DELETE)
            .path("/log/WnMMikq")
            .header("authorization", "Bearer 78351fafe4");
        then.status(200).json_body(json!({"success": true}));
    });
    delete(&shared).await.unwrap();
    deleted.assert();
}

#[tokio::test]
async fn a_refusal_is_told_and_a_log_that_is_gone_is_deleted() {
    for (text, status, answer, code) in [
        (
            "odd id",
            200,
            json!({"success": true, "id": "../x", "token": "a"}),
            "errorBadResponse",
        ),
        (
            "no token",
            200,
            json!({"success": true, "id": "a"}),
            "errorBadResponse",
        ),
        (
            "no",
            200,
            json!({"success": false, "error": "why"}),
            "errorLogShareRefused",
        ),
        (
            "bad",
            400,
            json!({"success": false, "error": "why"}),
            "errorLogShareRefused",
        ),
        ("html", 200, json!("<html>"), "errorBadResponse"),
        ("much", 429, json!({}), "errorRateLimited"),
        ("down", 503, json!({}), "errorServer"),
    ] {
        SERVER.mock(|when, then| {
            when.method(POST).path("/log").json_body(json!({
                "content": format!("{text}\n"), "source": "Quadrant", "metadata": [],
            }));
            then.status(status).json_body(answer);
        });
        let refused = upload(&preview(&lines([text]), None)).await.unwrap_err();
        assert_eq!(user_facing(refused).to_string(), code, "{text}");
    }

    let shared = |id: &str| Shared {
        id: id.to_string(),
        url: String::new(),
        token: "t".to_string(),
        created: Utc::now(),
        expires: None,
    };
    SERVER.mock(|when, then| {
        when.method(DELETE).path("/log/gone");
        then.status(404)
            .json_body(json!({"success": false, "error": "Log not found."}));
    });
    delete(&shared("gone")).await.unwrap();
    SERVER.mock(|when, then| {
        when.method(DELETE).path("/log/others");
        then.status(403)
            .json_body(json!({"success": false, "error": "Invalid token."}));
    });
    let refused = delete(&shared("others")).await.unwrap_err();
    assert_eq!(user_facing(refused).to_string(), "errorLogShareRefused");
}
