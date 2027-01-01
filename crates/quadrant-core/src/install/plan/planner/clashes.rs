//! Which of the files say that they don't work with another one.

use super::Planner;
use crate::{install::plan::Clash, on_off::entry_file, providers::DependencyKind};

impl Planner<'_> {
    pub(super) fn look_for_clashes(&mut self) {
        let mut clashes = Vec::new();
        for file in &self.plan.files {
            let provider = file.chosen.project.provider;
            let name = &file.details.name;
            for dependency in file.follows() {
                let key = (provider, dependency.project_id.clone());
                let Some(project) = self
                    .answers
                    .projects
                    .get(&key)
                    .and_then(Option::as_ref)
                    .filter(|_| dependency.kind == DependencyKind::Incompatible)
                else {
                    continue;
                };
                // Sometimes only one file of the other is meant.
                let is_meant = |id: Option<&str>| {
                    dependency.file_id.is_none() || dependency.file_id.as_deref() == id
                };
                let with = match self.planned(project) {
                    Some(planned) => {
                        let planned = &self.plan.files[planned];
                        let id = planned.listed.as_ref().map(|listed| listed.id.as_str());
                        (is_meant(id) && !planned.is_off).then(|| planned.details.name.clone())
                    }
                    None => project
                        .installed_in(&self.mods)
                        .filter(|entry| {
                            let site = entry.source.site();
                            let id = site.and_then(|site| site.file_id_in(&entry.download_url));
                            let file = entry_file(&self.pack.path(), entry);
                            is_meant(id.as_deref()) && file.is_some_and(|file| file.is_on)
                        })
                        .map(|entry| entry.display_name().to_string()),
                };
                clashes.extend(with.map(|with| Clash {
                    name: name.clone(),
                    with,
                }));
            }
        }
        self.plan.clashes = clashes;
    }
}
