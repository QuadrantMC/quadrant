//! The Search page's pure logic: the filters, and the request each provider
//! gets from them. [`quadrant_core::search`] picks the providers and orders
//! the results.

use gpui::SharedString;
use quadrant_core::{
    models::{LocalModpack, ModLoader, ModType, stated_version},
    providers::{FileQuery, Provider, SearchQuery, SortBy},
    search::{MergedCategory, ProviderQuery, locked_to, plan_providers, rules_out},
    settings::SavedFilters,
};

use crate::{assets::MdIcon, i18n::t};

/// Results are paged client-side over the merged provider lists.
pub const PAGE_SIZE: usize = 25;

/// What kind of content the search is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ContentType {
    Modpacks,
    Mods,
    ResourcePacks,
    Shaders,
}

impl ContentType {
    pub const ALL: [ContentType; 4] = [
        ContentType::Modpacks,
        ContentType::Mods,
        ContentType::ResourcePacks,
        ContentType::Shaders,
    ];

    pub fn mod_type(self) -> ModType {
        match self {
            ContentType::Modpacks => ModType::Modpack,
            ContentType::Mods => ModType::Mod,
            ContentType::ResourcePacks => ModType::ResourcePack,
            ContentType::Shaders => ModType::ShaderPack,
        }
    }

    pub fn label_key(self) -> &'static str {
        match self {
            ContentType::Modpacks => "contentModpacks",
            ContentType::Mods => "contentMods",
            ContentType::ResourcePacks => "contentResourcePacks",
            ContentType::Shaders => "contentShaders",
        }
    }

    pub fn icon(self) -> MdIcon {
        match self {
            ContentType::Modpacks => MdIcon::Archive,
            ContentType::Mods => MdIcon::Extension,
            ContentType::ResourcePacks => MdIcon::GridView,
            ContentType::Shaders => MdIcon::WbSunny,
        }
    }

    /// Whether it is made for a loader.
    pub fn has_loader(self) -> bool {
        matches!(self, ContentType::Mods | ContentType::Modpacks)
    }

    /// Whether it goes into a modpack or the game that plays one.
    pub fn has_target(self) -> bool {
        self != ContentType::Modpacks
    }
}

/// The locale key of a sort order.
pub fn sort_label_key(sort: SortBy) -> &'static str {
    match sort {
        SortBy::Relevance => "sortRelevance",
        SortBy::Downloads => "sortDownloads",
        SortBy::Name => "sortName",
        SortBy::Updated => "sortUpdated",
    }
}

/// The loaders at least one of `providers` can search, or every loader when
/// none is on.
pub fn loader_options(providers: &[Provider]) -> Vec<ModLoader> {
    ModLoader::KNOWN
        .into_iter()
        .filter(|loader| {
            providers.is_empty() || providers.iter().any(|provider| provider.supports(*loader))
        })
        .collect()
}

/// Facet headers in the order the sidebar shows them; others go last.
const HEADER_ORDER: [&str; 4] = [
    "categories",
    "resolutions",
    "features",
    "performance impact",
];

/// A sidebar group of facets.
#[derive(Clone, PartialEq, Debug)]
pub struct Section {
    pub header: String,
    /// Drawn as wrapping pills rather than a checkbox list.
    pub pills: bool,
    /// Indexes into the categories the section was made from.
    pub options: Vec<usize>,
}

impl Section {
    /// The header as the sidebar shows it, in the current language.
    pub fn title(&self) -> SharedString {
        header_title(&self.header)
    }
}

pub fn sections(categories: &[MergedCategory]) -> Vec<Section> {
    let mut sections: Vec<Section> = Vec::new();
    for (index, category) in categories.iter().enumerate() {
        match sections
            .iter_mut()
            .find(|section| section.header == category.header)
        {
            Some(section) => section.options.push(index),
            None => sections.push(Section {
                header: category.header.clone(),
                pills: matches!(
                    category.header.as_str(),
                    "resolutions" | "performance impact"
                ),
                options: vec![index],
            }),
        }
    }
    let rank = |header: &str| {
        HEADER_ORDER
            .iter()
            .position(|known| *known == header)
            .unwrap_or(HEADER_ORDER.len())
    };
    sections.sort_by_key(|section| rank(&section.header));
    sections
}

fn header_title(header: &str) -> SharedString {
    match header {
        "categories" => t("categories"),
        "resolutions" => t("resolution"),
        "features" => t("features"),
        "performance impact" => t("performanceImpact"),
        other => other
            .split(' ')
            .map(|word| {
                let mut chars = word.chars();
                chars
                    .next()
                    .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                    .unwrap_or_default()
            })
            .collect::<Vec<_>>()
            .join(" ")
            .into(),
    }
}

/// An active filter, shown as a removable chip.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Chip {
    Category { key: String, name: String },
    Loader(ModLoader),
    OpenSource,
    Target(String),
}

impl Chip {
    pub fn label(&self) -> String {
        match self {
            Chip::Category { name, .. } => name.clone(),
            Chip::Loader(loader) => loader.to_string(),
            Chip::OpenSource => t("openSourceOnly").to_string(),
            Chip::Target(name) => {
                crate::i18n::t_with("targetModpackChip", &[("name", name)]).to_string()
            }
        }
    }
}

/// Everything that narrows a search besides its text.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Filters {
    pub content: ContentType,
    pub sort: SortBy,
    /// The user's source toggles, before a category lock or "open source
    /// only" narrows them.
    pub curseforge: bool,
    pub modrinth: bool,
    /// `None` searches every version.
    pub version: Option<String>,
    pub loader: Option<ModLoader>,
    /// Merged category keys, in the order they were picked.
    pub selected: Vec<String>,
    pub open_source: bool,
    /// The modpack results install into.
    pub target: Option<String>,
}

impl Default for Filters {
    fn default() -> Self {
        Self {
            content: ContentType::Mods,
            sort: SortBy::Relevance,
            curseforge: Provider::CurseForge.is_available(),
            modrinth: true,
            version: None,
            loader: None,
            selected: Vec::new(),
            open_source: false,
            target: None,
        }
    }
}

impl Filters {
    /// The filters `saved` holds, with the settings' source toggles.
    pub fn restore(saved: SavedFilters, curseforge: bool, modrinth: bool) -> Self {
        let named = |name: String| Some(name).filter(|name| !name.is_empty());
        let content = match saved.content_type.as_str() {
            "Modpack" => ContentType::Modpacks,
            "ResourcePack" => ContentType::ResourcePacks,
            "ShaderPack" | "Shader" => ContentType::Shaders,
            _ => ContentType::Mods,
        };
        Self {
            content,
            sort: SortBy::ALL
                .into_iter()
                .find(|sort| sort.value() == saved.sort_by)
                .unwrap_or(SortBy::Relevance),
            curseforge: curseforge && Provider::CurseForge.is_available(),
            modrinth,
            version: named(saved.version).filter(|version| version != "any"),
            loader: named(saved.loader)
                .map(ModLoader::from)
                .filter(|loader| *loader != ModLoader::Unknown),
            selected: saved.selected,
            open_source: saved.open_source,
            target: named(saved.target_modpack).filter(|_| content.has_target()),
        }
    }

    pub fn to_saved(&self, collapsed: bool) -> SavedFilters {
        let content = match self.content {
            ContentType::Modpacks => "Modpack",
            ContentType::Mods => "Mod",
            ContentType::ResourcePacks => "ResourcePack",
            ContentType::Shaders => "ShaderPack",
        };
        SavedFilters {
            content_type: content.into(),
            sort_by: self.sort.value().into(),
            version: self.version.clone().unwrap_or_else(|| "any".into()),
            loader: self
                .loader
                .map(|loader| loader.to_string())
                .unwrap_or_default(),
            selected: self.selected.clone(),
            open_source: self.open_source,
            target_modpack: self.target.clone().unwrap_or_default(),
            filters_collapsed: collapsed,
        }
    }

    fn selected_categories<'a>(
        &'a self,
        categories: &'a [MergedCategory],
    ) -> impl Iterator<Item = &'a MergedCategory> {
        self.selected
            .iter()
            .filter_map(|key| categories.iter().find(|category| &category.key == key))
    }

    /// A category that exists on one provider alone narrows the search to it.
    pub fn lock(&self, categories: &[MergedCategory]) -> Option<Provider> {
        locked_to(self.selected_categories(categories))
    }

    fn plan(&self, categories: &[MergedCategory], loader: Option<ModLoader>) -> Vec<ProviderQuery> {
        let enabled: Vec<_> = Provider::available()
            .iter()
            .copied()
            .filter(|provider| self.source_on(*provider))
            .collect();
        let selected: Vec<_> = self.selected_categories(categories).collect();
        plan_providers(&enabled, &selected, self.open_source, loader)
    }

    /// The providers the search can use, whatever loader is picked.
    pub fn active_providers(&self, categories: &[MergedCategory]) -> Vec<Provider> {
        self.plan(categories, None)
            .into_iter()
            .map(|query| query.provider)
            .collect()
    }

    /// Whether a source toggle is greyed out by the lock or "open source only".
    pub fn source_disabled(&self, provider: Provider, categories: &[MergedCategory]) -> bool {
        rules_out(provider, self.lock(categories), self.open_source)
    }

    /// Whether the user left `provider` on.
    fn source_on(&self, provider: Provider) -> bool {
        match provider {
            Provider::CurseForge => self.curseforge,
            Provider::Modrinth => self.modrinth,
        }
    }

    pub fn toggle_source(&mut self, provider: Provider) {
        match provider {
            Provider::CurseForge => self.curseforge = !self.curseforge,
            Provider::Modrinth => self.modrinth = !self.modrinth,
        }
    }

    /// A single-provider facet is unusable when its provider is off, locked
    /// out (`lock`, from [`Self::lock`]), or excluded by "open source only".
    pub fn category_disabled(&self, category: &MergedCategory, lock: Option<Provider>) -> bool {
        category.only_on().is_some_and(|provider| {
            !self.source_on(provider) || rules_out(provider, lock, self.open_source)
        })
    }

    pub fn toggle_category(&mut self, key: &str) {
        match self.selected.iter().position(|selected| selected == key) {
            Some(index) => {
                self.selected.remove(index);
            }
            None => self.selected.push(key.to_string()),
        }
    }

    /// Switching content type starts over on categories and loader.
    pub fn select_content(&mut self, content: ContentType) {
        self.content = content;
        self.selected.clear();
        self.set_loader(None, None);
        if !content.has_target() {
            self.target = None;
        }
    }

    /// Picks the modpack results install into and adopts its version and
    /// loader. `None` clears the target.
    pub fn select_target(&mut self, modpack: Option<&LocalModpack>) {
        self.target = modpack.map(|modpack| modpack.name.clone());
        if let Some(modpack) = modpack {
            self.version = Some(modpack.version.clone());
            self.loader = Some(modpack.mod_loader);
        }
    }

    /// Diverging from the target's version would install the wrong file, so
    /// it drops the target.
    pub fn set_version(&mut self, version: Option<String>, target: Option<&LocalModpack>) {
        if self.target.is_some() && version.as_deref() != target.map(|t| t.version.as_str()) {
            self.target = None;
        }
        self.version = version;
    }

    pub fn set_loader(&mut self, loader: Option<ModLoader>, target: Option<&LocalModpack>) {
        if self.target.is_some() && loader != target.map(|t| t.mod_loader) {
            self.target = None;
        }
        self.loader = loader;
    }

    /// Turning "open source only" on drops CurseForge-only categories.
    pub fn toggle_open_source(&mut self, categories: &[MergedCategory]) {
        if !self.open_source {
            self.selected.retain(|key| {
                categories
                    .iter()
                    .find(|category| &category.key == key)
                    .is_none_or(|category| category.only_on() != Some(Provider::CurseForge))
            });
        }
        self.open_source = !self.open_source;
    }

    pub fn clear_all(&mut self) {
        self.selected.clear();
        self.loader = None;
        self.open_source = false;
        self.target = None;
    }

    pub fn remove_chip(&mut self, chip: &Chip) {
        match chip {
            Chip::Category { key, .. } => self.toggle_category(key),
            Chip::Loader(_) => self.loader = None,
            Chip::OpenSource => self.open_source = false,
            Chip::Target(_) => self.target = None,
        }
    }

    pub fn chips(&self, categories: &[MergedCategory]) -> Vec<Chip> {
        let mut chips: Vec<Chip> = self
            .selected_categories(categories)
            .map(|category| Chip::Category {
                key: category.key.clone(),
                name: category.name.clone(),
            })
            .collect();
        if let Some(loader) = self.loader.filter(|_| self.content.has_loader()) {
            chips.push(Chip::Loader(loader));
        }
        if self.open_source {
            chips.push(Chip::OpenSource);
        }
        if let Some(target) = &self.target {
            chips.push(Chip::Target(target.clone()));
        }
        chips
    }

    /// The files the search finds something for.
    pub fn wanted_files(&self) -> FileQuery {
        let version = self.version.as_deref().and_then(stated_version);
        FileQuery {
            minecraft: version.map(str::to_string),
            loader: self.loader.filter(|_| self.content.has_loader()),
            offset: 0,
        }
    }

    /// Whether what the search finds suits `target`, so a result can go into it
    /// without the install page.
    pub fn suit(&self, target: &LocalModpack) -> bool {
        self.content.has_target()
            && stated_version(&target.version).is_some()
            && self.version.as_ref() == Some(&target.version)
            && (!self.content.has_loader() || self.loader == Some(target.mod_loader))
    }

    /// One request per searched provider, in provider order. `offsets[i]`
    /// is how many results provider `i` already returned, for "search
    /// further"; missing entries start at zero.
    pub fn requests(
        &self,
        query: &str,
        categories: &[MergedCategory],
        offsets: &[usize],
    ) -> Vec<(Provider, SearchQuery)> {
        let wanted = self.wanted_files();
        self.plan(categories, wanted.loader)
            .into_iter()
            .enumerate()
            .map(|(index, asked)| {
                let query = SearchQuery {
                    text: query.trim().to_lowercase(),
                    mod_type: self.content.mod_type(),
                    minecraft_version: wanted.minecraft.clone(),
                    mod_loader: wanted.loader,
                    categories: asked.categories,
                    open_source: self.open_source,
                    sort: self.sort,
                    offset: offsets
                        .get(index)
                        .copied()
                        .unwrap_or(0)
                        .try_into()
                        .unwrap_or(u32::MAX),
                };
                (asked.provider, query)
            })
            .collect()
    }
}

/// How many pages `count` results fill; at least one.
pub fn page_count(count: usize) -> usize {
    count.div_ceil(PAGE_SIZE).max(1)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use quadrant_core::{
        models::{ModSource, NO_VERSION},
        providers::{Project, SearchCategory},
        search::merge_categories,
        settings,
    };
    use serde_json::json;

    pub fn result(name: &str, source: ModSource, downloads: i64, updated: &str) -> Project {
        Project {
            name: name.into(),
            id: format!("{name}-id"),
            download_count: downloads,
            version: String::new(),
            date_modified: updated.into(),
            mod_type: ModType::Mod,
            source,
            slug: name.to_lowercase(),
            thumbnail_urls: Vec::new(),
            url: format!("https://modrinth.com/mod/{}", name.to_lowercase()),
            description: format!("{name} does things."),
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

    pub fn modpack(name: &str, version: &str, loader: ModLoader) -> LocalModpack {
        LocalModpack {
            name: name.into(),
            version: version.into(),
            mod_loader: loader,
            mods: Vec::new(),
            unknown_mods: false,
            unlisted: Vec::new(),
            is_applied: false,
            last_synced: 0,
            modpack_id: None,
            manifest_error: None,
            mod_states: Vec::new(),
            server: None,
            notes: Default::default(),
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
                category(
                    "424",
                    "Map and Information",
                    "categories",
                    ModSource::CurseForge,
                ),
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

    #[test]
    fn sections_follow_the_header_order() {
        let sections = sections(&merged());
        let headers: Vec<_> = sections.iter().map(|s| (s.title(), s.pills)).collect();
        assert_eq!(
            headers,
            [("Categories".into(), false), ("Resolution".into(), true)]
        );
        assert_eq!(sections[0].options.len(), 3);
    }

    #[test]
    fn a_one_provider_category_locks_the_search_to_it() {
        let categories = merged();
        let mut filters = Filters {
            curseforge: true,
            ..Filters::default()
        };
        filters.toggle_category("categories:optimization");
        assert_eq!(filters.lock(&categories), Some(Provider::Modrinth));
        assert!(
            !filters
                .active_providers(&categories)
                .contains(&Provider::CurseForge)
        );
        assert!(filters.source_disabled(Provider::CurseForge, &categories));
        let mapping = &categories[3];
        assert!(filters.category_disabled(mapping, filters.lock(&categories)));
        filters.toggle_category("categories:optimization");
        assert_eq!(filters.lock(&categories), None);
    }

    #[test]
    fn open_source_drops_curseforge_only_categories() {
        let categories = merged();
        let mut filters = Filters::default();
        filters.toggle_category("categories:mapandinformation");
        filters.toggle_category("categories:worldgen");
        filters.toggle_open_source(&categories);
        assert_eq!(filters.selected, ["categories:worldgen"]);
        assert!(
            !filters
                .active_providers(&categories)
                .contains(&Provider::CurseForge)
        );
        assert_eq!(filters.chips(&categories).len(), 2);
    }

    #[test]
    fn requests_carry_the_filters_per_provider() {
        let categories = merged();
        let mut filters = Filters {
            sort: SortBy::Downloads,
            ..Filters::default()
        };
        filters.toggle_category("categories:worldgen");
        filters.set_version(Some("1.21.1".into()), None);
        filters.set_loader(Some(ModLoader::Fabric), None);
        let requests = filters.requests("  Sodium ", &categories, &[30]);
        let modrinth = &requests.last().unwrap().1;
        assert_eq!(requests.last().unwrap().0, Provider::Modrinth);
        assert_eq!(modrinth.text, "sodium");
        assert_eq!(modrinth.mod_type, ModType::Mod);
        assert_eq!(modrinth.minecraft_version.as_deref(), Some("1.21.1"));
        assert_eq!(modrinth.mod_loader, Some(ModLoader::Fabric));
        assert_eq!(modrinth.categories, ["worldgen"]);
        assert_eq!(modrinth.sort, SortBy::Downloads);
        assert_eq!(requests[0].1.offset, 30);
    }

    #[test]
    fn packs_ignore_the_loader() {
        let mut filters = Filters {
            loader: Some(ModLoader::Fabric),
            ..Filters::default()
        };
        filters.select_content(ContentType::Shaders);
        assert_eq!(filters.loader, None);
        filters.loader = Some(ModLoader::Rift);
        let requests = filters.requests("", &[], &[]);
        assert_eq!(requests[0].1.mod_type, ModType::ShaderPack);
        assert_eq!(requests[0].1.mod_loader, None);
        assert!(filters.chips(&[]).is_empty());
    }

    #[test]
    fn modpacks_have_a_loader_and_go_into_no_modpack() {
        let pack = modpack("Alpha", "1.21.1", ModLoader::Fabric);
        let mut filters = Filters::default();
        filters.select_target(Some(&pack));
        filters.select_content(ContentType::Modpacks);
        assert_eq!(filters.target, None);
        filters.set_version(Some("1.21.1".into()), None);
        filters.set_loader(Some(ModLoader::Fabric), None);
        assert!(!filters.suit(&pack));
        for (_, query) in filters.requests("", &[], &[]) {
            assert_eq!(query.mod_type, ModType::Modpack);
            assert_eq!(query.mod_loader, Some(ModLoader::Fabric));
        }
        let restored = Filters::restore(filters.to_saved(false), filters.curseforge, true);
        assert_eq!(restored, filters);
    }

    #[test]
    fn results_suit_a_target_while_the_filters_match_it() {
        let pack = modpack("Alpha", "1.21.1", ModLoader::Fabric);
        let mut filters = Filters::default();
        filters.select_target(Some(&pack));
        assert_eq!(filters.version.as_deref(), Some("1.21.1"));
        assert_eq!(filters.loader, Some(ModLoader::Fabric));
        assert!(filters.suit(&pack));

        filters.set_loader(Some(ModLoader::Fabric), Some(&pack));
        assert_eq!(filters.target.as_deref(), Some("Alpha"));
        filters.set_version(Some("1.20.1".into()), Some(&pack));
        assert_eq!(filters.target, None);
        assert!(!filters.suit(&pack));
    }

    #[test]
    fn a_target_with_an_unknown_loader_can_be_searched_for() {
        let pack = modpack("Old", "1.2.5", ModLoader::Unknown);
        let mut filters = Filters::default();
        filters.select_target(Some(&pack));
        let requests = filters.requests("", &[], &[]);
        assert_eq!(requests.len(), Provider::available().len());
        assert!(filters.suit(&pack));
    }

    #[test]
    fn a_target_without_a_version_is_searched_for_with_any() {
        let pack = modpack("Folder", NO_VERSION, ModLoader::Fabric);
        let mut filters = Filters::default();
        filters.select_target(Some(&pack));
        for (_, query) in filters.requests("", &[], &[]) {
            assert_eq!(query.minecraft_version, None);
        }
        assert!(!filters.suit(&pack), "its install page asks for a version");
    }

    #[test]
    fn no_active_provider_means_no_requests() {
        // CurseForge starts on in `curseforge` builds, so turn off whatever
        // the defaults enable rather than Modrinth alone.
        let mut filters = Filters::default();
        filters.toggle_source(Provider::Modrinth);
        if filters.curseforge {
            filters.toggle_source(Provider::CurseForge);
        }
        assert!(filters.requests("", &[], &[]).is_empty());
    }

    #[test]
    fn filters_survive_a_save_and_restore() {
        let mut filters = Filters {
            content: ContentType::Shaders,
            sort: SortBy::Updated,
            version: Some("1.21.1".into()),
            open_source: true,
            target: Some("Alpha".into()),
            ..Filters::default()
        };
        filters.toggle_category("categories:worldgen");
        let mut values = settings::Values::new();
        settings::SEARCH_FILTERS.write(&mut values, filters.to_saved(true));
        assert_eq!(
            values["searchFilters"],
            json!({
                "contentType": "ShaderPack",
                "sortBy": "updated",
                "version": "1.21.1",
                "loader": "",
                "selected": ["categories:worldgen"],
                "openSource": true,
                "targetModpack": "Alpha",
                "filtersCollapsed": true,
            })
        );
        let saved = settings::SEARCH_FILTERS.read(&values);
        assert_eq!(Filters::restore(saved, true, true), filters);
    }

    #[test]
    fn filters_saved_by_other_versions_restore_what_they_name() {
        let restored = |saved: serde_json::Value| {
            let saved = settings::SEARCH_FILTERS.parse(Some(&saved));
            Filters::restore(saved, true, false)
        };
        let defaults = Filters {
            modrinth: false,
            ..Filters::default()
        };
        assert_eq!(restored(json!({})), defaults);
        assert_eq!(
            restored(json!({ "sortBy": "luck", "loader": "?" })),
            defaults
        );
        let saved = json!({ "contentType": "Shader", "version": "any", "loader": "Fabric" });
        let shaders = Filters {
            content: ContentType::Shaders,
            loader: Some(ModLoader::Fabric),
            ..defaults
        };
        assert_eq!(restored(saved), shaders);
    }

    #[test]
    fn page_counts_round_up() {
        assert_eq!(page_count(0), 1);
        assert_eq!(page_count(26), 2);
    }

    #[test]
    fn loader_options_follow_the_providers() {
        assert_eq!(loader_options(&[Provider::CurseForge]).len(), 5);
        assert_eq!(loader_options(&[Provider::Modrinth]).len(), 13);
        assert_eq!(loader_options(&[]).len(), 13);
    }
}
