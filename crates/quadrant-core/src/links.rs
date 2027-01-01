//! The links Quadrant answers: the `curseforge:`, `modrinth:` and
//! `quadrantnext:` schemes its installers register, and Quadrant Share's
//! `https://usequadrant.dev/modpack/<code>` and `/play#<code>`. Only what a link says; a program
//! decides what to do about it.

use std::fmt::{self, Display};

use url::{ParseError, Url};

use crate::{models::ModSource, providers::Provider};

/// What a link asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Link {
    /// To install a mod or a pack.
    Mod(ModLink),
    /// To finish a sign-in: the browser's way back from Quadrant ID.
    SignIn(SignInLink),
    /// To import the modpack shared under this code.
    SharedModpack(String),
    /// To show the modpack of this name on this computer.
    LocalModpack(String),
    /// To join a friend's world. A build or an account that can't play together
    /// takes it for [`Self::Foreign`].
    Play(PlayCode),
    /// Nothing Quadrant can do, although the link is one of its own.
    Unsupported,
    /// Nothing of Quadrant's.
    Foreign,
}

/// A project a link points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModLink {
    pub source: ModSource,
    pub id: String,
    /// A specific file to install instead of picking a version.
    pub file_id: Option<String>,
}

/// Quadrant ID's answer to a sign-in. Whoever follows it still checks `state`
/// against the sign-in it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignInLink {
    pub state: Option<String>,
    pub code: Option<String>,
    pub redirect_uri: String,
}

impl Link {
    /// Reads `raw`; an error if it isn't a URL at all.
    pub fn parse(raw: &str) -> Result<Self, ParseError> {
        let url = Url::parse(raw)?;
        Ok(match url.scheme() {
            "curseforge" => curseforge(&url),
            "modrinth" => modrinth(&url),
            "quadrantnext" => quadrant(raw, &url),
            "https" => match parse_share_code(raw) {
                Some(code) => Self::SharedModpack(code),
                None => play_page(&url),
            },
            _ => Self::Foreign,
        })
    }

    fn project(source: ModSource, id: String, file_id: Option<String>) -> Self {
        if id.is_empty() {
            return Self::Unsupported;
        }
        Self::Mod(ModLink {
            source,
            id,
            file_id,
        })
    }
}

fn curseforge(url: &Url) -> Link {
    if action(url) != "install" {
        return Link::Unsupported;
    }
    let id = first_of(url, &["addonId"]).unwrap_or_default();
    Link::project(ModSource::CurseForge, id, query(url, "fileId"))
}

fn modrinth(url: &Url) -> Link {
    let mut parts: Vec<&str> = url.host_str().into_iter().chain(path_parts(url)).collect();
    parts.retain(|part| !part.is_empty());
    // A wrapped website link, such as modrinth://https://modrinth.com/mod/sodium.
    for wrapper in ["https", "modrinth.com"] {
        if parts
            .first()
            .is_some_and(|part| part.eq_ignore_ascii_case(wrapper))
        {
            parts.remove(0);
        }
    }
    match parts.as_slice() {
        [kind, id, ..]
            if ["mod", "resourcepack", "shader"].contains(&kind.to_lowercase().as_str()) =>
        {
            Link::project(ModSource::Modrinth, id.to_string(), None)
        }
        _ => Link::Unsupported,
    }
}

fn quadrant(raw: &str, url: &Url) -> Link {
    let action = action(url);
    if action == "login" || url.path().split('/').any(|part| part == "login") {
        return Link::SignIn(SignInLink {
            state: query(url, "state"),
            code: query(url, "code"),
            // As it was sent: the server compares it with the one it was
            // given, and parsing may have normalised it.
            redirect_uri: raw.split(['?', '#']).next().unwrap_or_default().to_string(),
        });
    }
    let source = match action.as_str() {
        "modrinth" => ModSource::Modrinth,
        "curseforge" => ModSource::CurseForge,
        "modpack" => {
            return match first_of(url, &["code", "sharedCode"]).or_else(|| path_value(url)) {
                Some(code) if !code.is_empty() => Link::SharedModpack(code),
                _ => match query(url, "name") {
                    Some(name) if !name.is_empty() => Link::LocalModpack(name),
                    _ => Link::Unsupported,
                },
            };
        }
        "play" => {
            let code = query(url, "code");
            let code = code.as_deref().and_then(PlayCode::parse);
            return code.map_or(Link::Unsupported, Link::Play);
        }
        _ => return Link::Foreign,
    };
    let id = first_of(url, &["modId", "addonId"])
        .or_else(|| path_value(url))
        .unwrap_or_default();
    Link::project(source, id, query(url, "fileId"))
}

/// The code is after the `#`, so that no server sees it.
fn play_page(url: &Url) -> Link {
    if !is_website(url) || url.path().trim_end_matches('/') != "/play" {
        return Link::Foreign;
    }
    let code = url.fragment().and_then(PlayCode::parse);
    code.map_or(Link::Unsupported, Link::Play)
}

fn is_website(url: &Url) -> bool {
    matches!(
        url.host_str(),
        Some("usequadrant.dev" | "www.usequadrant.dev")
    )
}

/// What a `quadrantnext:` or `curseforge:` link asks for: its host, or the
/// first part of its path where it has none.
fn action(url: &Url) -> String {
    host(url)
        .or_else(|| path_parts(url).next())
        .unwrap_or_default()
        .to_lowercase()
}

/// The part of the path after the action.
fn path_value(url: &Url) -> Option<String> {
    path_parts(url)
        .nth(usize::from(host(url).is_none()))
        .map(|part| part.trim().to_string())
}

fn host(url: &Url) -> Option<&str> {
    url.host_str().filter(|host| !host.is_empty())
}

fn path_parts(url: &Url) -> impl Iterator<Item = &str> {
    url.path().split('/').filter(|part| !part.trim().is_empty())
}

/// The first value of `key` in the query, decoded.
fn query(url: &Url, key: &str) -> Option<String> {
    url.query_pairs()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.into_owned())
}

/// The value of the first of `keys` the query has.
fn first_of(url: &Url, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| query(url, key))
        .map(|value| value.trim().to_string())
}

/// The link that opens the modpack shared under `code`.
pub fn share_link(code: impl Display) -> String {
    format!("https://usequadrant.dev/modpack/{code}")
}

/// The link that shows the modpack `name` on the computer it is opened on.
pub fn local_modpack_link(name: &str) -> String {
    app_link("modpack", "name", name)
}

/// The link that opens a project's install page in the app.
pub fn project_link(provider: Provider, id: &str) -> String {
    let action = match provider {
        Provider::CurseForge => "curseforge",
        Provider::Modrinth => "modrinth",
    };
    app_link(action, "modId", id)
}

fn app_link(action: &str, key: &str, value: &str) -> String {
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair(key, value)
        .finish();
    format!("quadrantnext://{action}?{query}")
}

/// The code in a bare seven-digit code or a share link.
pub fn parse_share_code(input: &str) -> Option<String> {
    let input = input.trim();
    let is_code = |code: &str| code.len() == 7 && code.bytes().all(|byte| byte.is_ascii_digit());
    if is_code(input) {
        return Some(input.to_string());
    }
    let url = Url::parse(input).ok()?;
    if !is_website(&url) {
        return None;
    }
    let code = url.path().strip_prefix("/modpack/")?.trim_end_matches('/');
    is_code(code).then(|| code.to_string())
}

/// Lets whoever has it ask to join a world: ten characters of Crockford's
/// base32.
#[derive(Clone, PartialEq, Eq)]
pub struct PlayCode(String);

impl PlayCode {
    const LENGTH: usize = 10;
    const ALPHABET: &str = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

    /// Reads a code as people type it: in either case, with dashes and spaces,
    /// and with the letters that look like a digit.
    pub fn parse(text: &str) -> Option<Self> {
        let mut code = String::with_capacity(Self::LENGTH);
        for typed in text.chars() {
            let read = match typed.to_ascii_uppercase() {
                '-' => continue,
                space if space.is_whitespace() => continue,
                'O' => '0',
                'I' | 'L' => '1',
                other => other,
            };
            if !Self::ALPHABET.contains(read) || code.len() == Self::LENGTH {
                return None;
            }
            code.push(read);
        }
        (code.len() == Self::LENGTH).then_some(Self(code))
    }

    /// [`Self::parse`] for what somebody pasted, which can be a whole link.
    pub fn from_input(input: &str) -> Option<Self> {
        Self::parse(input).or_else(|| match Link::parse(input.trim()) {
            Ok(Link::Play(code)) => Some(code),
            _ => None,
        })
    }

    /// As the API takes it, without the dash.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The link that opens it for whoever gets it.
    pub fn link(&self) -> String {
        format!("https://usequadrant.dev/play#{self}")
    }
}

impl Display for PlayCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (first, second) = self.0.split_at(Self::LENGTH / 2);
        write!(f, "{first}-{second}")
    }
}

/// Whoever reads a log could use it.
impl fmt::Debug for PlayCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PlayCode(..)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_play_link_brings_its_code() {
        let code = PlayCode::parse("01abc-defgh").unwrap();
        assert_eq!(
            (code.as_str(), code.to_string().as_str()),
            ("01ABCDEFGH", "01ABC-DEFGH")
        );
        for raw in [
            "quadrantnext://play?code=01ABCDEFGH",
            "quadrantnext://play/?code=oIabc-defgh",
            "https://usequadrant.dev/play#01ABC-DEFGH",
            "https://www.usequadrant.dev/play/#01abcdefgh",
            &code.link(),
        ] {
            assert_eq!(parsed(raw), Link::Play(code.clone()), "{raw}");
            assert_eq!(PlayCode::from_input(raw).as_ref(), Some(&code), "{raw}");
        }
        for raw in [
            "quadrantnext://play",
            "quadrantnext://play?code=01ABC",
            "https://usequadrant.dev/play",
            "https://usequadrant.dev/play#01ABC-DEFGU",
            "https://usequadrant.dev/play?code=01ABCDEFGH",
        ] {
            assert_eq!(parsed(raw), Link::Unsupported, "{raw}");
        }
        for raw in [
            "https://evil.example.com/play#01ABCDEFGH",
            "https://usequadrant.dev/playing#01ABCDEFGH",
        ] {
            assert_eq!(parsed(raw), Link::Foreign, "{raw}");
        }
        assert!(!format!("{:?}", Link::Play(code)).contains("ABC"));
    }

    #[test]
    fn a_play_code_is_read_as_people_type_it() {
        for text in [" O1ABC DEFGH ", "0labc-defgh", "01ABCDEFGH"] {
            assert_eq!(PlayCode::parse(text).unwrap().as_str(), "01ABCDEFGH");
        }
        for text in [
            "",
            "01ABCDEFG",
            "01ABCDEFGH0",
            "01ABC_DEFGH",
            "01ABCDEFG\u{130}",
        ] {
            assert_eq!(PlayCode::parse(text), None, "{text:?}");
        }
    }

    fn parsed(raw: &str) -> Link {
        Link::parse(raw).unwrap()
    }

    fn project(source: ModSource, id: &str, file_id: Option<&str>) -> Link {
        Link::Mod(ModLink {
            source,
            id: id.into(),
            file_id: file_id.map(str::to_string),
        })
    }

    fn shared(code: &str) -> Link {
        Link::SharedModpack(code.into())
    }

    #[test]
    fn curseforge_links_install_a_file() {
        assert_eq!(
            parsed("curseforge://install?addonId=238222&fileId=99"),
            project(ModSource::CurseForge, "238222", Some("99"))
        );
        for raw in [
            "curseforge://open?addonId=1",
            "curseforge://install",
            "curseforge://install?addonId=%20",
        ] {
            assert_eq!(parsed(raw), Link::Unsupported, "{raw}");
        }
    }

    #[test]
    fn modrinth_links_name_the_project() {
        for raw in [
            "modrinth://mod/sodium",
            "modrinth://mod/sodium/",
            "modrinth:///mod/sodium",
            "modrinth://modrinth.com/mod/sodium",
            "modrinth://https://modrinth.com/mod/sodium",
        ] {
            assert_eq!(
                parsed(raw),
                project(ModSource::Modrinth, "sodium", None),
                "{raw}"
            );
        }
        for (raw, id) in [
            ("modrinth://resourcepack/faithful", "faithful"),
            ("modrinth://shader/complementary", "complementary"),
        ] {
            assert_eq!(parsed(raw), project(ModSource::Modrinth, id, None));
        }
        for raw in [
            "modrinth://user/jellysquid",
            "modrinth://mod",
            "modrinth://mod/",
            "modrinth:///mod/",
            "modrinth://user/mod-fan",
            "modrinth://unsupported-mod/sodium",
        ] {
            assert_eq!(parsed(raw), Link::Unsupported, "{raw}");
        }
    }

    #[test]
    fn quadrants_login_link_answers_a_sign_in() {
        assert_eq!(
            parsed("quadrantnext://login?state=abc&code=xyz#fragment"),
            Link::SignIn(SignInLink {
                state: Some("abc".into()),
                code: Some("xyz".into()),
                redirect_uri: "quadrantnext://login".into(),
            })
        );
    }

    #[test]
    fn quadrants_mod_links_take_the_id_from_the_query_then_the_path() {
        for (raw, source, id, file_id) in [
            (
                "quadrantnext://modrinth?modId=sodium",
                ModSource::Modrinth,
                "sodium",
                None,
            ),
            (
                "quadrantnext://modrinth/sodium",
                ModSource::Modrinth,
                "sodium",
                None,
            ),
            (
                "quadrantnext:///modrinth/sodium",
                ModSource::Modrinth,
                "sodium",
                None,
            ),
            (
                "quadrantnext://curseforge?addonId=1&fileId=2",
                ModSource::CurseForge,
                "1",
                Some("2"),
            ),
            (
                "quadrantnext:///curseforge/238222",
                ModSource::CurseForge,
                "238222",
                None,
            ),
        ] {
            assert_eq!(parsed(raw), project(source, id, file_id), "{raw}");
        }
        for raw in ["quadrantnext://modrinth", "quadrantnext://modpack"] {
            assert_eq!(parsed(raw), Link::Unsupported, "{raw}");
        }
        assert_eq!(parsed("quadrantnext://mystery"), Link::Foreign);
    }

    #[test]
    fn shared_modpacks_come_from_quadrant_only() {
        for (raw, code) in [
            ("quadrantnext://modpack?code=1234567", "1234567"),
            ("quadrantnext://modpack?sharedCode=222", "222"),
            ("https://usequadrant.dev/modpack/1234567", "1234567"),
            ("https://www.usequadrant.dev/modpack/7654321", "7654321"),
        ] {
            assert_eq!(parsed(raw), shared(code), "{raw}");
        }
        for raw in [
            "https://usequadrant.dev/modpack/12",
            "https://evil.example.com/modpack/1234567",
            "mailto:someone@example.com",
        ] {
            assert_eq!(parsed(raw), Link::Foreign, "{raw}");
        }
        assert!(Link::parse("not a url").is_err());
    }

    #[test]
    fn a_projects_link_opens_its_install_page() {
        for provider in [Provider::CurseForge, Provider::Modrinth] {
            let link = project_link(provider, "238222");
            assert_eq!(parsed(&link), project(provider.into(), "238222", None));
        }
    }

    #[test]
    fn a_local_modpacks_link_keeps_its_name_whole() {
        for name in [
            "Alpha",
            "50% & more #1",
            "Мій $HOME + пак",
            " spaced ",
            "a?b=c",
        ] {
            let link = local_modpack_link(name);
            assert_eq!(parsed(&link), Link::LocalModpack(name.into()), "{link}");
        }
        assert_eq!(parsed("quadrantnext://modpack?name="), Link::Unsupported);
        assert_eq!(
            parsed("quadrantnext://modpack?name=Alpha&code=1234567"),
            shared("1234567")
        );
    }

    #[test]
    fn share_codes_come_bare_or_as_links() {
        for (input, code) in [
            ("1234567", "1234567"),
            ("  1234567  ", "1234567"),
            (share_link("1234567").as_str(), "1234567"),
            ("https://www.usequadrant.dev/modpack/7654321", "7654321"),
            ("https://usequadrant.dev/modpack/1234567/", "1234567"),
            ("  https://usequadrant.dev/modpack/1234567  ", "1234567"),
        ] {
            assert_eq!(parse_share_code(input).as_deref(), Some(code), "{input}");
        }
        for input in [
            "123456",
            "12345678",
            "https://usequadrant.dev/modpack/123456",
            "https://evil.example.com/modpack/1234567",
            "Alpha Pack",
        ] {
            assert_eq!(parse_share_code(input), None, "{input}");
        }
    }
}
