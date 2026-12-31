//! The sites mods are looked up on and downloaded from.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    FilePage, FileQuery, Project, SearchCategory, SearchQuery, SortBy, curseforge, modrinth,
    slug_key,
};
use crate::{
    Result,
    error::ErrorCode,
    models::{ModLoader, ModSource, ModType, UniversalModFile},
};

/// A site to ask. A request it refuses is an error and never an empty answer,
/// and a project it doesn't have, or no longer, is [`ErrorCode::NotFound`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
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

impl From<Provider> for Value {
    fn from(provider: Provider) -> Self {
        match provider {
            Provider::CurseForge => "curseforge".into(),
            Provider::Modrinth => "modrinth".into(),
        }
    }
}

impl ModSource {
    /// The provider to ask about the entry. Nobody knows more about a link or
    /// an upload, and a build without CurseForge has no key to ask it with.
    pub fn provider(&self) -> Result<Provider, ErrorCode> {
        let provider = self.site().ok_or(ErrorCode::UnsupportedDownload)?;
        if provider.is_available() {
            Ok(provider)
        } else {
            Err(ErrorCode::CurseforgeDisabled)
        }
    }

    /// The provider the entry's page is on, even if this build can't ask it.
    pub fn site(&self) -> Option<Provider> {
        match self {
            Self::CurseForge => Some(Provider::CurseForge),
            Self::Modrinth => Some(Provider::Modrinth),
            Self::Online | Self::Quadrant => None,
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

    pub fn is_available(self) -> bool {
        Self::available().contains(&self)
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

    /// A page of results.
    pub async fn search(self, query: SearchQuery) -> Result<Vec<Project>> {
        match self {
            Self::CurseForge => curseforge::search(query).await,
            Self::Modrinth => modrinth::search(query).await,
        }
    }

    /// The categories a search for `mod_type` can be narrowed to.
    pub async fn categories(self, mod_type: ModType) -> Result<Vec<SearchCategory>> {
        match self {
            Self::CurseForge => curseforge::categories(mod_type).await,
            Self::Modrinth => modrinth::categories(mod_type).await,
        }
    }

    /// The project with this id or, on Modrinth, this slug.
    pub async fn project(self, id: &str) -> Result<Project> {
        match self {
            Self::CurseForge => curseforge::project(id).await,
            Self::Modrinth => modrinth::project(id).await,
        }
    }

    /// The project of this type with this slug, if there is one.
    pub async fn project_by_slug(self, slug: &str, mod_type: ModType) -> Result<Option<Project>> {
        let Some(wanted) = slug_key(slug) else {
            return Ok(None);
        };
        let found = match self {
            Self::CurseForge => curseforge::project_by_slug(&wanted, mod_type).await?,
            Self::Modrinth => modrinth::project_by_slug(&wanted).await?,
        };
        Ok(found.filter(|project| {
            project.mod_type == mod_type && slug_key(&project.slug) == Some(wanted)
        }))
    }

    /// `project`, which is on the other provider, on this one: by its slug, or
    /// else among what a search for its name finds.
    pub async fn twin_of(self, project: &Project) -> Result<Option<Project>> {
        let Some(own) = project.source.site().filter(|own| *own != self) else {
            return Ok(None);
        };
        let by_slug = self.project_by_slug(&project.slug, project.mod_type);
        if let Some(twin) = by_slug.await? {
            return Ok(Some(twin));
        }
        let mut project = project.clone();
        if project.authors.is_empty() {
            project.authors = own.owners(&project.id).await?;
        }
        let query = SearchQuery {
            text: project.name.clone(),
            mod_type: project.mod_type,
            minecraft_version: None,
            mod_loader: None,
            categories: Vec::new(),
            open_source: false,
            sort: SortBy::Relevance,
            offset: 0,
        };
        let found = self.search(query).await?;
        Ok(found.into_iter().find(|it| project.is_twin_of(it)))
    }

    /// A page of the project's files, the newest first.
    pub async fn files(self, id: &str, query: FileQuery) -> Result<FilePage> {
        match self {
            Self::CurseForge => curseforge::files(id, query).await,
            Self::Modrinth => modrinth::files(id, query).await,
        }
    }

    /// The project's newest files that are data packs.
    pub(crate) async fn data_pack_files(
        self,
        id: &str,
        minecraft: Option<String>,
    ) -> Result<FilePage> {
        match self {
            Self::CurseForge => {
                let query = FileQuery {
                    minecraft,
                    ..FileQuery::default()
                };
                curseforge::files(id, query).await
            }
            Self::Modrinth => modrinth::data_pack_files(id, minecraft).await,
        }
    }

    /// The user names of the project's authors.
    pub async fn owners(self, id: &str) -> Result<Vec<String>> {
        match self {
            Self::CurseForge => curseforge::owners(id).await,
            Self::Modrinth => modrinth::owners(id).await,
        }
    }

    /// The projects this one names as dependencies, each once. CurseForge's
    /// are the required ones; Modrinth doesn't tell those from optional ones.
    pub async fn dependencies(self, id: &str) -> Result<Vec<Project>> {
        match self {
            Self::CurseForge => curseforge::dependencies(id).await,
            Self::Modrinth => modrinth::dependencies(id).await,
        }
    }

    /// The project's newest file for this version and, for a mod, this loader.
    /// `None` when the provider doesn't know the loader. A file whose author
    /// bars other apps from downloading it has no URL.
    pub async fn latest_file(
        self,
        id: &str,
        minecraft_version: String,
        mod_loader: ModLoader,
        mod_type: ModType,
    ) -> Result<Option<UniversalModFile>> {
        match self {
            Self::CurseForge => {
                curseforge::latest_file(id, minecraft_version, mod_loader, mod_type).await
            }
            Self::Modrinth => {
                modrinth::latest_file(id, minecraft_version, mod_loader, mod_type).await
            }
        }
    }

    /// The project's file with this id, which Modrinth calls a version. A file
    /// of another project is not found.
    pub(crate) async fn file(self, id: &str, file_id: &str) -> Result<UniversalModFile> {
        match self {
            Self::CurseForge => curseforge::file(id, file_id).await,
            Self::Modrinth => modrinth::file(id, file_id).await,
        }
    }

    /// The project's page.
    pub fn mod_url(self, slug: &str, mod_type: ModType) -> String {
        match self {
            Self::CurseForge => curseforge::mod_url(slug, mod_type),
            Self::Modrinth => modrinth::mod_url(slug, mod_type),
        }
    }

    /// The page of a user or author.
    pub fn user_url(self, username: &str) -> String {
        match self {
            Self::CurseForge => format!("https://curseforge.com/members/{username}"),
            Self::Modrinth => format!("https://modrinth.com/user/{username}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_leads_to_a_provider_this_build_can_ask() {
        assert_eq!(ModSource::Modrinth.provider(), Ok(Provider::Modrinth));
        let curseforge = if cfg!(feature = "curseforge") {
            Ok(Provider::CurseForge)
        } else {
            Err(ErrorCode::CurseforgeDisabled)
        };
        assert_eq!(ModSource::CurseForge.provider(), curseforge);
        for nobodys in [ModSource::Online, ModSource::Quadrant] {
            assert_eq!(nobodys.provider(), Err(ErrorCode::UnsupportedDownload));
        }
    }

    #[test]
    fn mod_url_builds_curseforge_urls() {
        let cases = [
            (ModType::Mod, "https://curseforge.com/minecraft/mc-mods/jei"),
            (
                ModType::ResourcePack,
                "https://curseforge.com/minecraft/texture-packs/jei",
            ),
            (
                ModType::ShaderPack,
                "https://curseforge.com/minecraft/shaders/jei",
            ),
            (
                ModType::Modpack,
                "https://curseforge.com/minecraft/modpacks/jei",
            ),
            (
                ModType::DataPack,
                "https://curseforge.com/minecraft/data-packs/jei",
            ),
            (ModType::Unknown, "https://curseforge.com/minecraft//jei"),
        ];
        for (mod_type, expected) in cases {
            assert_eq!(Provider::CurseForge.mod_url("jei", mod_type), expected);
        }
    }

    #[test]
    fn mod_url_builds_modrinth_urls() {
        let cases = [
            (ModType::Mod, "https://modrinth.com/mod/sodium"),
            (
                ModType::ResourcePack,
                "https://modrinth.com/resourcepack/sodium",
            ),
            (ModType::ShaderPack, "https://modrinth.com/shader/sodium"),
            (ModType::Modpack, "https://modrinth.com/modpack/sodium"),
            (ModType::DataPack, "https://modrinth.com/datapack/sodium"),
            (ModType::Unknown, "https://modrinth.com/unknown/sodium"),
        ];
        for (mod_type, expected) in cases {
            assert_eq!(Provider::Modrinth.mod_url("sodium", mod_type), expected);
        }
    }

    #[test]
    fn user_url_builds_provider_profile_urls() {
        assert_eq!(
            Provider::CurseForge.user_url("dev"),
            "https://curseforge.com/members/dev"
        );
        assert_eq!(
            Provider::Modrinth.user_url("dev"),
            "https://modrinth.com/user/dev"
        );
    }
}
