//! Repairing the mods of a modpack whose game crashed (feature `launcher`).

use quadrant_core::{
    Result,
    install::plan::InstallPlan,
    launcher::repair::{self, Game, Lack, Remedy, Repair},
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
        runs_on: &Game,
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
        let mut goes_on = done.iter().any(is_installed);
        while goes_on {
            goes_on = false;
            for (repair, done) in repairs.iter().zip(&mut done) {
                if matches!(done, Ok(Repaired::Lacks(Lack::NoneFits))) {
                    *done = self.repair_mod(modpack, repair, runs_on, tried).await;
                    goes_on |= is_installed(done);
                }
            }
        }
        done
    }

    /// Does `repair` in the pack, whose game is `runs_on`, without the
    /// files with the ids in `tried`.
    /// [`repair::find`] says where it takes mods from.
    pub async fn repair_mod(
        &self,
        modpack: &str,
        repair: &Repair,
        runs_on: &Game,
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

    fn game() -> Game {
        Game {
            minecraft: "1.21.1".into(),
            loader: None,
        }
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
            let repaired = host
                .repair_mod(PACK, &change(now), &game(), &all_tried)
                .await;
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
        let game = game();
        let last = host.repair_mod(PACK, &repair, &game, &all_tried);
        let last = last.await.unwrap();
        assert!(matches!(last, Repaired::Lacks(Lack::NoneFits)));
        assert!(folders.pack_file("a1.jar").is_file(), "it stays as it was");
    }

    #[tokio::test]
    async fn mods_that_only_work_together_are_changed_in_any_order() {
        // Each needs the one before it, of the same age.
        const CHAIN: [&str; 3] = ["a", "b", "c"];
        for order in [["a", "b", "c"], ["c", "b", "a"], ["b", "c", "a"]] {
            let fixture = Fixture::new();
            fixture.accept_pushes();
            let (host, folders) = (&fixture.host, &fixture.folders);
            folders.write_pack(&CHAIN.map(named_mod));
            for (nth, id) in CHAIN.into_iter().enumerate() {
                let needs = |range: &str| match nth.checked_sub(1) {
                    Some(before) => json!({ CHAIN[before]: range }),
                    None => json!({}),
                };
                let old = mod_jar(id, "1.0.0", needs("<2"));
                std::fs::write(folders.pack_file(&format!("{id}.jar")), old).unwrap();
                let new = mod_jar(id, "2.0.0", needs(">=2"));
                project(&fixture, id, &[(&format!("{id}2"), new)]).await;
            }
            let repairs = order.map(|id| change(&format!("{id}.jar")));
            let done = host.repair_mods(PACK, &repairs, &game(), &[]).await;
            for (id, done) in order.iter().zip(done) {
                assert!(matches!(done, Ok(Repaired::Installed { .. })), "{order:?}");
                assert!(folders.pack_file(&format!("{id}2.jar")).is_file());
            }
        }
    }
}
