//! Repairing the mods of a modpack whose game crashed (feature `launcher`).

use quadrant_core::{
    Result,
    install::{FileChoice, plan::InstallPlan},
    launcher::repair::{self, Lack, Remedy, Repair},
    modpacks::items::PackItem,
    settings,
};

use crate::QuadrantHost;

/// How a repair went.
pub enum Repaired {
    Installed {
        plan: Box<InstallPlan>,
        version: String,
        /// The ids of the file that came and of the one it took the place of.
        /// Both were tried now.
        tried: Vec<String>,
    },
    TurnedOn(Vec<PackItem>),
    /// There was nothing left to do.
    Already,
    /// Nothing helps, and nothing was changed.
    Lacks(Lack),
}

impl QuadrantHost {
    /// Does `repair` in the pack, without the files with the ids in `tried`.
    /// [`repair::find`] says where it takes mods from.
    pub async fn repair_mod(
        &self,
        modpack: &str,
        repair: &Repair,
        tried: &[String],
    ) -> Result<Repaired> {
        self.require_stopped(modpack)?;
        let pack = self.pack_dir(modpack)?;
        let prereleases = self.setting(&settings::MOD_PRERELEASES)?;
        Ok(
            match repair::find(repair, tried, &pack, prereleases).await? {
                Remedy::Install {
                    wish,
                    version,
                    replaces,
                } => {
                    let mut tried = Vec::from_iter(replaces);
                    if let FileChoice::Exact(id) = &wish.file {
                        tried.push(id.clone());
                    }
                    let plan = self.install_with_needed(modpack, &[wish]).await?;
                    Repaired::Installed {
                        plan: Box::new(plan),
                        version,
                        tried,
                    }
                }
                Remedy::TurnOn(items) => {
                    self.switch_mods(modpack, items.clone(), true).await?;
                    Repaired::TurnedOn(items)
                }
                Remedy::Nothing => Repaired::Already,
                Remedy::None(lack) => Repaired::Lacks(lack),
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::testing::{Fixture, PACK, named_mod};

    #[tokio::test]
    async fn a_mod_gets_another_version_each_time_until_none_is_left() {
        let fixture = Fixture::new();
        fixture.accept_pushes();
        let (host, folders) = (&fixture.host, &fixture.folders);
        folders.write_pack(&[named_mod("a")]);
        std::fs::write(folders.pack_file("a.jar"), "a").unwrap();
        let mut versions = Vec::new();
        for (day, version) in ["a1", "a2"].iter().enumerate() {
            let file = fixture.cached_file(version).await;
            let version = json!({
                "id": version, "project_id": "a", "version_number": version,
                "version_type": "release", "dependencies": [],
                "date_published": format!("2026-01-0{}T00:00:00Z", day + 1),
                "game_versions": ["1.21.1"], "loaders": ["fabric"],
                "files": [{
                    "hashes": { "sha1": file.sha1, "sha512": "" },
                    "url": format!(
                        "https://cdn.modrinth.com/data/a/versions/{version}/{}", file.file_name
                    ),
                    "filename": file.file_name, "primary": true, "size": file.size
                }]
            });
            let path = format!("/v2/version/{}", version["id"].as_str().unwrap());
            fixture.server.mock(|when, then| {
                when.path(path);
                then.status(200).json_body(version.clone());
            });
            versions.push(version);
        }
        let project = json!({ "id": "a", "slug": "a", "title": "a", "project_type": "mod" });
        fixture.server.mock(|when, then| {
            when.path("/v2/project/a");
            then.status(200).json_body(project.clone());
        });
        fixture.server.mock(|when, then| {
            when.path("/v2/projects");
            then.status(200).json_body(json!([project]));
        });
        fixture.server.mock(|when, then| {
            when.path("/v2/project/a/version");
            then.status(200).json_body(json!(versions));
        });

        let mut all_tried: Vec<String> = Vec::new();
        for (now, next) in [("a", "a2"), ("a2", "a1")] {
            let file = format!("{now}.jar");
            let repair = Repair::Change { file: file.clone() };
            let repaired = host.repair_mod(PACK, &repair, &all_tried).await.unwrap();
            let Repaired::Installed { version, tried, .. } = repaired else {
                panic!("nothing took the place of {now}");
            };
            assert_eq!(version, next);
            assert!(folders.pack_file(&format!("{next}.jar")).is_file());
            assert!(!folders.pack_file(&file).exists());
            all_tried.extend(tried);
        }
        let file = "a1.jar".to_string();
        let repair = Repair::Change { file };
        let last = host.repair_mod(PACK, &repair, &all_tried).await.unwrap();
        assert!(matches!(last, Repaired::Lacks(Lack::NoneFits)));
        assert!(folders.pack_file("a1.jar").is_file(), "it stays as it was");
    }
}
