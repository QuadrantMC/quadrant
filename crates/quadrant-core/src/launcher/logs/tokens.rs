//! Access tokens in what the game writes itself, where nobody knows the token
//! to look for any more.

use std::{borrow::Cow, sync::LazyLock};

use regex::{Captures, Regex};

/// Stands for what was hidden.
const HIDDEN: &str = "********";

/// A token after what it comes after: the option since 1.6, in a command line
/// or a printed list, what older versions have in its place, and its name in
/// JSON. The last kind is a token by its own look, as Minecraft's are now. A game
/// without an account gets `0`, which is none.
static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"(--accessToken[\s,=]+|\btoken:|"(?:access|auth|refresh)_?[tT]oken"\s*:\s*")"#,
        r#"([^\s,:"\])]{2,})"#,
        r"|\beyJ[\w-]{8,}\.[\w-]{8,}\.[\w-]*",
    ))
    .expect("a valid pattern")
});

/// `text` without the access tokens in it.
pub fn without_tokens(text: &str) -> Cow<'_, str> {
    TOKENS.replace_all(text, |found: &Captures<'_>| {
        let before = found.get(1).map_or("", |before| before.as_str());
        format!("{before}{HIDDEN}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_is_found_wherever_a_game_writes_it() {
        for (text, hidden) in [
            (
                "--accessToken abc.d-e --x y",
                "--accessToken ******** --x y",
            ),
            (
                "[--accessToken, abc, --x]",
                "[--accessToken, ********, --x]",
            ),
            (
                "(Session ID is token:abc:0123)",
                "(Session ID is token:********:0123)",
            ),
            (r#"{"authToken":"abc"}"#, r#"{"authToken":"********"}"#),
            (
                r#"{"access_token": "abc"}"#,
                r#"{"access_token": "********"}"#,
            ),
            (
                "sent eyJhbGciOiJIUzI1.eyJzdWIiOiIxMjM0.SflKx-wRJ_SM to",
                "sent ******** to",
            ),
        ] {
            assert_eq!(without_tokens(text), hidden);
        }
        for text in [
            "Invalid token: a b",
            "--accessToken 0 --x",
            "accessToken",
            "eyJ.a.b",
            "",
        ] {
            assert!(matches!(without_tokens(text), Cow::Borrowed(same) if same == text));
        }
    }
}
