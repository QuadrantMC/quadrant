//! Which mods a dedicated server has use for.
//!
//! A mod's own jar knows best, then the website that has it. Mods need each
//! other too: what needs something that no server loads can't be there either,
//! and what a mod of the server needs is there whatever a website says of it.

use serde::{Deserialize, Serialize};

use crate::{models::Side, providers::Provider};

/// Whether a mod goes into a server pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "verdict", content = "because")]
pub enum Verdict {
    Runs(Reason),
    ClientOnly(Reason),
    /// It stays in, since a server without it could miss something.
    NobodySays,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Reason {
    /// Its jar says so.
    Jar,
    /// The website that has it does.
    Site(Provider),
    /// This mod needs it, or it needs this mod.
    Mod(String),
}

impl Verdict {
    /// Whether the mod is in the pack while the user says nothing else.
    pub fn is_in(&self) -> bool {
        !matches!(self, Self::ClientOnly(_))
    }
}

/// What is known of a mod.
#[derive(Debug, Clone, Default)]
pub(super) struct Known {
    pub name: String,
    pub jar: Option<Side>,
    /// Whether its jar lets one guess that only players need it.
    pub seems_client: bool,
    pub site: Option<(Provider, Side)>,
    /// For each thing it needs, the places of those that bring it.
    pub needs: Vec<Vec<usize>>,
}

/// The verdict on each of `mods`.
pub(super) fn decide(mods: &[Known]) -> Vec<Verdict> {
    let mut verdicts: Vec<_> = mods.iter().map(alone).collect();
    // No loader starts these on a server, so nothing there can build on them.
    let is_lost = |it: &Known| it.jar == Some(Side::Client);
    let mut lost: Vec<_> = mods.iter().map(is_lost).collect();
    while let Some((place, name)) = mods.iter().enumerate().find_map(|(place, it)| {
        let is_asked = !lost[place] && it.jar != Some(Side::Server);
        let mut needs = it.needs.iter().filter(|_| is_asked);
        let missed = needs.find(|brought| brought.iter().all(|other| lost[*other]))?;
        Some((place, mods[missed[0]].name.clone()))
    }) {
        lost[place] = true;
        verdicts[place] = Verdict::ClientOnly(Reason::Mod(name));
    }
    while let Some((place, name)) = mods.iter().enumerate().find_map(|(place, it)| {
        let mut needs = it.needs.iter().filter(|_| verdicts[place].is_in());
        let wanted = needs.find_map(|brought| {
            let is_met = brought.iter().any(|other| verdicts[*other].is_in());
            let found = brought.iter().find(|other| !lost[**other]);
            found.filter(|_| !is_met)
        })?;
        Some((*wanted, it.name.clone()))
    }) {
        verdicts[place] = Verdict::Runs(Reason::Mod(name));
    }
    verdicts
}

/// Without what the other mods say.
fn alone(it: &Known) -> Verdict {
    match (it.jar, it.site) {
        (Some(Side::Client), _) => Verdict::ClientOnly(Reason::Jar),
        (Some(Side::Server), _) => Verdict::Runs(Reason::Jar),
        (_, Some((site, Side::Client))) => Verdict::ClientOnly(Reason::Site(site)),
        (_, Some((site, _))) => Verdict::Runs(Reason::Site(site)),
        // Templates for mods have this, so authors may never have thought of it.
        (Some(Side::Both), None) => Verdict::Runs(Reason::Jar),
        (None, None) if it.seems_client => Verdict::ClientOnly(Reason::Jar),
        (None, None) => Verdict::NobodySays,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODRINTH: Provider = Provider::Modrinth;

    fn known(name: &str, jar: Option<Side>, site: Option<Side>, needs: &[&[usize]]) -> Known {
        Known {
            name: name.into(),
            jar,
            seems_client: false,
            site: site.map(|side| (MODRINTH, side)),
            needs: needs.iter().map(|it| it.to_vec()).collect(),
        }
    }

    #[test]
    fn the_jar_comes_before_the_website() {
        use Side::{Both, Client, Server};
        let (by_jar, by_site) = (Reason::Jar, Reason::Site(MODRINTH));
        for (jar, site, verdict) in [
            (
                Some(Client),
                Some(Both),
                Verdict::ClientOnly(by_jar.clone()),
            ),
            (Some(Server), Some(Client), Verdict::Runs(by_jar.clone())),
            (
                Some(Both),
                Some(Client),
                Verdict::ClientOnly(by_site.clone()),
            ),
            (Some(Both), None, Verdict::Runs(by_jar)),
            (None, Some(Client), Verdict::ClientOnly(by_site.clone())),
            (None, Some(Server), Verdict::Runs(by_site)),
            (None, None, Verdict::NobodySays),
        ] {
            let found = decide(&[known("a", jar, site, &[])]);
            assert_eq!(found, [verdict], "{jar:?} {site:?}");
        }
    }

    #[test]
    fn what_a_jar_only_hints_at_gives_way_to_the_others() {
        let hinting = |site, needs: &[&[usize]]| Known {
            seems_client: true,
            ..known("Library", None, site, needs)
        };
        let found = |site| decide(&[hinting(site, &[])]).remove(0);
        assert_eq!(found(None), Verdict::ClientOnly(Reason::Jar));
        let by_site = Verdict::Runs(Reason::Site(MODRINTH));
        assert_eq!(found(Some(Side::Both)), by_site);

        let content = known("Content", None, Some(Side::Both), &[&[0]]);
        let found = decide(&[hinting(None, &[]), content]);
        assert_eq!(
            found,
            [Verdict::Runs(Reason::Mod("Content".into())), by_site]
        );
    }

    #[test]
    fn what_builds_on_a_client_mod_is_one_too() {
        let found = decide(&[
            known("Extra", None, None, &[&[1]]),
            known("Iris", None, Some(Side::Both), &[&[2]]),
            known("Sodium", Some(Side::Client), None, &[]),
            known("Either", None, None, &[&[2, 4]]),
            known("Library", None, None, &[]),
        ]);
        let because = |name: &str| Verdict::ClientOnly(Reason::Mod(name.into()));
        let expected = [
            because("Iris"),
            because("Sodium"),
            Verdict::ClientOnly(Reason::Jar),
            Verdict::NobodySays,
            Verdict::NobodySays,
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn what_a_mod_of_the_server_needs_stays_whatever_a_website_says() {
        let found = decide(&[
            known("Create", None, Some(Side::Both), &[&[1]]),
            known("Flywheel", None, Some(Side::Client), &[&[2]]),
            known("Deeper", None, Some(Side::Client), &[]),
            known("Unneeded", None, Some(Side::Client), &[]),
        ]);
        let expected = [
            Verdict::Runs(Reason::Site(MODRINTH)),
            Verdict::Runs(Reason::Mod("Create".into())),
            Verdict::Runs(Reason::Mod("Flywheel".into())),
            Verdict::ClientOnly(Reason::Site(MODRINTH)),
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn mods_that_need_each_other_end() {
        let found = decide(&[
            known("A", None, Some(Side::Client), &[&[1]]),
            known("B", None, Some(Side::Client), &[&[0]]),
        ]);
        assert!(found.iter().all(|it| !it.is_in()));
    }
}
