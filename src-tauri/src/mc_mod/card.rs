//! The React app's mod: a project with what its card shows and offers.

use quadrant_core::{models::UniversalModFile, providers::Project};
use serde::{Deserialize, Serialize};

/// A project as a card. Its `downloadable` says whether the card offers the
/// download, not only whether the author allows it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mod {
    #[serde(flatten)]
    pub project: Project,
    pub show_previous_version: bool,
    pub new_version: Option<UniversalModFile>,
    pub deleteable: bool,
    pub autoinstallable: bool,
    pub selectable: bool,
    pub modpack: Option<String>,
    pub select_url: Option<String>,
}

/// What React shows for a project without an icon.
const NO_ICON: &str = "https://github.com/QuadrantMC/quadrant/raw/next/public/logoNoBg.png";

/// What a page looks up, with the buttons it wants on the card.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GetModArgs {
    pub id: String,
    pub downloadable: bool,
    pub show_previous_version: bool,
    pub deletable: bool,
    pub modpack: String,
    pub selectable: bool,
    pub select_url: Option<String>,
}

impl Mod {
    /// A search result. `suits` says whether it goes into the current modpack
    /// without the install page.
    pub fn found(mut project: Project, suits: bool) -> Self {
        if project.mod_icon_url.is_empty() {
            project.mod_icon_url = NO_ICON.to_string();
        }
        Self {
            autoinstallable: suits && project.distributable,
            project,
            show_previous_version: false,
            new_version: None,
            deleteable: false,
            selectable: false,
            modpack: None,
            select_url: None,
        }
    }

    pub fn dependency(project: Project) -> Self {
        Self {
            modpack: Some(String::new()),
            ..Self::found(project, false)
        }
    }

    pub fn looked_up(project: Project, args: GetModArgs) -> Self {
        Self {
            show_previous_version: args.show_previous_version,
            deleteable: args.deletable,
            selectable: args.selectable,
            modpack: Some(args.modpack),
            select_url: args.select_url,
            ..Self::found(
                Project {
                    id: args.id,
                    distributable: args.downloadable && project.distributable,
                    ..project
                },
                false,
            )
        }
    }

    /// The card in the update list, or `None` when it isn't listed there:
    /// `newest` is the file its provider has for the pack, `installed` the
    /// download URL of the one the pack has.
    pub fn updated(
        mut self,
        newest: Option<UniversalModFile>,
        installed: Option<&str>,
        show_unupgradeable: bool,
    ) -> Option<Self> {
        let barred = newest.as_ref().is_some_and(UniversalModFile::is_barred);
        let newest = newest.filter(|_| !barred);
        let another = installed
            .zip(newest.as_ref())
            .map(|(installed, file)| installed != file.download_url);
        if !show_unupgradeable && (barred || another == Some(false)) {
            return None;
        }
        self.project.distributable |= another == Some(true);
        Some(Self {
            show_previous_version: true,
            deleteable: false,
            // Nobody has a newer file for a link or an upload.
            autoinstallable: self.project.source.site().is_some(),
            new_version: newest,
            ..self
        })
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::{ModSource, ModType};
    use serde_json::{Value, json};

    use super::*;

    fn sodium() -> Project {
        Project {
            name: "Sodium".into(),
            id: "AANobbMI".into(),
            download_count: 7,
            version: "two".into(),
            date_modified: "2026-01-02T00:00:00Z".into(),
            mod_type: ModType::Mod,
            source: ModSource::Modrinth,
            slug: "sodium".into(),
            thumbnail_urls: vec!["https://cdn.modrinth.com/shot.png".into()],
            url: "https://modrinth.com/mod/sodium".into(),
            description: "Fast".into(),
            license: "MIT".into(),
            mod_icon_url: "https://cdn.modrinth.com/icon.png".into(),
            distributable: true,
        }
    }

    /// What React gets for [`sodium`], with the card's own fields in `card`.
    fn json_with(card: Value) -> Value {
        let mut json = json!({
            "name": "Sodium",
            "id": "AANobbMI",
            "downloadCount": 7,
            "version": "two",
            "dateModified": "2026-01-02T00:00:00Z",
            "modType": "Mod",
            "source": "ModSource.modRinth",
            "slug": "sodium",
            "thumbnailUrls": ["https://cdn.modrinth.com/shot.png"],
            "url": "https://modrinth.com/mod/sodium",
            "description": "Fast",
            "license": "MIT",
            "modIconUrl": "https://cdn.modrinth.com/icon.png",
        });
        let fields = json.as_object_mut().unwrap();
        fields.extend(card.as_object().unwrap().clone());
        json
    }

    fn looked_up() -> Mod {
        let args = json!({
            "id": "AANobbMI",
            "downloadable": false,
            "showPreviousVersion": false,
            "deletable": true,
            "versionTarget": "1.21.1",
            "modLoader": "Fabric",
            "modpack": "Alpha",
            "selectable": false,
            "selectUrl": "https://x",
        });
        Mod::looked_up(sodium(), serde_json::from_value(args).unwrap())
    }

    #[test]
    fn a_search_result_is_what_react_reads() {
        let card = |suits, distributable| {
            let project = Project {
                distributable,
                ..sodium()
            };
            serde_json::to_value(Mod::found(project, suits)).unwrap()
        };
        let expected = |autoinstallable: bool, downloadable: bool| {
            json_with(json!({
                "downloadable": downloadable,
                "showPreviousVersion": false,
                "newVersion": null,
                "deleteable": false,
                "autoinstallable": autoinstallable,
                "selectable": false,
                "modpack": null,
                "selectUrl": null,
            }))
        };
        assert_eq!(card(true, true), expected(true, true));
        assert_eq!(card(false, true), expected(false, true));
        assert_eq!(card(true, false), expected(false, false));

        let dependency = serde_json::to_value(Mod::dependency(sodium())).unwrap();
        let mut plain = expected(false, true);
        plain["modpack"] = json!("");
        assert_eq!(dependency, plain);
    }

    #[test]
    fn a_project_without_an_icon_gets_quadrants_logo() {
        let project = Project {
            mod_icon_url: String::new(),
            ..sodium()
        };
        let card = serde_json::to_value(Mod::found(project, false)).unwrap();
        assert_eq!(card["modIconUrl"], NO_ICON);
    }

    #[test]
    fn a_looked_up_project_is_what_react_reads() {
        assert_eq!(
            serde_json::to_value(looked_up()).unwrap(),
            json_with(json!({
                "downloadable": false,
                "showPreviousVersion": false,
                "newVersion": null,
                "deleteable": true,
                "autoinstallable": false,
                "selectable": false,
                "modpack": "Alpha",
                "selectUrl": "https://x",
            }))
        );
    }

    #[test]
    fn an_update_check_answers_what_react_reads() {
        const NEW: &str = "https://cdn.modrinth.com/new.jar";
        // React hands the card it got back.
        let card: Mod = serde_json::from_value(serde_json::to_value(looked_up()).unwrap()).unwrap();
        let check = |url: &str, installed, show| {
            let newest = UniversalModFile {
                id: None,
                file_name: "new.jar".into(),
                download_url: url.into(),
                sha1: "1".into(),
                sha512: Some("512".into()),
                size: 5,
            };
            serde_json::to_value(card.clone().updated(Some(newest), installed, show)).unwrap()
        };
        let expected = |downloadable: bool, new_version: Value| {
            json_with(json!({
                "downloadable": downloadable,
                "showPreviousVersion": true,
                "newVersion": new_version,
                "deleteable": false,
                "autoinstallable": true,
                "selectable": false,
                "modpack": "Alpha",
                "selectUrl": "https://x",
            }))
        };
        let file = json!({
            "id": null,
            "file_name": "new.jar",
            "download_url": NEW,
            "sha1": "1",
            "sha512": "512",
            "size": 5,
        });
        let old = Some("https://cdn.modrinth.com/old.jar");
        for show in [false, true] {
            assert_eq!(check(NEW, old, show), expected(true, file.clone()));
            assert_eq!(check(NEW, None, show), expected(false, file.clone()));
        }
        assert_eq!(check(NEW, Some(NEW), false), Value::Null);
        assert_eq!(check(NEW, Some(NEW), true), expected(false, file));
        assert_eq!(check("", old, false), Value::Null);
        assert_eq!(check("", old, true), expected(false, Value::Null));

        let mut link = card.clone();
        link.project.source = ModSource::Online;
        let mut listed = expected(false, Value::Null);
        listed["source"] = json!("ModSource.online");
        listed["autoinstallable"] = json!(false);
        let link = link.updated(None, old, false);
        assert_eq!(serde_json::to_value(link).unwrap(), listed);
    }
}
