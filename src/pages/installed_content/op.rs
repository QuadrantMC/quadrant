//! What is done with resource packs and shaders.

use gpui::{App, SharedString};
use quadrant_core::{
    identify::FileKind,
    loose::{LooseFile, LooseFiles},
    models::PrereleaseChoice,
    recently_deleted::DeletedItem,
    rules::Rules,
};
use quadrant_host::QuadrantHost;
use std::path::PathBuf;

use super::model::{CopyTarget, SectionFiles, SectionRef, count_files};
use crate::{
    i18n::{describe, t, t_count, t_with},
    ops,
    pages::recently_deleted,
    snackbar::{self, SnackbarKind},
};

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Asks the websites what these are and whether there are newer ones.
    Check(Vec<SectionFiles>),
    /// Puts the update of each in its place, which is another version of it.
    Update(Vec<(SectionRef, LooseFile)>),
    Switch {
        files: Vec<SectionFiles>,
        on: bool,
    },
    /// Decides about the updates of packs.
    Rule {
        files: Vec<(SectionRef, LooseFile)>,
        change: RuleChange,
    },
    Copy(Vec<CopyTarget>),
    Delete(Vec<SectionFiles>),
    /// Adds files of this computer to games.
    Add {
        paths: Vec<PathBuf>,
        to: Vec<Destination>,
    },
}

/// A game that something goes to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    pub location: String,
    pub title: SharedString,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuleChange {
    Lock(bool),
    Prereleases(PrereleaseChoice),
}

impl RuleChange {
    fn of(self, rules: Rules) -> Rules {
        match self {
            Self::Lock(locked) => Rules { locked, ..rules },
            Self::Prereleases(prereleases) => Rules {
                prereleases,
                ..rules
            },
        }
    }
}

/// What came of an op.
#[derive(Debug, Default)]
pub struct Done {
    /// How many files it touched.
    count: usize,
    /// What the websites say now.
    pub told: Vec<(SectionRef, LooseFiles)>,
    deleted: Vec<DeletedItem>,
    /// What didn't work out, by name, while the rest did.
    failed: Vec<(String, Option<SharedString>)>,
}

impl ops::Op for Op {
    type Done = Done;

    /// A game is changed by one op at a time, which the host insists on too.
    /// What only asks or reads waits for nothing but itself.
    fn waits_for(&self, running: &Self) -> bool {
        match (self, running) {
            (Self::Check(_), Self::Check(_)) => true,
            (Self::Check(_), _) | (_, Self::Check(_)) => false,
            // The host lets go of the game at once.
            (Self::Rule { files, .. }, other) | (other, Self::Rule { files, .. }) => files
                .iter()
                .any(|(section, file)| other.is_about(section, &file.file_name)),
            _ => {
                let reads = |op: &Self| match op {
                    Self::Copy(targets) => sources(targets),
                    _ => Vec::new(),
                };
                let overlap = |some: &[String], others: &[String]| {
                    some.iter().any(|location| others.contains(location))
                };
                let (ours, theirs) = (self.changes(), running.changes());
                overlap(&ours, &theirs)
                    || overlap(&reads(self), &theirs)
                    || overlap(&ours, &reads(running))
            }
        }
    }

    async fn perform(self, host: QuadrantHost) -> anyhow::Result<Done> {
        let mut done = Done::default();
        match self {
            Self::Check(groups) => {
                for SectionFiles {
                    section,
                    file_names,
                } in groups
                {
                    let found = host.check_content(&section.location, section.mod_type, file_names);
                    done.told.push((section.clone(), found.await?));
                }
            }
            Self::Update(files) => {
                for (section, file) in files {
                    let SectionRef { location, mod_type } = &section;
                    let name = match host.update_content(location, *mod_type, &file).await {
                        Ok(name) => name,
                        Err(error) => {
                            log::warn!("Couldn't update {}: {error:#}", file.file_name);
                            done.failed.push((title(&file), Some(describe(error))));
                            continue;
                        }
                    };
                    done.count += 1;
                    done.look_again(&host, section, name).await;
                }
            }
            Self::Switch { files, on } => {
                for SectionFiles {
                    section,
                    file_names,
                } in files
                {
                    let SectionRef { location, mod_type } = &section;
                    host.switch_content(location, *mod_type, &file_names, on)
                        .await?;
                    done.count += file_names.len();
                }
            }
            Self::Rule { files, change } => {
                for (section, file) in files {
                    let Some(project) = &file.project else {
                        continue;
                    };
                    let rules = change.of(file.rules);
                    let project = (&project.source, &project.id[..]);
                    let SectionRef { location, mod_type } = &section;
                    host.set_content_rules(location, *mod_type, project, rules)?;
                    done.count += 1;
                    // Nobody has to be asked about one that gets no updates.
                    if rules.locked {
                        let file = LooseFile {
                            rules,
                            update: None,
                            ..file
                        };
                        done.tell(section, file);
                    } else {
                        let name = file.file_name.clone();
                        // In case nobody answers now.
                        done.tell(section.clone(), LooseFile { rules, ..file });
                        done.look_again(&host, section, name).await;
                    }
                }
            }
            Self::Copy(targets) => {
                for target in targets {
                    for group in target.groups {
                        let SectionRef { location, mod_type } = group.section;
                        let copied = host.copy_content(
                            &location,
                            &target.location,
                            mod_type,
                            group.file_names,
                        );
                        done.count += copied.await?;
                    }
                }
            }
            Self::Delete(groups) => {
                for group in groups {
                    let SectionRef { location, mod_type } = group.section;
                    let files = group.file_names;
                    let deleted = host.delete_content(&location, mod_type, files.clone());
                    match deleted.await {
                        Ok(those) => {
                            done.deleted.extend(those.deleted);
                            for (file, error) in those.failed {
                                log::warn!("Couldn't delete {file} of {location}: {error:#}");
                                done.fail(file, Some(describe(error)));
                            }
                        }
                        // Another game may still let go of its own.
                        Err(error) => {
                            log::warn!("Couldn't delete packs of {location}: {error:#}");
                            let why = describe(error);
                            for file in files {
                                done.fail(file, Some(why.clone()));
                            }
                        }
                    }
                }
            }
            Self::Add { paths, to } => {
                for Destination { location, .. } in to {
                    done.add(&host, paths.clone(), &location).await?;
                }
            }
        }
        Ok(done)
    }

    fn ended(&self, result: &Result<Done, SharedString>, cx: &mut App) {
        let done = match result {
            Ok(done) => done,
            Err(error) => return snackbar::show(cx, SnackbarKind::Error, error.clone()),
        };
        if let Self::Delete(_) = self
            && !done.deleted.is_empty()
        {
            let text = match &done.deleted[..] {
                [only] => t_with("installedContentDeleted", &[("file", &only.name)]),
                all => t_count("installedContentDeletedCount", all.len(), &[]),
            };
            let failed = self
                .failed_text(done)
                .map(|failed| format!("{text}. {failed}"));
            let text = failed.map_or(text, Into::into);
            return recently_deleted::offer_undo(text, done.deleted.clone(), cx);
        }
        if let Some((kind, text)) = self.done_text(done) {
            snackbar::show(cx, kind, text);
        }
    }
}

impl Done {
    async fn add(
        &mut self,
        host: &QuadrantHost,
        paths: Vec<PathBuf>,
        to: &str,
    ) -> anyhow::Result<()> {
        let found = host.look_at_files(paths, None, Some(to)).await?;
        let is_pack = |kind| matches!(kind, FileKind::ResourcePack | FileKind::ShaderPack);
        let (packs, others): (Vec<_>, Vec<_>) =
            found.into_iter().partition(|file| is_pack(file.kind));
        for file in others {
            self.fail(file.name, None);
        }
        for added in host.add_files(packs, None, Some(to)).await? {
            match added.result {
                Ok(_) => self.count += 1,
                Err(error) => {
                    let name = added.path.file_name().unwrap_or_default();
                    self.fail(name.to_string_lossy().into_owned(), Some(describe(error)));
                }
            }
        }
        Ok(())
    }

    /// Notes what didn't work out, once for all the games it was for.
    fn fail(&mut self, name: String, why: Option<SharedString>) {
        if !self.failed.iter().any(|(failed, _)| *failed == name) {
            self.failed.push((name, why));
        }
    }

    fn tell(&mut self, section: SectionRef, file: LooseFile) {
        let files = LooseFiles {
            files: vec![file],
            provider_check_failed: false,
        };
        self.told.push((section, files));
    }

    /// Asks what is known of a file now. It is no failure of what was done to
    /// it when nobody says.
    async fn look_again(&mut self, host: &QuadrantHost, section: SectionRef, name: String) {
        let found = host.check_content(&section.location, section.mod_type, vec![name]);
        match found.await {
            Ok(found) => self.told.push((section, found)),
            Err(error) => log::warn!("Couldn't look a pack up again: {error:#}"),
        }
    }
}

fn title(file: &LooseFile) -> String {
    let project = file.project.as_ref();
    project.map_or_else(|| file.file_name.clone(), |project| project.name.clone())
}

fn sources(targets: &[CopyTarget]) -> Vec<String> {
    let groups = targets.iter().flat_map(|target| &target.groups);
    groups.map(|group| group.section.location.clone()).collect()
}

impl Op {
    /// The locations in which it changes something.
    pub fn changes(&self) -> Vec<String> {
        let of = |section: &SectionRef| section.location.clone();
        match self {
            Self::Check(_) => Vec::new(),
            Self::Update(files) | Self::Rule { files, .. } => {
                files.iter().map(|(section, _)| of(section)).collect()
            }
            Self::Switch { files, .. } | Self::Delete(files) => {
                files.iter().map(|group| of(&group.section)).collect()
            }
            Self::Copy(targets) => targets.iter().map(|it| it.location.clone()).collect(),
            Self::Add { to, .. } => to.iter().map(|it| it.location.clone()).collect(),
        }
    }

    /// Whether it does something with this pack, which its row shows.
    pub fn is_about(&self, section: &SectionRef, file_name: &str) -> bool {
        let has = |groups: &[SectionFiles]| groups.iter().any(|it| it.has(section, file_name));
        match self {
            Self::Check(_) | Self::Add { .. } => false,
            Self::Update(files) | Self::Rule { files, .. } => files
                .iter()
                .any(|(each, file)| each == section && file.file_name == file_name),
            Self::Switch { files, .. } | Self::Delete(files) => has(files),
            Self::Copy(targets) => targets.iter().any(|target| has(&target.groups)),
        }
    }

    fn failed_text(&self, done: &Done) -> Option<SharedString> {
        if done.failed.is_empty() {
            return None;
        }
        let names = done.failed.iter().map(|(name, _)| &name[..]);
        let names = names.collect::<Vec<_>>().join(", ");
        let why = done.failed.iter().find_map(|(_, why)| why.clone());
        let (key, why) = match self {
            Self::Add { .. } => ("packsNotAdded", why.unwrap_or_else(|| t("packsOnly"))),
            Self::Delete(_) => ("packsNotDeleted", why.unwrap_or_default()),
            _ => ("packsNotUpdated", why.unwrap_or_default()),
        };
        Some(t_with(key, &[("names", &names), ("reason", &why)]))
    }

    /// What the user is told, unless the list says it already.
    fn done_text(&self, done: &Done) -> Option<(SnackbarKind, SharedString)> {
        let said = |text| Some((SnackbarKind::Success, text));
        if let Some(text) = self.failed_text(done) {
            return Some((SnackbarKind::Error, text));
        }
        match self {
            Self::Check(_) => {
                let told = || done.told.iter().map(|(_, files)| files);
                if told().any(|files| files.provider_check_failed) {
                    return Some((SnackbarKind::Warning, t("packsPartlyChecked")));
                }
                let mut files = told().flat_map(|files| &files.files);
                let has_update = files.any(|file| file.update.is_some());
                (!has_update).then(|| said(t("packsNoUpdates"))).flatten()
            }
            Self::Update(files) => said(match &files[..] {
                [(_, file)] => t_with("packUpdated", &[("name", &title(file))]),
                _ => t_count("packsUpdated", done.count, &[]),
            }),
            Self::Copy(targets) => said(match &targets[..] {
                [target] => {
                    let name: &str = &target.title;
                    t_count("installedContentCopied", done.count, &[("name", name)])
                }
                _ => t_count("packsCopiedToGames", targets.len(), &[]),
            }),
            Self::Add { to, .. } => said(match &to[..] {
                [to] => t_count("packsAdded", done.count, &[("name", &to.title)]),
                _ => t_count("packsAddedToGames", to.len(), &[]),
            }),
            // One that was gone already.
            Self::Delete(files) => said(t_count(
                "installedContentDeletedCount",
                count_files(files),
                &[],
            )),
            Self::Switch { .. } | Self::Rule { .. } => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::ModType;

    use super::*;
    use crate::{ops::Op as _, pages::installed_content::model::tests::known_as};

    const PACKS: ModType = ModType::ResourcePack;

    fn delete(location: &str, name: &str) -> Op {
        Op::Delete(vec![SectionFiles::of(location, PACKS, &[name])])
    }

    fn copy() -> Op {
        Op::Copy(vec![CopyTarget {
            location: "prism:one".into(),
            title: "One".into(),
            groups: vec![SectionFiles::of("minecraft", PACKS, &["a.zip"])],
        }])
    }

    #[test]
    fn an_op_waits_for_what_is_done_in_its_games() {
        assert!(delete("minecraft", "b.zip").waits_for(&copy()));
        assert!(copy().waits_for(&delete("prism:one", "b.zip")));
        assert!(!delete("prism:two", "b.zip").waits_for(&copy()));

        let check = Op::Check(vec![SectionFiles::of("minecraft", PACKS, &["a.zip"])]);
        assert!(check.waits_for(&check));
        assert!(!delete("minecraft", "a.zip").waits_for(&check));

        let section = SectionFiles::of("minecraft", PACKS, &[]).section;
        let lock = |name| Op::Rule {
            files: vec![(section.clone(), known_as(name, "A"))],
            change: RuleChange::Lock(true),
        };
        assert!(lock("a.zip").waits_for(&delete("minecraft", "a.zip")));
        assert!(!lock("b.zip").waits_for(&delete("minecraft", "a.zip")));
    }

    #[test]
    fn done_texts_count_and_name() {
        let says = |op: Op, done: Done| op.done_text(&done).map(|(_, text)| text.to_string());
        let done = |count| Done {
            count,
            ..Done::default()
        };
        assert_eq!(
            says(copy(), done(2)).as_deref(),
            Some("Copied 2 packs to One")
        );
        let section = SectionFiles::of("minecraft", PACKS, &[]).section;
        let update = |name| (section.clone(), known_as(name, "Fancy"));
        assert_eq!(
            says(Op::Update(vec![update("a.zip")]), done(1)).as_deref(),
            Some("Updated Fancy")
        );
        let partly = Done {
            count: 1,
            failed: vec![("Fancy".into(), Some("No internet.".into()))],
            ..Done::default()
        };
        let text = says(Op::Update(vec![update("a.zip"), update("b.zip")]), partly).unwrap();
        assert!(
            text.contains("Fancy") && text.contains("No internet."),
            "{text}"
        );
        assert_eq!(
            says(Op::Check(Vec::new()), done(0)).as_deref(),
            Some("No updates found")
        );
    }
}
