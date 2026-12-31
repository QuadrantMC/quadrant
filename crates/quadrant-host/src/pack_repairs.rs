//! Repairing the mods of a modpack whose game crashed (feature `launcher`).

use quadrant_core::{
    Result,
    install::plan::InstallPlan,
    launcher::repair::{self, Lack, Remedy, Repair},
    models::ModLoader,
    modpacks::items::PackItem,
    settings,
};

use crate::QuadrantHost;

/// How a repair went.
pub enum Repaired {
    Installed {
        plan: Box<InstallPlan>,
        version: String,
        /// The id of the file that it took the place of, if that is known.
        replaced: Option<String>,
    },
    TurnedOn(Vec<PackItem>),
    /// There was nothing left to do.
    Already,
    /// Nothing helps, and nothing was changed.
    Lacks(Lack),
}

impl QuadrantHost {
    /// [`Self::repair_mod`] for each of `repairs`, with how it went.
    pub async fn repair_mods(
        &self,
        modpack: &str,
        repairs: &[Repair],
        runs_on: Option<ModLoader>,
        tried: &[String],
    ) -> Vec<Result<Repaired>> {
        let mut done = Vec::new();
        // One after the other: what one brings along may be the next.
        for repair in repairs {
            done.push(self.repair_mod(modpack, repair, runs_on, tried).await);
        }
        // The version that one of them had until now may have been what no
        // version of another worked with.
        let is_installed = |it: &Result<_>| matches!(it, Ok(Repaired::Installed { .. }));
        if done.iter().any(is_installed) {
            for (repair, done) in repairs.iter().zip(&mut done) {
                if matches!(done, Ok(Repaired::Lacks(Lack::NoneFits))) {
                    *done = self.repair_mod(modpack, repair, runs_on, tried).await;
                }
            }
        }
        done
    }

    /// Does `repair` in the pack, whose game has the loader `runs_on`, without
    /// the files with the ids in `tried`.
    /// [`repair::find`] says where it takes mods from.
    pub async fn repair_mod(
        &self,
        modpack: &str,
        repair: &Repair,
        runs_on: Option<ModLoader>,
        tried: &[String],
    ) -> Result<Repaired> {
        self.require_stopped(modpack)?;
        let pack = self.pack_dir(modpack)?;
        let prereleases = self.setting(&settings::MOD_PRERELEASES)?;
        Ok(
            match repair::find(repair, runs_on, tried, &pack, prereleases).await? {
                Remedy::Install {
                    wish,
                    version,
                    replaces,
                } => {
                    let plan = self.install_with_needed(modpack, &[wish]).await?;
                    Repaired::Installed {
                        plan: Box::new(plan),
                        version,
                        replaced: replaces,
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
    use quadrant_core::cache;
    use serde_json::{Value, json};

    use super::*;
    use crate::testing::{Fixture, PACK, jar_about, named_mod};

    /// The project `id` at Modrinth with these versions, the oldest first,
    /// each with its jar.
    async fn project(fixture: &Fixture, id: &str, files: &[(&str, Vec<u8>)]) {
        let mut versions = Vec::new();
        for (day, (version, jar)) in files.iter().enumerate() {
            let (sha1, file) = (cache::file_hash(jar), format!("{version}.jar"));
            cache::add_cache_index(file.clone(), jar, sha1.clone())
                .await
                .unwrap();
            let version_json = json!({
                "id": version, "project_id": id, "version_number": version,
                "version_type": "release", "dependencies": [],
                "date_published": format!("2026-01-0{}T00:00:00Z", day + 1),
                "game_versions": ["1.21.1"], "loaders": ["fabric"],
                "files": [{
                    "hashes": { "sha1": sha1, "sha512": "" },
                    "url": format!("https://cdn.modrinth.com/data/{id}/versions/{version}/{file}"),
                    "filename": file, "primary": true, "size": jar.len()
                }]
            });
            fixture.server.mock(|when, then| {
                when.path(format!("/v2/version/{version}"));
                then.status(200).json_body(version_json.clone());
            });
            versions.push(version_json);
        }
        let project = json!({ "id": id, "slug": id, "title": id, "project_type": "mod" });
        fixture.server.mock(|when, then| {
            when.path(format!("/v2/project/{id}"));
            then.status(200).json_body(project.clone());
        });
        fixture.server.mock(|when, then| {
            when.path("/v2/projects")
                .query_param("ids", json!([id]).to_string());
            then.status(200).json_body(json!([project]));
        });
        fixture.server.mock(|when, then| {
            when.path(format!("/v2/project/{id}/version"));
            then.status(200).json_body(json!(versions));
        });
    }

    fn mod_jar(id: &str, version: &str, depends: Value) -> Vec<u8> {
        jar_about(&json!({
            "schemaVersion": 1, "id": id, "version": version, "depends": depends,
        }))
    }

    fn change(file: &str) -> Repair {
        Repair::Change { file: file.into() }
    }

    #[tokio::test]
    async fn a_mod_gets_another_version_each_time_until_none_is_left() {
        let fixture = Fixture::new();
        fixture.accept_pushes();
        let (host, folders) = (&fixture.host, &fixture.folders);
        folders.write_pack(&[named_mod("a")]);
        std::fs::write(folders.pack_file("a.jar"), "a").unwrap();
        let jar = |version| mod_jar("a", version, json!({}));
        project(&fixture, "a", &[("a1", jar("1")), ("a2", jar("2"))]).await;

        let mut all_tried: Vec<String> = Vec::new();
        for (now, next) in [("a.jar", "a2"), ("a2.jar", "a1")] {
            let repaired = host.repair_mod(PACK, &change(now), None, &all_tried).await;
            let Repaired::Installed {
                version, replaced, ..
            } = repaired.unwrap()
            else {
                panic!("nothing took the place of {now}");
            };
            assert_eq!(version, next);
            assert!(folders.pack_file(&format!("{next}.jar")).is_file());
            assert!(!folders.pack_file(now).exists());
            all_tried.extend(replaced);
        }
        let repair = change("a1.jar");
        let last = host.repair_mod(PACK, &repair, None, &all_tried);
        let last = last.await.unwrap();
        assert!(matches!(last, Repaired::Lacks(Lack::NoneFits)));
        assert!(folders.pack_file("a1.jar").is_file(), "it stays as it was");
    }

    #[tokio::test]
    async fn mods_that_only_work_together_are_changed_in_any_order() {
        for order in [["sky.jar", "looks.jar"], ["looks.jar", "sky.jar"]] {
            let fixture = Fixture::new();
            fixture.accept_pushes();
            let (host, folders) = (&fixture.host, &fixture.folders);
            folders.write_pack(&["sky", "looks"].map(named_mod));
            let looks = |version, sky| mod_jar("looks", version, json!({ "sky": sky }));
            let sky = |version| mod_jar("sky", version, json!({}));
            std::fs::write(folders.pack_file("sky.jar"), sky("1.0.0")).unwrap();
            std::fs::write(folders.pack_file("looks.jar"), looks("1.0.0", "<2")).unwrap();
            project(&fixture, "sky", &[("sky2", sky("2.0.0"))]).await;
            project(&fixture, "looks", &[("looks2", looks("2.0.0", ">=2"))]).await;

            let done = host.repair_mods(PACK, &order.map(change), None, &[]).await;
            for done in done {
                assert!(matches!(done, Ok(Repaired::Installed { .. })), "{order:?}");
            }
            assert!(folders.pack_file("sky2.jar").is_file());
            assert!(folders.pack_file("looks2.jar").is_file());
        }
    }
}
