//! How the app takes the links it is handed. What a link asks for is
//! [`quadrant_core::links`]' to say; `app.rs` does it.

use quadrant_core::links::Link;
use url::Url;

/// What a batch of links comes to, in order: links that aren't Quadrant's are
/// skipped, and everything but a `curseforge:` install ends the batch. One that
/// can't be read counts as unsupported.
pub fn plan(urls: &[String]) -> Vec<Link> {
    let mut links = Vec::new();
    for raw in urls {
        let link = Link::parse(raw).unwrap_or(Link::Unsupported);
        if link == Link::Foreign {
            continue;
        }
        let more = matches!(link, Link::Mod(_))
            && Url::parse(raw).is_ok_and(|url| url.scheme() == "curseforge");
        links.push(link);
        if !more {
            break;
        }
    }
    links
}

/// A link as the log may show it: scheme and host only. A sign-in link
/// carries its code and state, and a share link its share code.
pub fn redacted(raw: &str) -> String {
    match Url::parse(raw) {
        Ok(url) => format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default()),
        Err(_) => "an unreadable link".to_string(),
    }
}

/// What following `link` does, for the log; its contents stay out of it.
pub fn describe(link: &Link) -> &'static str {
    match link {
        Link::Mod(_) => "install a mod",
        Link::LocalModpack(_) => "show a modpack",
        Link::SignIn(_) => "finish a sign-in",
        Link::SharedModpack(_) => "import a shared modpack",
        Link::Play(_) => "join a friend's world",
        Link::Unsupported => "report an unsupported link",
        Link::Foreign => "ignore the link",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quadrant_core::{links::ModLink, models::ModSource};

    fn project(source: ModSource, id: &str) -> Link {
        Link::Mod(ModLink {
            source,
            id: id.into(),
            file_id: None,
        })
    }

    #[test]
    fn the_log_sees_a_links_scheme_and_host_only() {
        let login = "quadrantnext://login?code=secret&state=abc";
        assert_eq!(redacted(login), "quadrantnext://login");
        assert_eq!(
            redacted("https://usequadrant.dev/modpack/AbC123"),
            "https://usequadrant.dev"
        );
        assert_eq!(redacted("not a url"), "an unreadable link");
        assert_eq!(describe(&Link::parse(login).unwrap()), "finish a sign-in");
    }

    #[test]
    fn the_packages_register_every_scheme() {
        let schemes = ["quadrantnext", "curseforge", "modrinth"];
        let quoted = schemes.map(|scheme| format!("\"{scheme}\""));
        let manifest = include_str!("../Cargo.toml");
        assert!(
            manifest.contains(&format!("schemes = [{}]", quoted.join(", "))),
            "Cargo.toml's deep-link-protocols"
        );
        let desktop = include_str!("../packaging/linux/quadrant_next.desktop");
        let handlers = schemes.map(|scheme| format!("x-scheme-handler/{scheme};"));
        assert!(
            desktop.contains(&format!("MimeType={}", handlers.concat())),
            "{desktop}"
        );
        assert!(desktop.contains("Exec=quadrant_next %U"), "{desktop}");
    }

    #[test]
    fn a_batch_skips_foreign_links_and_stops_where_the_desktop_app_does() {
        let urls = |list: &[&str]| list.iter().map(|url| url.to_string()).collect::<Vec<_>>();
        assert_eq!(
            plan(&urls(&[
                "mailto:a@b.c",
                "curseforge://install?addonId=1",
                "curseforge://install?addonId=2",
                "modrinth://mod/sodium",
                "modrinth://mod/lithium",
            ])),
            [
                project(ModSource::CurseForge, "1"),
                project(ModSource::CurseForge, "2"),
                project(ModSource::Modrinth, "sodium"),
            ]
        );
        assert_eq!(
            plan(&urls(&[
                "quadrantnext://curseforge?addonId=1",
                "modrinth://mod/sodium"
            ])),
            [project(ModSource::CurseForge, "1")]
        );
        assert_eq!(
            plan(&urls(&["not a url", "modrinth://mod/sodium"])),
            [Link::Unsupported]
        );
        assert_eq!(
            plan(&urls(&[
                "https://usequadrant.dev/modpack/1234567",
                "modrinth://mod/a"
            ])),
            [Link::SharedModpack("1234567".into())]
        );
        assert!(plan(&urls(&["C:\\Users\\someone\\file.txt"])).is_empty());
    }
}
