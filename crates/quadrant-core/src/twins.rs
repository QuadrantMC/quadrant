//! A mod that CurseForge and Modrinth both have: which of the two the user
//! prefers, and finding it on the other one.

use crate::{
    Result,
    providers::{Project, Provider},
    settings::{self, Values},
};

/// The providers that are on in the settings, the preferred one first.
pub fn enabled_providers(values: &Values) -> Vec<Provider> {
    let preferred = settings::PREFERRED_PROVIDER.read(values);
    let mut enabled: Vec<Provider> = Provider::available()
        .iter()
        .copied()
        .filter(|provider| match provider {
            Provider::CurseForge => settings::CURSEFORGE.read(values),
            Provider::Modrinth => settings::MODRINTH.read(values),
        })
        .collect();
    enabled.sort_by_key(|provider| *provider != preferred);
    enabled
}

/// Whether to install `twin` rather than `project`, the same mod on the other
/// provider. One whose author bars other apps from it can't be installed,
/// however much its provider is preferred.
pub fn prefers_twin(project: &Project, twin: &Project, preferred: Option<Provider>) -> bool {
    if project.distributable != twin.distributable {
        return twin.distributable;
    }
    twin.source
        .site()
        .is_some_and(|site| Some(site) == preferred)
}

/// The same mod on the other provider, if that is among `enabled` and has it.
pub async fn find_twin(project: &Project, enabled: &[Provider]) -> Result<Option<Project>> {
    let Some(own) = project.source.site() else {
        return Ok(None);
    };
    let Some(other) = enabled.iter().find(|provider| **provider != own) else {
        return Ok(None);
    };
    other.twin_of(project).await
}

#[cfg(all(test, feature = "curseforge"))]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{models::ModSource, test_support::ProviderServer};

    #[tokio::test]
    async fn a_mod_with_another_slug_there_is_found_by_its_name_and_author() {
        let server = ProviderServer::start().await;
        let record = |id: u32, slug: &str, author: &str| {
            json!({
                "id": id, "slug": slug, "name": "Iris Shaders", "classId": 6,
                "authors": [{ "name": author }],
            })
        };
        server.mock(|when, then| {
            when.path("/v1/mods/search").query_param("slug", "iris");
            then.status(200).json_body(json!({ "data": [] }));
        });
        server.mock(|when, then| {
            when.path("/v1/mods/search")
                .query_param("searchFilter", "Iris Shaders");
            then.status(200).json_body(json!({ "data": [
                record(1, "iris-copy", "someone"),
                record(455508, "irisshaders", "coderbot"),
            ]}));
        });
        // The record of a project, unlike a search hit, names no author.
        server.mock(|when, then| {
            when.path("/v2/project/YL57xq9U/members");
            then.status(200)
                .json_body(json!([{ "user": { "username": "coderbot" } }]));
        });
        server.mock(|when, then| {
            when.path("/v2/project/YL57xq9U");
            then.status(200).json_body(json!({
                "id": "YL57xq9U", "slug": "iris", "title": "Iris Shaders", "project_type": "mod"
            }));
        });

        let iris = Provider::Modrinth.project("YL57xq9U").await.unwrap();
        let twin = find_twin(&iris, Provider::available()).await.unwrap();
        let twin = twin.expect("CurseForge has it as irisshaders");
        assert_eq!(twin.source, ModSource::CurseForge);
        assert_eq!(twin.id, "455508");

        let alone = find_twin(&iris, &[Provider::Modrinth]).await.unwrap();
        assert_eq!(alone, None, "CurseForge is off");
    }
}
