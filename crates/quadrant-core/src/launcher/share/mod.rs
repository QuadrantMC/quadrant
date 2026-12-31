//! Sharing a log on [mclo.gs](https://mclo.gs), where people who help with
//! Minecraft read them.
//!
//! [`Preview::new`] makes the text that is sent and shows it, without a request.
//! [`upload`] takes nothing else, so nobody can get to see more than was shown.
//! Its answer has the token that alone can delete the log again.

mod private;

use std::{sync::LazyLock, time::Duration};

use anyhow::{Context as _, anyhow};
use chrono::{DateTime, Utc};
use reqwest::{RequestBuilder, StatusCode, redirect::Policy};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    Result,
    error::ErrorCode,
    http::{client_builder_without_read_timeout, get_user_agent},
    models::LogLine,
};

pub use private::Private;

/// Where people read a log.
const SITE: &str = "https://mclo.gs/";
const API: &str = "https://api.mclo.gs/1";
/// What the site takes, which it cuts at the end. That is where the crash is,
/// so what is too long loses its middle here.
const MAX_LINES: usize = 25_000;
const MAX_BYTES: usize = 10 * 1024 * 1024;
/// How much of that the start of a log gets at most. The rest is for its end.
const HEAD_LINES: usize = 10_000;
const HEAD_BYTES: usize = 4 * 1024 * 1024;
/// What is kept free for the notes in the text.
const SPARE: usize = 1024;
/// A report has a few hundred lines.
const MAX_REPORT_LINES: usize = 5_000;
const MAX_REPORT_BYTES: usize = 2 * 1024 * 1024;
/// How long sending may take on a slow connection.
const TIMEOUT: Duration = Duration::from_secs(180);
const MAX_ANSWER: usize = 1024 * 1024;

/// What is about to be shared, word for word.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    text: String,
    /// How many lines didn't fit.
    left_out: usize,
    /// What the site shows beside the text.
    facts: Vec<Fact>,
}

/// Something about the game, such as its version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Fact {
    /// What it is, for programs.
    pub key: &'static str,
    /// What it is, for people. The site is in English.
    pub label: &'static str,
    pub value: String,
}

impl Preview {
    /// The log and, below it, the report of the crash if one is given, both
    /// without what is private.
    pub fn new(
        log: &[LogLine],
        report: Option<&[LogLine]>,
        private: &Private,
        facts: Vec<Fact>,
    ) -> Self {
        let texts = |lines: &'_ [LogLine]| -> Vec<String> {
            lines.iter().map(|line| line.text.clone()).collect()
        };
        let (log, report) = (texts(log), texts(report.unwrap_or_default()));
        let hiding = private.look_through(log.iter().chain(&report).map(String::as_str));

        let mut text = String::new();
        let (report, report_left_out) =
            fitted(&report, &hiding, MAX_REPORT_LINES, MAX_REPORT_BYTES);
        let lines = MAX_LINES - report.lines().count() - 8;
        let (log, left_out) = fitted(&log, &hiding, lines, MAX_BYTES - report.len() - SPARE);
        text.push_str(&log);
        if !log.is_empty() && !report.is_empty() {
            text.push_str("\n[Quadrant] The crash report:\n\n");
        }
        text.push_str(&report);
        Self {
            text,
            left_out: left_out + report_left_out,
            facts,
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn left_out(&self) -> usize {
        self.left_out
    }

    pub fn facts(&self) -> &[Fact] {
        &self.facts
    }

    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }
}

/// `lines` as one text without what is private and without its middle if it is
/// too long, and how many lines that is.
fn fitted(
    lines: &[String],
    hiding: &private::Hiding<'_>,
    max_lines: usize,
    max_bytes: usize,
) -> (String, usize) {
    let mut head = Vec::new();
    let mut tail = Vec::new();
    let mut bytes = 0;
    let hidden = |line: &String| hiding.hide(line) + "\n";
    // Without the middle in it, the text gets a line that says so.
    let max_lines = max_lines - 1;
    let fits = |line: &String, room: usize| line.len() <= room;
    let head_bytes = HEAD_BYTES.min(max_bytes / 2);
    let mut rest = lines.iter();
    while head.len() < HEAD_LINES.min(max_lines / 2) {
        let Some(line) = rest.clone().next().map(hidden) else {
            return (head.concat(), 0);
        };
        if !fits(&line, head_bytes - bytes) {
            break;
        }
        rest.next();
        bytes += line.len();
        head.push(line);
    }
    while head.len() + tail.len() < max_lines {
        let Some(line) = rest.clone().next_back().map(hidden) else {
            break;
        };
        if !fits(&line, max_bytes - bytes) {
            break;
        }
        rest.next_back();
        bytes += line.len();
        tail.push(line);
    }
    let left_out = rest.len();
    let mut text = head.concat();
    if left_out > 0 {
        text.push_str(&format!("[Quadrant] {left_out} lines are left out here\n"));
    }
    tail.reverse();
    (text + &tail.concat(), left_out)
}

/// A log that is on the site.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Shared {
    pub id: String,
    /// Where it can be read.
    pub url: String,
    /// What deletes it. The site says it only once.
    pub token: String,
    pub created: DateTime<Utc>,
    /// When it goes by itself, unless somebody reads it until then.
    pub expires: Option<DateTime<Utc>>,
}

#[derive(Deserialize)]
struct Answer {
    success: bool,
    error: Option<String>,
    id: Option<String>,
    token: Option<String>,
    expires: Option<i64>,
}

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    client_builder_without_read_timeout()
        .user_agent(get_user_agent())
        // It gets a log and a token, which are for nobody else.
        .redirect(Policy::none())
        .timeout(TIMEOUT)
        .build()
        .expect("failed to build the client for logs")
});

fn address(path: &str) -> String {
    let base = match std::env::var("QUADRANT_TEST_MCLOGS_API_BASE") {
        Ok(base) if cfg!(any(test, feature = "test-support")) => base,
        _ => API.to_string(),
    };
    format!("{base}{path}")
}

/// Puts the text on the site, for everybody who has its address.
pub async fn upload(preview: &Preview) -> Result<Shared> {
    let metadata: Vec<Value> = preview
        .facts
        .iter()
        .map(|fact| json!({"key": fact.key, "label": fact.label, "value": fact.value}))
        .collect();
    let body = json!({
        "content": preview.text,
        "source": "Quadrant",
        "metadata": metadata,
    });
    let answer = ask(CLIENT.post(address("/log")).json(&body)).await?;
    let created = Utc::now();
    let is_plain = |text: &String| {
        (1..=128).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_alphanumeric())
    };
    let id = answer.id.filter(is_plain);
    let token = answer.token.filter(is_plain);
    let (Some(id), Some(token)) = (id, token) else {
        return Err(anyhow!("mclo.gs named no log or no token").context(ErrorCode::BadResponse));
    };
    Ok(Shared {
        url: format!("{SITE}{id}"),
        id,
        token,
        created,
        expires: answer
            .expires
            .and_then(|expires| DateTime::from_timestamp(expires, 0)),
    })
}

/// Deletes a shared log. One that is gone already is no failure.
pub async fn delete(shared: &Shared) -> Result<()> {
    let id = urlencoding::encode(&shared.id);
    let request = CLIENT
        .delete(address(&format!("/log/{id}")))
        .bearer_auth(&shared.token);
    match ask(request).await {
        Err(Refused::Gone) => Ok(()),
        answer => Ok(answer.map(drop)?),
    }
}

/// Why the site didn't do what was asked.
enum Refused {
    Gone,
    Failed(anyhow::Error),
}

impl From<Refused> for anyhow::Error {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Gone => ErrorCode::LogMissing.into(),
            Refused::Failed(error) => error,
        }
    }
}

async fn ask(request: RequestBuilder) -> std::result::Result<Answer, Refused> {
    let failed = |error: anyhow::Error| Refused::Failed(error);
    let mut response = request.send().await.map_err(|error| failed(error.into()))?;
    let status = response.status();
    if status == StatusCode::NOT_FOUND {
        return Err(Refused::Gone);
    }
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        let code = ErrorCode::from_status(status).unwrap_or(ErrorCode::Server);
        return Err(failed(anyhow!("mclo.gs answered {status}").context(code)));
    }
    // It answers with the whole log's facts and never with the log.
    let mut body = Vec::new();
    while let Some(part) = response
        .chunk()
        .await
        .map_err(|error| failed(error.into()))?
    {
        body.extend_from_slice(&part);
        if body.len() > MAX_ANSWER {
            break;
        }
    }
    let answer = serde_json::from_slice::<Answer>(&body)
        .with_context(|| format!("mclo.gs answered {status} with something else"))
        .context(ErrorCode::BadResponse);
    let answer = answer.map_err(failed)?;
    if !status.is_success() || !answer.success {
        let why = answer.error.unwrap_or_default();
        let refused = anyhow!("mclo.gs answered {status}: {why:?}");
        return Err(failed(refused.context(ErrorCode::LogShareRefused)));
    }
    Ok(answer)
}

#[cfg(test)]
mod tests;
