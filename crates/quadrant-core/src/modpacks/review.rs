//! What to warn about before an incoming list of mods is installed.

use crate::models::{InstalledMod, ModSource};

/// The entries of an incoming mod list that deserve a warning before it is
/// installed over `current`, the list it replaces.
#[derive(Debug, Clone, Default)]
pub struct IncomingModsReview {
    /// New or changed entries that download from a link someone added, which
    /// can be any HTTPS host.
    pub online: Vec<InstalledMod>,
    /// New or changed entries with no `sha512`, so their files can not be
    /// verified. Packs shared from older versions have none at all.
    pub unverified: Vec<InstalledMod>,
    /// New or changed files uploaded to Quadrant by an account other than
    /// this one, which no provider published.
    pub uploaded_by_others: Vec<InstalledMod>,
}

/// Sorts out the incoming entries that are new or changed against `current`
/// (same id, source and download). Pass an empty `current` to review a whole
/// shared pack. `own_uploads` holds the SHA-512s of the signed-in account's
/// uploads; pass none when signed out, so every uploaded file is reviewed.
pub fn review_incoming_mods(
    current: &[InstalledMod],
    incoming: &[InstalledMod],
    own_uploads: &std::collections::HashSet<String>,
) -> IncomingModsReview {
    let mut review = IncomingModsReview::default();
    let changed = incoming.iter().filter(|mod_| {
        !current.iter().any(|existing| {
            existing.id == mod_.id
                && existing.source == mod_.source
                && existing.download_url == mod_.download_url
        })
    });
    for mod_ in changed {
        if mod_.source == ModSource::Online {
            review.online.push(mod_.clone());
        }
        // Judged by the hash the download is checked against, not the id a
        // shared manifest could copy from one of this account's uploads.
        let own = mod_
            .sha512
            .as_ref()
            .is_some_and(|hash| own_uploads.contains(hash));
        if mod_.source == ModSource::Quadrant && !own {
            review.uploaded_by_others.push(mod_.clone());
        }
        if mod_.sha512.is_none() {
            review.unverified.push(mod_.clone());
        }
    }
    review
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::online_mod;

    #[test]
    fn review_flags_only_new_or_changed_online_and_unhashed_entries() {
        let provider = |id: &str, url: &str| InstalledMod {
            sha512: Some("hash".to_string()),
            ..InstalledMod::minimal(id.to_string(), ModSource::Modrinth, url.to_string())
        };
        let unhashed = |id: &str, url: &str| InstalledMod {
            sha512: None,
            ..provider(id, url)
        };
        let online = |id: &str, url: &str| InstalledMod {
            sha512: Some("hash".to_string()),
            ..online_mod(id, url.to_string())
        };
        let current = vec![
            unhashed("kept", "https://cdn.modrinth.com/kept.jar"),
            online("link", "https://example.com/link-1.jar"),
            provider("bumped", "https://cdn.modrinth.com/bumped-1.jar"),
        ];

        let names =
            |mods: &[InstalledMod]| mods.iter().map(|mod_| mod_.id.clone()).collect::<Vec<_>>();
        // Unchanged entries need no review, even without a hash.
        let review = review_incoming_mods(&current, &current, &Default::default());
        assert!(review.online.is_empty() && review.unverified.is_empty());

        let incoming = vec![
            unhashed("kept", "https://cdn.modrinth.com/kept.jar"),
            online("link", "https://example.com/link-2.jar"),
            unhashed("bumped", "https://cdn.modrinth.com/bumped-2.jar"),
            provider("added", "https://cdn.modrinth.com/added.jar"),
            online_mod("new-link", "https://example.com/new.jar".to_string()),
        ];
        let review = review_incoming_mods(&current, &incoming, &Default::default());
        assert_eq!(names(&review.online), ["link", "new-link"]);
        assert_eq!(names(&review.unverified), ["bumped", "new-link"]);

        // A whole shared pack is reviewed against nothing.
        let review = review_incoming_mods(&[], &current, &Default::default());
        assert_eq!(names(&review.online), ["link"]);
        assert_eq!(names(&review.unverified), ["kept"]);
    }

    #[test]
    fn review_names_uploaded_files_unless_this_account_uploaded_them() {
        let uploaded = |sha512: &str| InstalledMod {
            sha512: Some(sha512.to_string()),
            ..InstalledMod::minimal(
                sha512.to_string(),
                ModSource::Quadrant,
                format!("https://api.example.test/files/{sha512}/mod.jar"),
            )
        };
        let disguised = InstalledMod {
            sha512: Some("theirs".to_string()),
            ..uploaded("mine")
        };
        let incoming = vec![uploaded("mine"), uploaded("theirs")];
        let ids = |review: IncomingModsReview| {
            review
                .uploaded_by_others
                .into_iter()
                .map(|mod_| mod_.id)
                .collect::<Vec<_>>()
        };

        let own = std::collections::HashSet::from(["mine".to_string()]);
        assert_eq!(ids(review_incoming_mods(&[], &incoming, &own)), ["theirs"]);
        // Someone else's file under the id of one of this account's uploads.
        assert_eq!(ids(review_incoming_mods(&[], &[disguised], &own)), ["mine"]);
        // Signed out, or the account's uploads could not be read.
        assert_eq!(
            ids(review_incoming_mods(&[], &incoming, &Default::default())),
            ["mine", "theirs"]
        );
    }
}
