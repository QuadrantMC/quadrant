//! What a project's file says about other projects.

use serde::Serialize;

use super::{DependencyKind, FileQuery, Project, Provider};
use crate::{Result, error::ErrorCode};

/// A project that a file needs, goes well with or doesn't work with.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Related {
    #[serde(flatten)]
    pub project: Project,
    pub kind: DependencyKind,
    /// The one file of it that is meant, when only one is.
    pub file_id: Option<String>,
}

impl Provider {
    /// What the project's file with the id `file_id`, or else its newest for
    /// `query`, says about others. Those that are gone are left out.
    pub async fn related(
        self,
        id: &str,
        file_id: Option<&str>,
        query: FileQuery,
    ) -> Result<Vec<Related>> {
        let release = match file_id {
            Some(file_id) => self.release(id, file_id).await?,
            None => {
                let page = self.releases(id, query).await?;
                page.files.into_iter().next().ok_or(ErrorCode::NoVersion)?
            }
        };
        let ids: Vec<_> = release
            .dependencies
            .iter()
            .map(|dependency| dependency.project_id.clone())
            .collect();
        let projects = self.projects(&ids).await?;
        let related = release.dependencies.into_iter().filter_map(|dependency| {
            let mut projects = projects.iter();
            let project = projects.find(|project| project.id == dependency.project_id)?;
            Some(Related {
                project: project.clone(),
                kind: dependency.kind,
                file_id: dependency.file_id,
            })
        });
        Ok(related.collect())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::test_support::ProviderServer;

    #[tokio::test]
    async fn a_file_names_projects_with_what_they_are_to_it() {
        let server = ProviderServer::start().await;
        server.mock(|when, then| {
            when.path("/v2/project/iris/version");
            then.status(200).json_body(json!([{
                "id": "2", "project_id": "iris", "date_published": "2026-01-01T00:00:00Z",
                "game_versions": ["1.21.1"], "loaders": ["fabric"],
                "dependencies": [
                    { "project_id": "sodium", "version_id": "7", "dependency_type": "required" },
                    { "project_id": "gone", "dependency_type": "optional" },
                    { "project_id": "optifine", "dependency_type": "incompatible" }
                ],
                "files": [{
                    "hashes": { "sha1": "", "sha512": "" }, "primary": true, "size": 1,
                    "url": "https://cdn.modrinth.com/data/iris/versions/2/iris.jar",
                    "filename": "iris.jar"
                }]
            }]));
        });
        server.mock(|when, then| {
            when.path("/v2/projects");
            then.status(200).json_body(json!([
                { "id": "optifine", "title": "OptiFine", "slug": "optifine", "project_type": "mod" },
                { "id": "sodium", "title": "Sodium", "slug": "sodium", "project_type": "mod" }
            ]));
        });

        let related = Provider::Modrinth
            .related("iris", None, FileQuery::default())
            .await
            .unwrap();
        let told: Vec<_> = related
            .iter()
            .map(|it| (it.project.name.as_str(), it.kind, it.file_id.as_deref()))
            .collect();
        assert_eq!(
            told,
            [
                ("Sodium", DependencyKind::Required, Some("7")),
                ("OptiFine", DependencyKind::Incompatible, None)
            ]
        );
    }
}
