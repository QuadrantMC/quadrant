//! What a search in KRunner means, and how its matches look there.
//!
//! KRunner hands every plugin everything that is typed, so a plain search goes
//! by the modpacks' names only: "fabric" or "1.21" alone would drown other
//! results in modpacks. "modpack" or "quadrant" first searches the modpacks as
//! the app does. Only "mod" first asks Modrinth and CurseForge, which must not
//! learn of whatever else someone types.

use std::collections::HashMap;

use quadrant_core::{
    links::{local_modpack_link, project_link},
    models::{ModLoader, stated_version},
    modpacks::PackSummary,
    providers::Project,
};
use zbus::zvariant::Value;

use crate::i18n::Language;

const PACK_WORDS: [&str; 5] = ["quadrant", "modpack", "modpacks", "модпак", "модпаки"];
const MOD_WORDS: [&str; 6] = ["mod", "mods", "мод", "моди", "modlar", "modu"];
/// How many letters of a mod's name are worth a request.
const MIN_MOD_LETTERS: usize = 2;
/// How many mods are offered, from all providers together.
const MAX_MODS: usize = 10;

/// The action that applies a modpack.
pub const APPLY: &str = "apply";
/// The packages' icon.
const ICON: &str = "quadrant_next";

/// Id, text, icon, category relevance, relevance and properties.
pub type RemoteMatch = (
    String,
    String,
    &'static str,
    i32,
    f64,
    HashMap<&'static str, Value<'static>>,
);

/// What follows the first word of `query`, if that is one of `words`.
fn after_word<'a>(query: &'a str, words: &[&str]) -> Option<&'a str> {
    let query = query.trim();
    let (word, rest) = query.split_once(char::is_whitespace).unwrap_or((query, ""));
    words
        .contains(&word.to_lowercase().as_str())
        .then_some(rest.trim())
}

/// The mod `query` asks the providers for, if it does.
pub fn mod_search(query: &str) -> Option<&str> {
    after_word(query, &MOD_WORDS).filter(|text| text.chars().count() >= MIN_MOD_LETTERS)
}

/// How well a modpack answers a search.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fit {
    /// A word asked for modpacks and what follows it, if anything, fits.
    Listed,
    NameHas,
    NameStarts,
    NameIs,
}

impl Fit {
    fn of(pack: &PackSummary, query: &str) -> Option<Self> {
        let typed = query.trim().to_lowercase();
        let name = pack.name.to_lowercase();
        if typed.is_empty() {
            None
        } else if name == typed {
            Some(Self::NameIs)
        } else if name.starts_with(&typed) {
            Some(Self::NameStarts)
        } else if name.contains(&typed) {
            Some(Self::NameHas)
        } else {
            after_word(query, &PACK_WORDS)
                .filter(|rest| pack.matches(rest))
                .map(|_| Self::Listed)
        }
    }

    /// Where KRunner puts the category, out of 100: below an application of
    /// the same name.
    fn category_relevance(self) -> i32 {
        match self {
            Self::Listed | Self::NameHas => 30,
            Self::NameStarts => 50,
            Self::NameIs => 70,
        }
    }

    fn relevance(self) -> f64 {
        match self {
            Self::Listed => 0.4,
            Self::NameHas => 0.6,
            Self::NameStarts => 0.8,
            Self::NameIs => 0.95,
        }
    }
}

/// The modpacks that answer `query`. Only if it `applies` modpacks do they
/// offer that.
pub fn match_packs(
    packs: Vec<PackSummary>,
    query: &str,
    applies: bool,
    language: Language,
) -> Vec<RemoteMatch> {
    packs
        .into_iter()
        .filter_map(|pack| Some((Fit::of(&pack, query)?, pack)))
        .map(|(fit, pack)| match_pack(pack, fit, applies, language))
        .collect()
}

fn match_pack(pack: PackSummary, fit: Fit, applies: bool, language: Language) -> RemoteMatch {
    let loader = (pack.mod_loader != ModLoader::Unknown).then(|| pack.mod_loader.to_string());
    let subtext: Vec<String> = [
        stated_version(&pack.version).map(str::to_string),
        loader,
        pack.is_applied
            .then(|| language.text("applied").to_string()),
    ]
    .into_iter()
    .flatten()
    .collect();
    let actions = match applies && !pack.is_applied {
        true => vec![APPLY],
        false => vec![],
    };
    // Equally good matches come with the applied modpack first.
    let relevance = fit.relevance() + if pack.is_applied { 0.05 } else { 0. };
    (
        local_modpack_link(&pack.name),
        pack.name,
        ICON,
        fit.category_relevance(),
        relevance,
        properties(subtext.join(" · "), actions),
    )
}

/// The first of `mods`, which are in the order to show them.
pub fn match_mods(mods: Vec<Project>) -> Vec<RemoteMatch> {
    mods.into_iter()
        .filter_map(|project| Some((project.source.provider().ok()?, project)))
        .take(MAX_MODS)
        .enumerate()
        .map(|(rank, (provider, project))| {
            // One line: some descriptions have several.
            let description: Vec<_> = project.description.split_whitespace().collect();
            let subtext = format!("{} · {}", provider.label(), description.join(" "));
            (
                project_link(provider, &project.id),
                project.name,
                ICON,
                70,
                0.9 - rank as f64 * 0.05,
                properties(subtext, vec![]),
            )
        })
        .collect()
}

/// Without `actions`, KRunner would offer every action there is.
fn properties(
    subtext: String,
    actions: Vec<&'static str>,
) -> HashMap<&'static str, Value<'static>> {
    HashMap::from([
        ("subtext", Value::from(subtext)),
        ("actions", Value::from(actions)),
    ])
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::{InstalledMod, ModSource, NO_VERSION};

    use super::*;

    fn pack(name: &str, is_applied: bool) -> PackSummary {
        PackSummary {
            name: name.into(),
            version: "1.21.1".into(),
            mod_loader: ModLoader::Fabric,
            is_applied,
        }
    }

    fn text(shown: &RemoteMatch, property: &str) -> String {
        shown.5[property].try_clone().unwrap().try_into().unwrap()
    }

    fn actions(shown: &RemoteMatch) -> Vec<String> {
        shown.5["actions"].try_clone().unwrap().try_into().unwrap()
    }

    #[test]
    fn a_plain_search_goes_by_name_and_a_word_searches_the_rest() {
        let survival = pack("Survival Plus", false);
        for (query, fit) in [
            ("survival plus", Some(Fit::NameIs)),
            (" SURV", Some(Fit::NameStarts)),
            ("plus", Some(Fit::NameHas)),
            ("fabric", None),
            ("1.21", None),
            ("", None),
            ("modpack", Some(Fit::Listed)),
            ("Quadrant  fabric", Some(Fit::Listed)),
            ("Модпак 1.21", Some(Fit::Listed)),
            ("modpack forge", None),
            ("modpackish", None),
        ] {
            assert_eq!(Fit::of(&survival, query), fit, "{query:?}");
        }
    }

    #[test]
    fn only_a_search_for_mods_reaches_the_providers() {
        assert_eq!(mod_search("mod sodium"), Some("sodium"));
        assert_eq!(mod_search(" Mods  Create Addon "), Some("Create Addon"));
        assert_eq!(mod_search("мод sodium"), Some("sodium"));
        for query in [
            "sodium",
            "mod",
            "mod s",
            "modpack sodium",
            "moderate",
            "my mod sodium",
        ] {
            assert_eq!(mod_search(query), None, "{query:?}");
        }
    }

    #[test]
    fn only_a_modpack_that_isnt_applied_offers_to_be() {
        let packs = vec![pack("Pack A&B", false), pack("Pack C", true)];
        let shown = match_packs(packs.clone(), "pack", true, Language::ENGLISH);
        assert_eq!(shown[0].0, "quadrantnext://modpack?name=Pack+A%26B");
        assert_eq!(text(&shown[0], "subtext"), "1.21.1 · Fabric");
        assert_eq!(actions(&shown[0]), [APPLY]);
        assert_eq!(text(&shown[1], "subtext"), "1.21.1 · Fabric · Applied");
        assert!(actions(&shown[1]).is_empty());
        assert!(shown[1].4 > shown[0].4);

        let nowhere = match_packs(packs, "pack", false, Language::ENGLISH);
        assert!(nowhere.iter().all(|shown| actions(shown).is_empty()));
    }

    #[test]
    fn a_modpack_without_a_manifest_shows_no_version_or_loader() {
        let bare = PackSummary {
            version: NO_VERSION.into(),
            mod_loader: ModLoader::Unknown,
            ..pack("Bare", false)
        };
        let shown = match_packs(vec![bare], "bare", true, Language::ENGLISH);
        assert_eq!(text(&shown[0], "subtext"), "");
    }

    #[test]
    fn mods_keep_their_order_and_say_whose_they_are() {
        let found = |id: &str, source, description: &str| {
            let mut project =
                Project::from(&InstalledMod::minimal(id.into(), source, String::new()));
            project.name = id.to_uppercase();
            project.description = description.into();
            project
        };
        let mut mods = vec![
            found("sodium", ModSource::Modrinth, "Fast\n rendering"),
            found("394468", ModSource::CurseForge, "Also fast"),
        ];
        mods.extend((0..20).map(|_| found("more", ModSource::Modrinth, "")));
        let shown = match_mods(mods);
        assert_eq!(shown.len(), MAX_MODS);
        assert_eq!(shown[0].0, "quadrantnext://modrinth?modId=sodium");
        assert_eq!(shown[0].1, "SODIUM");
        assert_eq!(text(&shown[0], "subtext"), "Modrinth · Fast rendering");
        if cfg!(feature = "curseforge") {
            assert_eq!(shown[1].0, "quadrantnext://curseforge?modId=394468");
            assert_eq!(text(&shown[1], "subtext"), "CurseForge · Also fast");
        }
        assert!(actions(&shown[0]).is_empty());
        assert!(shown.windows(2).all(|pair| pair[0].4 > pair[1].4));
    }
}
