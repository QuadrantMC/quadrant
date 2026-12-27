//! What a search asks of each provider, and how their answers become one
//! list.

use std::collections::HashMap;

use chrono::DateTime;
use serde::Serialize;

use crate::{
    models::ModLoader,
    providers::{Project, Provider, SearchCategory, SortBy, name_key, slug_key},
    twins::prefers_twin,
};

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

/// A mod a search found, once even if both providers have it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct SearchResult {
    /// Its record at the provider it is installed from.
    #[serde(flatten)]
    pub project: Project,
    /// Its record at the other provider, if that found it too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub twin: Option<Project>,
}

impl SearchResult {
    /// The downloads from every provider that found it.
    pub fn download_count(&self) -> i64 {
        let twin = self.twin.as_ref().map_or(0, |twin| twin.download_count);
        self.project.download_count.saturating_add(twin)
    }

    fn date_modified(&self) -> i64 {
        let twin = self.twin.as_ref().map(|twin| &twin.date_modified);
        twin.map_or(0, |date| date_value(date))
            .max(date_value(&self.project.date_modified))
    }

    /// Takes `other` in as the same mod's record at the other provider.
    fn join(&mut self, other: Project, preferred: Option<Provider>) {
        let twin = if prefers_twin(&self.project, &other, preferred) {
            std::mem::replace(&mut self.project, other)
        } else {
            other
        };
        self.twin = Some(twin);
    }
}

/// One list of results per provider, merged in `sort` order. A mod that is in
/// two of them is one result, from the `preferred` provider. Relevance keeps
/// each provider's own ranking by interleaving the lists.
pub fn merge_results(
    lists: &[Vec<Project>],
    sort: SortBy,
    preferred: Option<Provider>,
) -> Vec<SearchResult> {
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    let interleaved =
        (0..longest).flat_map(|rank| lists.iter().filter_map(move |list| list.get(rank)));
    let projects: Vec<&Project> = interleaved.collect();
    let mut twins = vec![None; projects.len()];
    // A shared slug says more than a shared name, so those pair up first.
    pair_up(&projects, &mut twins, |project| slug_key(&project.slug));
    pair_up(&projects, &mut twins, |project| name_key(&project.name));

    let mut results: Vec<SearchResult> = Vec::new();
    for (index, project) in projects.iter().enumerate() {
        let twin = twins[index];
        if twin.is_some_and(|twin| twin < index) {
            continue;
        }
        let mut result = SearchResult {
            project: (*project).clone(),
            twin: None,
        };
        if let Some(twin) = twin {
            result.join(projects[twin].clone(), preferred);
        }
        results.push(result);
    }
    match sort {
        SortBy::Relevance => {}
        SortBy::Name => results.sort_by_cached_key(|result| {
            let name = &result.project.name;
            (name.to_lowercase(), name.clone())
        }),
        SortBy::Updated => {
            results.sort_by_cached_key(|result| std::cmp::Reverse(result.date_modified()))
        }
        SortBy::Downloads => {
            results.sort_by_key(|result| std::cmp::Reverse(result.download_count()))
        }
    }
    results
}

/// Fills in `twins`, the index of each project's twin, for those still without
/// one that share a `key`.
fn pair_up(
    projects: &[&Project],
    twins: &mut [Option<usize>],
    key: fn(&Project) -> Option<String>,
) {
    let mut single: HashMap<String, Vec<usize>> = HashMap::new();
    for (index, project) in projects.iter().enumerate() {
        let Some(key) = key(project).filter(|_| twins[index].is_none()) else {
            continue;
        };
        let others = single.entry(key).or_default();
        match others
            .iter()
            .position(|it| projects[*it].is_twin_of(project))
        {
            Some(at) => {
                let twin = others.remove(at);
                twins[index] = Some(twin);
                twins[twin] = Some(index);
            }
            None => others.push(index),
        }
    }
}

/// An RFC 3339 timestamp in milliseconds; blank or unparsable sorts oldest.
fn date_value(value: &str) -> i64 {
    DateTime::parse_from_rfc3339(value).map_or(0, |date| date.timestamp_millis())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ModSource, ModType};

    const BOTH: [Provider; 2] = [Provider::CurseForge, Provider::Modrinth];

    fn result(name: &str, source: ModSource, downloads: i64, updated: &str) -> Project {
        Project {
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
            authors: Vec::new(),
            distributable: true,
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
            result("Epsilon", ModSource::CurseForge, 50, "not a date"),
        ];
        let modrinth = vec![
            result("alpha", ModSource::Modrinth, 20, "2025-06-01T00:00:00.5Z"),
            result("Gamma", ModSource::Modrinth, 1, ""),
            result("delta", ModSource::Modrinth, 2, ""),
        ];
        let lists = [curseforge, modrinth];
        let names = |sort| -> Vec<String> {
            merge_results(&lists, sort, None)
                .into_iter()
                .map(|result| result.project.name)
                .collect()
        };
        assert_eq!(
            names(SortBy::Relevance),
            ["beta", "alpha", "Epsilon", "Gamma", "delta"]
        );
        assert_eq!(
            names(SortBy::Downloads),
            ["Epsilon", "alpha", "beta", "delta", "Gamma"]
        );
        assert_eq!(
            names(SortBy::Name),
            ["alpha", "beta", "delta", "Epsilon", "Gamma"]
        );
        assert_eq!(
            names(SortBy::Updated),
            ["alpha", "beta", "Epsilon", "Gamma", "delta"]
        );
    }

    #[test]
    fn a_mod_both_providers_found_is_one_result_from_the_preferred_one() {
        let lists = [
            vec![
                result("Jade", ModSource::CurseForge, 30, "2026-01-01T00:00:00Z"),
                result("Sodium", ModSource::CurseForge, 20, "2026-03-01T00:00:00Z"),
            ],
            vec![
                result("SODIUM", ModSource::Modrinth, 15, "2026-02-01T00:00:00Z"),
                result("Iris", ModSource::Modrinth, 1, "2026-02-15T00:00:00Z"),
            ],
        ];
        for (preferred, name) in [
            (Provider::Modrinth, "SODIUM"),
            (Provider::CurseForge, "Sodium"),
        ] {
            let names = |sort| -> Vec<String> {
                merge_results(&lists, sort, Some(preferred))
                    .into_iter()
                    .map(|result| result.project.name)
                    .collect()
            };
            assert_eq!(names(SortBy::Relevance), ["Jade", name, "Iris"]);
            // By the downloads of both and the newer of the two dates.
            assert_eq!(names(SortBy::Downloads), [name, "Jade", "Iris"]);
            assert_eq!(names(SortBy::Updated), [name, "Iris", "Jade"]);
        }
        let found = merge_results(&lists, SortBy::Downloads, Some(Provider::Modrinth));
        assert_eq!(found[0].project.source, ModSource::Modrinth);
        assert_eq!(found[0].twin.as_ref(), Some(&lists[0][1]));
        assert_eq!(found[0].download_count(), 35);
    }

    #[test]
    fn a_result_its_author_bars_gives_way_to_its_twin() {
        let barred = Project {
            distributable: false,
            ..result("Jade", ModSource::CurseForge, 1, "")
        };
        let lists = [
            vec![barred],
            vec![result("Jade", ModSource::Modrinth, 1, "")],
        ];
        let found = merge_results(&lists, SortBy::Relevance, Some(Provider::CurseForge));
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].project.source, ModSource::Modrinth);
    }

    #[test]
    fn mods_that_only_look_alike_stay_apart() {
        let slugged = |slug: &str, source, mod_type| Project {
            slug: slug.into(),
            mod_type,
            ..result("Jade", source, 1, "")
        };
        let (cf, mr) = (ModSource::CurseForge, ModSource::Modrinth);
        for (a, b) in [
            (
                slugged("jade", cf.clone(), ModType::Mod),
                slugged("jade-2", mr.clone(), ModType::Mod),
            ),
            (
                slugged("", cf.clone(), ModType::Mod),
                slugged("", mr.clone(), ModType::Mod),
            ),
            (
                slugged("jade", mr.clone(), ModType::Mod),
                slugged("jade", mr.clone(), ModType::Mod),
            ),
            (
                slugged("jade", cf, ModType::Mod),
                slugged("jade", mr, ModType::ShaderPack),
            ),
        ] {
            let found = merge_results(&[vec![a], vec![b]], SortBy::Relevance, None);
            assert_eq!(found.len(), 2, "{found:?}");
        }
    }

    /// The project called `name` by `author`, under a slug of its own.
    fn by(name: &str, slug: &str, author: &str, source: ModSource) -> Project {
        Project {
            slug: slug.into(),
            description: format!("{name}, as {source:?} tells it"),
            authors: vec![author.into()],
            ..result(name, source, 1, "")
        }
    }

    fn merged_slugs(lists: &[Vec<Project>]) -> Vec<(String, Option<String>)> {
        merge_results(lists, SortBy::Relevance, None)
            .into_iter()
            .map(|it| (it.project.slug, it.twin.map(|twin| twin.slug)))
            .collect()
    }

    #[test]
    fn a_mod_under_two_slugs_is_merged_by_its_name_and_maker() {
        use ModSource::{CurseForge, Modrinth};
        let iris = by("Iris Shaders", "irisshaders", "coderbot", CurseForge);
        let same_text = Project {
            description: iris.description.clone(),
            ..by("Iris Shaders", "iris", "someone", Modrinth)
        };
        for twin in [by("Iris shaders", "iris", "Coderbot", Modrinth), same_text] {
            let merged = merged_slugs(&[vec![iris.clone()], vec![twin]]);
            assert_eq!(merged, [("irisshaders".into(), Some("iris".into()))]);
        }

        // Only the name is the same.
        let chisel = by("Chisel", "chisel", "tterrag1098", CurseForge);
        let other = by("Chisel", "psejas-chisel", "pseja", Modrinth);
        assert_eq!(merged_slugs(&[vec![chisel], vec![other]]).len(), 2);
    }

    #[test]
    fn a_shared_slug_goes_before_a_shared_name() {
        use ModSource::{CurseForge, Modrinth};
        let curseforge = vec![by("Jade", "jade", "Snownee", CurseForge)];
        let modrinth = vec![
            by("Jade", "jade-forge", "Snownee", Modrinth),
            by("Jade", "jade", "Snownee", Modrinth),
        ];
        let merged = merged_slugs(&[curseforge, modrinth]);
        let expected = [
            ("jade".to_string(), Some("jade".to_string())),
            ("jade-forge".to_string(), None),
        ];
        assert_eq!(merged, expected);
    }
}
