//! What a shared or synced pack deserves a warning for before it is
//! installed: files Quadrant has no hash for, mods that download from a link
//! instead of a provider's CDN, and files someone else uploaded to Quadrant.

use std::collections::HashSet;

use gpui::{
    Div, ElementId, FontWeight, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, div, rems,
};
use gpui_component::v_flex;
use quadrant_core::{
    models::{InstalledMod, ModSource},
    modpacks::review::review_incoming_mods,
};

use crate::{i18n::t, pages::content_words, theme, widgets};

/// A mod a warning names, and the host its file downloads from (empty when
/// the link doesn't parse).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reviewed {
    pub name: String,
    pub host: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Review {
    /// Mods that download from an arbitrary link.
    pub online: Vec<Reviewed>,
    /// Mods without a file hash, so their files can't be verified.
    pub unverified: Vec<Reviewed>,
    /// Files an account other than this one uploaded to Quadrant.
    pub uploaded: Vec<Reviewed>,
    /// Whether `online` has a resource pack or shader.
    has_online_packs: bool,
}

impl Review {
    /// Reviews a whole pack, as nothing of it is installed yet. An Online mod
    /// without a hash is in both lists. `own_uploads` holds the SHA-512s of
    /// the signed-in account's uploads, which need no warning.
    pub fn of(mods: &[InstalledMod], own_uploads: &HashSet<String>) -> Self {
        let found = review_incoming_mods(&[], mods, own_uploads);
        let reviewed = |mods: Vec<InstalledMod>| mods.iter().map(reviewed).collect();
        Self {
            has_online_packs: content_words::has_packs(&found.online),
            online: reviewed(found.online),
            unverified: reviewed(found.unverified),
            uploaded: reviewed(found.uploaded_by_others),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.online.is_empty() && self.unverified.is_empty() && self.uploaded.is_empty()
    }
}

/// Whether a review of `mods` depends on whose uploads they are.
pub fn has_uploaded_mods(mods: &[InstalledMod]) -> bool {
    mods.iter().any(|mod_| mod_.source == ModSource::Quadrant)
}

fn reviewed(installed: &InstalledMod) -> Reviewed {
    Reviewed {
        name: installed.display_name().to_string(),
        host: url::Url::parse(&installed.download_url)
            .ok()
            .and_then(|url| url.host_str().map(str::to_string))
            .unwrap_or_default(),
    }
}

/// "Name (host)" for an Online mod, its name alone otherwise.
fn line(mod_: &Reviewed, with_host: bool) -> SharedString {
    if with_host && !mod_.host.is_empty() {
        format!("{} ({})", mod_.name, mod_.host).into()
    } else {
        mod_.name.clone().into()
    }
}

/// The warnings `review` earns, each with the mods it names under it, which
/// scroll where there are many. `id` tells those of one screen apart.
pub fn warnings(id: &str, review: &Review) -> Vec<Div> {
    let warning = |which: &str, text: SharedString, mods: &[Reviewed], with_host: bool| {
        (!mods.is_empty()).then(|| {
            let names: Vec<_> = mods.iter().map(|mod_| line(mod_, with_host)).collect();
            v_flex().w_full().child(widgets::note(text)).child(
                div()
                    .id(ElementId::Name(format!("{id}-{which}").into()))
                    // Under the text beside the icon.
                    .pl(rems(1.625))
                    .max_h(rems(8.))
                    .overflow_y_scroll()
                    .text_left()
                    .text_sm()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme::palette().text_muted)
                    .child(names.join(", ")),
            )
        })
    };
    let from_links = match review.has_online_packs {
        true => "reviewOnlineFilesWarning",
        false => "reviewOnlineWarning",
    };
    let warnings = [
        warning(
            "unverified",
            t("reviewUnverifiedWarning"),
            &review.unverified,
            false,
        ),
        warning("online", t(from_links), &review.online, true),
        warning(
            "uploaded",
            t("reviewUploadedWarning"),
            &review.uploaded,
            false,
        ),
    ];
    warnings.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, source: ModSource, url: &str, sha512: Option<&str>) -> InstalledMod {
        let mut installed = InstalledMod::minimal(id.into(), source, url.into());
        installed.sha512 = sha512.map(Into::into);
        installed
    }

    #[test]
    fn online_mods_name_their_host_and_unhashed_files_are_unverified() {
        let mut named = entry(
            "x",
            ModSource::Online,
            "https://files.example.com/a/linked.jar",
            None,
        );
        named.name = "Linked".into();
        let review = Review::of(
            &[
                entry(
                    "sodium",
                    ModSource::Modrinth,
                    "https://cdn.modrinth.com/data/s/sodium.jar",
                    Some("ab"),
                ),
                entry(
                    "old",
                    ModSource::CurseForge,
                    "https://edge.forgecdn.net/files/1/2/old.jar",
                    None,
                ),
                named,
            ],
            &HashSet::new(),
        );
        let linked = Reviewed {
            name: "Linked".into(),
            host: "files.example.com".into(),
        };
        assert_eq!(review.online, std::slice::from_ref(&linked));
        assert_eq!(
            review.unverified,
            [
                Reviewed {
                    name: "old".into(),
                    host: "edge.forgecdn.net".into(),
                },
                linked.clone(),
            ]
        );
        assert_eq!(line(&linked, true), "Linked (files.example.com)");
        assert_eq!(line(&linked, false), "Linked");
    }

    #[test]
    fn a_pack_of_hashed_provider_files_needs_no_review() {
        let review = Review::of(
            &[entry(
                "sodium",
                ModSource::Modrinth,
                "https://cdn.modrinth.com/data/s/sodium.jar",
                Some("ab"),
            )],
            &HashSet::new(),
        );
        assert!(review.is_empty());
        assert!(Review::of(&[], &HashSet::new()).is_empty());
    }

    #[test]
    fn uploaded_files_are_reviewed_unless_this_account_uploaded_them() {
        let upload = |name: &str, sha512: &str| {
            let mut installed = entry(
                sha512,
                ModSource::Quadrant,
                &format!(
                    "https://api.usequadrant.dev/api/v3/quadrant/uploads/files/{sha512}/{name}"
                ),
                Some(sha512),
            );
            installed.name = name.into();
            installed
        };
        let mods = [upload("Mine.jar", "aa"), upload("Theirs.jar", "bb")];
        let names = |review: Review| {
            review
                .uploaded
                .into_iter()
                .map(|reviewed| reviewed.name)
                .collect::<Vec<_>>()
        };
        assert!(has_uploaded_mods(&mods));

        let own = HashSet::from(["aa".to_string()]);
        assert_eq!(names(Review::of(&mods, &own)), ["Theirs.jar"]);
        // Signed out, or the account's uploads couldn't be read.
        assert_eq!(
            names(Review::of(&mods, &HashSet::new())),
            ["Mine.jar", "Theirs.jar"]
        );
        assert!(Review::of(&mods[..1], &own).is_empty());
    }
}
