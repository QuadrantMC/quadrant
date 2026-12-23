//! What a search asks of each provider, and how their answers become one
//! list.

use chrono::DateTime;
use serde::Serialize;

use crate::{
    mc_mod::{Mod, ModType, SearchCategory},
    models::{LocalModpack, ModLoader, ModSource},
};

/// A provider a search can ask.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    CurseForge,
    Modrinth,
}

impl From<Provider> for ModSource {
    fn from(provider: Provider) -> Self {
        match provider {
            Provider::CurseForge => Self::CurseForge,
            Provider::Modrinth => Self::Modrinth,
        }
    }
}

impl Provider {
    /// The providers this build can ask, in request order.
    pub fn available() -> &'static [Self] {
        if cfg!(feature = "curseforge") {
            &[Self::CurseForge, Self::Modrinth]
        } else {
            &[Self::Modrinth]
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::CurseForge => "CurseForge",
            Self::Modrinth => "Modrinth",
        }
    }

    /// Whether `loader` can be asked of this provider. CurseForge knows only
    /// the loaders it has an id for.
    pub fn supports(self, loader: ModLoader) -> bool {
        match self {
            Self::CurseForge => loader.curseforge_id().is_some(),
            Self::Modrinth => loader.modrinth_slug().is_some(),
        }
    }
}

/// The order results are asked for and shown in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortBy {
    Relevance,
    Downloads,
    Name,
    Updated,
}

impl SortBy {
    pub const ALL: [Self; 4] = [Self::Relevance, Self::Downloads, Self::Name, Self::Updated];

    /// What the providers, the saved filters and the command line call it.
    pub fn value(self) -> &'static str {
        match self {
            Self::Relevance => "relevance",
            Self::Downloads => "downloads",
            Self::Name => "name",
            Self::Updated => "updated",
        }
    }
}

/// A category both providers may have under different ids, so one choice
/// filters each provider by its own id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MergedCategory {
    pub key: String,
    pub name: String,
    pub header: String,
    #[serde(rename = "cfId")]
    pub curseforge_id: Option<String>,
    #[serde(rename = "mrId")]
    pub modrinth_id: Option<String>,
}

impl MergedCategory {
    /// The provider this category exists on alone, if it is on only one.
    pub fn only_on(&self) -> Option<Provider> {
        match (&self.curseforge_id, &self.modrinth_id) {
            (Some(_), None) => Some(Provider::CurseForge),
            (None, Some(_)) => Some(Provider::Modrinth),
            _ => None,
        }
    }

    fn id_for(&self, provider: Provider) -> Option<&str> {
        match provider {
            Provider::CurseForge => self.curseforge_id.as_deref(),
            Provider::Modrinth => self.modrinth_id.as_deref(),
        }
    }
}

/// CurseForge uses long editorial category names and Modrinth short slugs;
/// without these the two never collapse into one choice.
const CATEGORY_ALIASES: [(&str, &str); 8] = [
    ("worldgeneration", "worldgen"),
    ("adventureandrpg", "adventure"),
    ("apiandlibrary", "library"),
    ("libraryandapi", "library"),
    ("armortoolsandweapons", "equipment"),
    ("playertransport", "transportation"),
    ("utilityqol", "utility"),
    ("utilityandqol", "utility"),
];

/// A category name lowercased, stripped of punctuation and mapped through
/// the aliases.
fn canonical_name(name: &str) -> String {
    let compact: String = name
        .to_lowercase()
        .replace('&', "and")
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect();
    CATEGORY_ALIASES
        .iter()
        .find(|(alias, _)| *alias == compact)
        .map_or(compact, |(_, canonical)| canonical.to_string())
}

/// Merges both providers' categories. Modrinth's go first so its shorter
/// label names a shared one.
pub fn merge_categories(
    curseforge: &[SearchCategory],
    modrinth: &[SearchCategory],
) -> Vec<MergedCategory> {
    let mut merged: Vec<MergedCategory> = Vec::new();
    let tagged = modrinth
        .iter()
        .map(|category| (Provider::Modrinth, category))
        .chain(
            curseforge
                .iter()
                .map(|category| (Provider::CurseForge, category)),
        );
    for (provider, category) in tagged {
        let key = format!("{}:{}", category.header, canonical_name(&category.name));
        let index = match merged.iter().position(|entry| entry.key == key) {
            Some(index) => index,
            None => {
                merged.push(MergedCategory {
                    key,
                    name: category.name.clone(),
                    header: category.header.clone(),
                    curseforge_id: None,
                    modrinth_id: None,
                });
                merged.len() - 1
            }
        };
        let slot = match provider {
            Provider::CurseForge => &mut merged[index].curseforge_id,
            Provider::Modrinth => &mut merged[index].modrinth_id,
        };
        *slot = Some(category.id.clone());
    }
    merged
}

/// Finds a category by its name in either provider's spelling, its key, or
/// either provider's id.
pub fn find_category<'a>(merged: &'a [MergedCategory], wanted: &str) -> Option<&'a MergedCategory> {
    let canonical = canonical_name(wanted);
    merged.iter().find(|category| {
        category.key == wanted
            || canonical_name(&category.name) == canonical
            || category.curseforge_id.as_deref() == Some(wanted)
            || category.modrinth_id.as_deref() == Some(wanted)
    })
}

/// The provider a search is narrowed to by a category that exists there
/// alone.
pub fn locked_to<'a>(selected: impl IntoIterator<Item = &'a MergedCategory>) -> Option<Provider> {
    selected.into_iter().find_map(MergedCategory::only_on)
}

/// Whether a lock (from [`locked_to`]) or "open source only" keeps
/// `provider` out of a search. CurseForge can't tell what is open source.
pub fn rules_out(provider: Provider, lock: Option<Provider>, open_source: bool) -> bool {
    lock.is_some_and(|lock| lock != provider) || (open_source && provider == Provider::CurseForge)
}

/// One provider a search asks, with the ids it knows the categories by.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderQuery {
    pub provider: Provider,
    pub categories: Vec<String>,
}

/// The providers a search asks, in the order of `enabled`. One that can't
/// filter by `loader` is left out; a loader Quadrant doesn't know filters
/// nothing.
pub fn plan_providers(
    enabled: &[Provider],
    selected: &[&MergedCategory],
    open_source: bool,
    loader: Option<ModLoader>,
) -> Vec<ProviderQuery> {
    let lock = locked_to(selected.iter().copied());
    let loader = loader.filter(|loader| *loader != ModLoader::Unknown);
    enabled
        .iter()
        .copied()
        .filter(|provider| !rules_out(*provider, lock, open_source))
        .filter(|provider| loader.is_none_or(|loader| provider.supports(loader)))
        .map(|provider| ProviderQuery {
            provider,
            categories: selected
                .iter()
                .filter_map(|category| category.id_for(provider))
                .map(str::to_string)
                .collect(),
        })
        .collect()
}

/// Whether what a search for `version` and `loader` finds goes straight into
/// `target`. Only mods depend on the loader.
pub fn fits(
    target: &LocalModpack,
    mod_type: ModType,
    version: &str,
    loader: Option<ModLoader>,
) -> bool {
    version == target.version && (mod_type != ModType::Mod || loader == Some(target.mod_loader))
}

/// One list of results per provider, merged in `sort` order. Relevance keeps
/// each provider's own ranking by interleaving the lists.
pub fn order_results(lists: &[Vec<Mod>], sort: SortBy) -> Vec<Mod> {
    if sort == SortBy::Relevance {
        let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
        return (0..longest)
            .flat_map(|rank| lists.iter().filter_map(move |list| list.get(rank)))
            .cloned()
            .collect();
    }
    let mut flat: Vec<Mod> = lists.iter().flatten().cloned().collect();
    match sort {
        SortBy::Name => {
            flat.sort_by_cached_key(|item| (item.name.to_lowercase(), item.name.clone()))
        }
        SortBy::Updated => {
            flat.sort_by_key(|item| std::cmp::Reverse(date_value(&item.date_modified)))
        }
        SortBy::Downloads | SortBy::Relevance => {
            flat.sort_by_key(|item| std::cmp::Reverse(item.download_count))
        }
    }
    flat
}

/// An RFC 3339 timestamp in milliseconds; blank or unparsable sorts oldest.
fn date_value(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOTH: [Provider; 2] = [Provider::CurseForge, Provider::Modrinth];

    fn result(name: &str, source: ModSource, downloads: i64, updated: &str) -> Mod {
        Mod {
            name: name.into(),
            id: name.to_lowercase(),
            download_count: downloads,
            version: String::new(),
            date_modified: updated.into(),
            mod_type: ModType::Mod,
            source,
            slug: name.to_lowercase(),
            thumbnail_urls: Vec::new(),
            url: String::new(),
            description: String::new(),
            license: String::new(),
            mod_icon_url: String::new(),
            downloadable: true,
            show_previous_version: false,
            new_version: None,
            deleteable: false,
            autoinstallable: false,
            selectable: false,
            modpack: None,
            select_url: None,
        }
    }

    fn category(id: &str, name: &str, header: &str, source: ModSource) -> SearchCategory {
        SearchCategory {
            id: id.into(),
            name: name.into(),
            header: header.into(),
            source,
        }
    }

    fn merged() -> Vec<MergedCategory> {
        merge_categories(
            &[
                category(
                    "6945",
                    "World Generation",
                    "categories",
                    ModSource::CurseForge,
                ),
                category("419", "Magic", "categories", ModSource::CurseForge),
            ],
            &[
                category("worldgen", "Worldgen", "categories", ModSource::Modrinth),
                category(
                    "optimization",
                    "Optimization",
                    "categories",
                    ModSource::Modrinth,
                ),
                category("16x", "16x", "resolutions", ModSource::Modrinth),
            ],
        )
    }

    fn asked(plan: &[ProviderQuery]) -> Vec<Provider> {
        plan.iter().map(|query| query.provider).collect()
    }

    #[test]
    fn canonical_names_collapse_the_providers_spellings() {
        for (name, canonical) in [
            ("World Generation", "worldgen"),
            ("Adventure & RPG", "adventure"),
            ("API and Library", "library"),
            ("Armor, Tools & Weapons", "equipment"),
            ("Utility & QoL", "utility"),
            ("Magic", "magic"),
        ] {
            assert_eq!(canonical_name(name), canonical);
        }
    }

    #[test]
    fn merged_categories_carry_both_ids_and_the_modrinth_label() {
        let merged = merged();
        let keys: Vec<_> = merged.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(
            keys,
            [
                "categories:worldgen",
                "categories:optimization",
                "resolutions:16x",
                "categories:magic"
            ]
        );
        assert_eq!(
            serde_json::to_value(&merged[0]).unwrap(),
            serde_json::json!({
                "key": "categories:worldgen",
                "name": "Worldgen",
                "header": "categories",
                "cfId": "6945",
                "mrId": "worldgen",
            })
        );
        assert_eq!(merged[0].only_on(), None);
        assert_eq!(merged[3].only_on(), Some(Provider::CurseForge));
    }

    #[test]
    fn a_category_is_found_by_name_key_or_id() {
        let merged = merged();
        for wanted in ["world generation", "categories:worldgen", "6945"] {
            assert_eq!(find_category(&merged, wanted), Some(&merged[0]), "{wanted}");
        }
        assert_eq!(find_category(&merged, "419"), Some(&merged[3]));
        assert_eq!(find_category(&merged, "storage"), None);
    }

    #[test]
    fn a_category_on_one_provider_locks_the_search_to_it() {
        let merged = merged();
        let (worldgen, magic) = (&merged[0], &merged[3]);
        assert_eq!(
            plan_providers(&BOTH, &[worldgen, magic], false, None),
            [ProviderQuery {
                provider: Provider::CurseForge,
                categories: vec!["6945".into(), "419".into()],
            }]
        );
        assert!(plan_providers(&BOTH, &[magic], true, None).is_empty());
        assert!(plan_providers(&[Provider::Modrinth], &[magic], false, None).is_empty());
    }

    #[test]
    fn open_source_and_the_loader_rule_providers_out() {
        assert_eq!(asked(&plan_providers(&BOTH, &[], false, None)), BOTH);
        assert_eq!(
            asked(&plan_providers(&BOTH, &[], true, None)),
            [Provider::Modrinth]
        );
        assert_eq!(
            asked(&plan_providers(&BOTH, &[], false, Some(ModLoader::Babric))),
            [Provider::Modrinth]
        );
        assert_eq!(
            asked(&plan_providers(&BOTH, &[], false, Some(ModLoader::Unknown))),
            BOTH
        );
    }

    #[test]
    fn relevance_interleaves_and_other_orders_sort_the_union() {
        let curseforge = vec![
            result("beta", ModSource::CurseForge, 5, "2024-01-01T00:00:00Z"),
            result("Alpha", ModSource::CurseForge, 50, "not a date"),
        ];
        let modrinth = vec![
            result("alpha", ModSource::Modrinth, 20, "2025-06-01T00:00:00.5Z"),
            result("Gamma", ModSource::Modrinth, 1, ""),
            result("delta", ModSource::Modrinth, 2, ""),
        ];
        let lists = [curseforge, modrinth];
        let names = |sort| -> Vec<String> {
            order_results(&lists, sort)
                .into_iter()
                .map(|item| item.name)
                .collect()
        };
        assert_eq!(
            names(SortBy::Relevance),
            ["beta", "alpha", "Alpha", "Gamma", "delta"]
        );
        assert_eq!(
            names(SortBy::Downloads),
            ["Alpha", "alpha", "beta", "delta", "Gamma"]
        );
        assert_eq!(
            names(SortBy::Name),
            ["Alpha", "alpha", "beta", "delta", "Gamma"]
        );
        assert_eq!(
            names(SortBy::Updated),
            ["alpha", "beta", "Alpha", "Gamma", "delta"]
        );
    }
}
