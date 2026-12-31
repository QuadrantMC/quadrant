//! What a search found: each provider's answers, merged in the sort order.

use std::collections::HashSet;

use quadrant_core::{
    providers::{Project, Provider, SearchQuery, SortBy},
    search::merge_results,
};

use crate::pages::{install_location::Place, mod_ui::ModCard};

/// Whether "search further" can fetch more.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum More {
    Available,
    Loading,
    Exhausted,
}

/// What one provider of a search answered.
pub type Answer = (Provider, anyhow::Result<Vec<Project>>);

pub struct Found {
    /// Each searched provider's answers, in request order, so a further
    /// page lines up with the list it extends.
    lists: Vec<Vec<Project>>,
    /// The providers that failed when they were last asked. Searching further
    /// asks them for the same results again.
    pub missing: Vec<Provider>,
    /// The provider a mod on both is shown and installed from.
    preferred: Option<Provider>,
    /// `lists` merged in the sort order.
    pub shown: Vec<ModCard>,
    pub more: More,
    /// Installed since they were found, by project id and where it went: their
    /// download button retires. What went into a modpack is here only until that
    /// is read again, what went into a game until something there is deleted.
    pub installed: HashSet<(String, Place)>,
}

impl Found {
    /// A search's first answers, or the first error when every provider
    /// failed.
    pub fn new(
        mut answers: Vec<Answer>,
        sort: SortBy,
        preferred: Option<Provider>,
    ) -> anyhow::Result<Self> {
        if answers.iter().all(|(_, answer)| answer.is_err()) {
            answers
                .drain(..)
                .try_for_each(|(_, answer)| answer.map(drop))?;
        }
        let mut results = Self {
            lists: vec![Vec::new(); answers.len()],
            missing: Vec::new(),
            preferred,
            shown: Vec::new(),
            more: More::Available,
            installed: HashSet::new(),
        };
        results.extend(answers, sort);
        Ok(results)
    }

    /// How many results to skip at each provider to get the ones after these,
    /// if there may be more and nobody asks for them yet.
    pub fn ask_further(&mut self) -> Option<Vec<usize>> {
        if self.more != More::Available {
            return None;
        }
        self.more = More::Loading;
        Some(self.lists.iter().map(Vec::len).collect())
    }

    /// Adds what the providers answered when asked further.
    pub fn extend(&mut self, answers: Vec<Answer>, sort: SortBy) {
        let before = self.found();
        self.missing.clear();
        for (list, (provider, answer)) in self.lists.iter_mut().zip(answers) {
            match answer {
                Ok(more) => list.extend(more),
                Err(_) => self.missing.push(provider),
            }
        }
        self.more = if self.found() == before && self.missing.is_empty() {
            More::Exhausted
        } else {
            More::Available
        };
        self.order(sort);
    }

    fn found(&self) -> usize {
        self.lists.iter().map(Vec::len).sum()
    }

    fn order(&mut self, sort: SortBy) {
        self.shown = merge_results(&self.lists, sort, self.preferred)
            .into_iter()
            .map(ModCard::found)
            .collect();
    }

    /// Follows a change of the preferred provider.
    pub fn prefer(&mut self, preferred: Option<Provider>, sort: SortBy) {
        if self.preferred != preferred {
            self.preferred = preferred;
            self.order(sort);
        }
    }
}

/// Runs the requests side by side and answers in their order.
pub async fn search_all(requests: Vec<(Provider, SearchQuery)>) -> Vec<Answer> {
    futures::future::join_all(requests.into_iter().map(|(provider, query)| async move {
        let answer = provider
            .search(query)
            .await
            .inspect_err(|error| log::warn!("{} search failed: {error:#}", provider.label()));
        (provider, answer)
    }))
    .await
}

#[cfg(test)]
pub mod tests {
    use quadrant_core::models::ModSource;

    use super::*;
    use crate::pages::search::logic::{ContentType, Filters, tests::result};

    pub fn found(lists: Vec<Vec<Project>>) -> Found {
        let answers = lists
            .into_iter()
            .map(|list| (Provider::Modrinth, Ok(list)))
            .collect();
        Found::new(answers, SortBy::Downloads, None).unwrap()
    }

    #[test]
    fn a_provider_that_fails_is_missing_until_it_answers() {
        let failed = || Err(anyhow::anyhow!("offline"));
        let refused = Err(anyhow::anyhow!("refused"));
        let mods = |name: &str| Ok(vec![result(name, ModSource::Modrinth, 1, "")]);
        let (curseforge, modrinth) = (Provider::CurseForge, Provider::Modrinth);
        let sort = SortBy::Relevance;
        let all_failed = Found::new(
            vec![(curseforge, refused), (modrinth, failed())],
            sort,
            None,
        );
        assert_eq!(all_failed.err().unwrap().to_string(), "refused");
        assert!(
            Found::new(Vec::new(), sort, None).is_ok(),
            "nobody was asked"
        );

        let answers = vec![(curseforge, failed()), (modrinth, mods("Sodium"))];
        let mut results = Found::new(answers, sort, None).unwrap();
        assert_eq!(
            (results.found(), &results.missing[..]),
            (1, &[curseforge][..])
        );

        results.extend(
            vec![(curseforge, failed()), (modrinth, Ok(Vec::new()))],
            sort,
        );
        assert_eq!(results.missing, [curseforge]);
        assert_eq!(results.more, More::Available, "to ask CurseForge again");

        results.extend(vec![(curseforge, mods("Iris")), (modrinth, failed())], sort);
        assert_eq!(
            (results.found(), &results.missing[..]),
            (2, &[modrinth][..])
        );

        let nothing = || vec![(curseforge, Ok(Vec::new())), (modrinth, Ok(Vec::new()))];
        results.extend(nothing(), sort);
        assert_eq!((results.missing.len(), results.more), (0, More::Exhausted));
    }

    #[test]
    fn each_provider_is_asked_once_for_what_follows_its_results() {
        let mods = |name: &str| result(name, ModSource::Modrinth, 1, "");
        let mut results = found(vec![vec![mods("Sodium"), mods("Iris")], Vec::new()]);
        assert_eq!(results.ask_further(), Some(vec![2, 0]));
        assert_eq!(results.ask_further(), None, "nobody answered yet");
        let nothing = || (Provider::Modrinth, Ok(Vec::new()));
        results.extend(vec![nothing(), nothing()], SortBy::Relevance);
        assert_eq!(results.ask_further(), None, "there is no more");
    }

    #[test]
    fn results_show_their_lists_in_order_and_again_after_more() {
        let lists = vec![
            vec![result("Sodium", ModSource::Modrinth, 10, "2026-01-01")],
            vec![result("Iris", ModSource::Modrinth, 30, "2026-01-01")],
        ];
        let mut results = found(lists);
        let names = |results: &Found| -> Vec<String> {
            results
                .shown
                .iter()
                .map(|card| card.project.name.clone())
                .collect()
        };
        assert_eq!(names(&results), ["Iris", "Sodium"]);

        results.lists[0].push(result("Lithium", ModSource::Modrinth, 20, "2026-01-01"));
        results.order(SortBy::Downloads);
        assert_eq!(names(&results), ["Iris", "Lithium", "Sodium"]);
    }

    #[test]
    #[cfg(feature = "curseforge")]
    fn a_mod_on_both_providers_is_one_card_that_follows_the_preference() {
        let lists = [ModSource::CurseForge, ModSource::Modrinth]
            .map(|source| Ok(vec![result("Sodium", source, 1, "")]));
        let answers = Provider::available().iter().copied().zip(lists).collect();
        let mut found = Found::new(answers, SortBy::Relevance, Some(Provider::Modrinth)).unwrap();
        for preferred in [Provider::Modrinth, Provider::CurseForge] {
            found.prefer(Some(preferred), SortBy::Relevance);
            let [card] = &found.shown[..] else {
                panic!("{:?}", found.shown);
            };
            assert_eq!(card.project.source, preferred.into());
            assert!(card.twin.is_some());
        }
        assert_eq!(
            found.ask_further(),
            Some(vec![1, 1]),
            "each has its own page"
        );
    }

    /// Searches the real Modrinth API the way the page does.
    #[test]
    #[ignore = "needs the network"]
    fn searches_modrinth() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let filters = Filters {
            content: ContentType::Shaders,
            ..Filters::default()
        };
        let requests = filters.requests("complementary", &[], &[]);
        let answers = runtime.block_on(search_all(requests));
        let results = Found::new(answers, SortBy::Relevance, None).unwrap();
        let names: Vec<_> = results
            .shown
            .iter()
            .map(|card| &card.project.name)
            .collect();
        assert!(
            names.iter().any(|name| name.contains("Complementary")),
            "{names:?}"
        );
    }
}
