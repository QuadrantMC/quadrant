//! Reporting another user's content by email, after the desktop app's
//! `reportContent.ts`.

use quadrant_core::models::{InstalledModpack, ModSource};
use url::form_urlencoded;

pub const REPORT_EMAIL: &str = "report@usequadrant.dev";

/// Windows cuts off or refuses a longer link. The desktop app uses the same limit.
const MAX_LINK_LENGTH: usize = 1800;

/// Where the pack was opened from, so it can be found on the server.
#[derive(Clone, Copy, Default)]
pub struct PackOrigin<'a> {
    pub share_code: Option<&'a str>,
    pub sync_id: Option<&'a str>,
}

/// `%20` for a space, because mail apps show the `+` of a form encoding.
fn encode(text: &str) -> String {
    form_urlencoded::byte_serialize(text.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

fn link(body: &[String]) -> String {
    format!(
        "mailto:{REPORT_EMAIL}?subject={}&body={}",
        encode("Content report"),
        encode(&body.join("\r\n"))
    )
}

/// A draft email that names a pack and the uploaded files in it. The text is
/// English in every language, because Quadrant's staff read it.
pub fn report_link(modpack: &InstalledModpack, origin: PackOrigin) -> String {
    let name: String = modpack.name.chars().take(100).collect();
    let mut lines = vec![
        "Describe the problem here.".to_string(),
        String::new(),
        String::new(),
        "---".to_string(),
        format!(
            "Modpack: {name} ({}, {})",
            modpack.mod_loader, modpack.version
        ),
    ];
    if let Some(code) = origin.share_code {
        lines.push(format!("Share code: {code}"));
    }
    if let Some(id) = origin.sync_id {
        lines.push(format!("Quadrant Sync ID: {id}"));
    }
    let uploads = modpack
        .mods
        .iter()
        .filter(|each| each.source == ModSource::Quadrant);
    let mut draft = link(&lines);
    for (index, upload) in uploads.enumerate() {
        if index == 0 {
            lines.push("Uploaded files:".to_string());
        }
        lines.push(upload.download_url.clone());
        let longer = link(&lines);
        if longer.len() > MAX_LINK_LENGTH {
            break;
        }
        draft = longer;
    }
    draft
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::{InstalledMod, InstalledModpack, ModLoader, ModSource};
    use url::Url;

    use super::{PackOrigin, report_link};

    fn upload(index: usize) -> InstalledMod {
        let hash = index.to_string().repeat(128);
        InstalledMod::minimal(
            hash.clone(),
            ModSource::Quadrant,
            format!(
                "https://api.usequadrant.dev/api/v3/quadrant/uploads/files/{hash}/mod-{index}.jar"
            ),
        )
    }

    fn pack(mods: Vec<InstalledMod>) -> InstalledModpack {
        InstalledModpack {
            mod_config_version: "2".into(),
            quadrant_version: String::new(),
            name: "Моди & more".into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::Fabric,
            mods,
        }
    }

    fn body(link: &str) -> String {
        let link = Url::parse(link).unwrap();
        assert_eq!(link.path(), "report@usequadrant.dev");
        link.query_pairs()
            .find(|(key, _)| key == "body")
            .unwrap()
            .1
            .into_owned()
    }

    #[test]
    fn a_report_names_the_pack_its_origin_and_its_uploaded_files() {
        let modrinth = InstalledMod::minimal(
            "sodium".into(),
            ModSource::Modrinth,
            "https://cdn.modrinth.com/sodium.jar".into(),
        );
        let link = report_link(
            &pack(vec![upload(1), modrinth]),
            PackOrigin {
                share_code: Some("1234567"),
                sync_id: None,
            },
        );
        assert!(!link.contains('+'), "{link}");
        let body = body(&link);
        assert!(
            body.contains("Modpack: Моди & more (Fabric, 1.21.1)"),
            "{body}"
        );
        assert!(body.contains("Share code: 1234567"), "{body}");
        assert!(body.contains("mod-1.jar"), "{body}");
        assert!(!body.contains("modrinth"), "{body}");
    }

    #[test]
    fn a_report_leaves_out_files_that_would_make_the_link_too_long() {
        let link = report_link(
            &pack((1..=9).map(upload).collect()),
            PackOrigin {
                share_code: None,
                sync_id: Some("sync-1"),
            },
        );
        assert!(link.len() <= 1800, "{}", link.len());
        let body = body(&link);
        assert!(body.contains("Quadrant Sync ID: sync-1"), "{body}");
        assert!(body.contains("mod-1.jar"), "{body}");
        assert!(!body.contains("mod-9.jar"), "{body}");
        let none = report_link(&pack(Vec::new()), PackOrigin::default());
        assert!(!none.contains("Uploaded"), "{none}");
    }
}
