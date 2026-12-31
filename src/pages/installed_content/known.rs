//! What Modrinth and CurseForge said about the packs, for as long as the app
//! runs. They are only asked when the user checks for updates.

use std::collections::HashMap;

use quadrant_core::{
    content::{ContentFile, ContentLocation},
    loose::{LooseFile, LooseProject},
};

use super::model::{SectionRef, files_in};

struct Told {
    file: LooseFile,
    /// The size and the time of the file on the disk, by which a later listing
    /// tells whether it is still that one. `None` until the first.
    seen: Option<(u64, i64)>,
}

#[derive(Default)]
pub struct Known(Vec<(SectionRef, HashMap<String, Told>)>);

impl Known {
    pub fn of(&self, section: &SectionRef, file_name: &str) -> Option<&LooseFile> {
        let (_, files) = self.0.iter().find(|(each, _)| each == section)?;
        files.get(file_name).map(|told| &told.file)
    }

    pub fn project(&self, section: &SectionRef, file_name: &str) -> Option<&LooseProject> {
        self.of(section, file_name)?.project.as_ref()
    }

    /// Takes over an answer. When it is `partial`, a website didn't answer, and
    /// a file that nobody knew may still be somebody's.
    pub fn learn(&mut self, section: &SectionRef, files: Vec<LooseFile>, partial: bool) {
        let index = self.0.iter().position(|(each, _)| each == section);
        let index = index.unwrap_or_else(|| {
            self.0.push((section.clone(), HashMap::new()));
            self.0.len() - 1
        });
        for file in files {
            if file.project.is_some() || !partial {
                let told = Told {
                    seen: None,
                    file: file.clone(),
                };
                self.0[index].1.insert(file.file_name, told);
            }
        }
    }

    /// Forgets the files that aren't there anymore or are others by now.
    pub fn keep_listed(&mut self, locations: &[ContentLocation]) {
        for (section, told) in &mut self.0 {
            let listed: HashMap<_, _> = files_in(locations, section)
                .map(|file| (&file.file_name[..], stamp(file)))
                .collect();
            told.retain(|name, told| match listed.get(&name[..]) {
                Some(now) => told.seen.get_or_insert(*now) == now,
                None => false,
            });
        }
    }

    /// The updates that Quadrant can install itself, in no order.
    pub fn updates(&self) -> impl Iterator<Item = (&SectionRef, &LooseFile)> {
        let told = self.0.iter();
        let files =
            told.flat_map(|(section, files)| files.values().map(move |told| (section, &told.file)));
        files.filter(|(_, file)| can_update(file))
    }
}

pub fn can_update(file: &LooseFile) -> bool {
    let update = file.update.as_ref();
    update.is_some_and(|update| update.distributable)
}

fn stamp(file: &ContentFile) -> (u64, i64) {
    (file.size, file.modified)
}

#[cfg(test)]
mod tests {
    use quadrant_core::models::ModType;

    use super::*;
    use crate::pages::installed_content::model::{
        SectionFiles,
        tests::{known_as, location},
    };

    #[test]
    fn what_is_known_goes_with_the_file_it_is_about() {
        let packs = SectionFiles::of("minecraft", ModType::ResourcePack, &[]).section;
        let mut known = Known::default();
        let nobodys = |name: &str| LooseFile {
            project: None,
            ..known_as(name, "")
        };
        known.learn(&packs, vec![known_as("a.zip", "A"), nobodys("b.zip")], true);
        assert!(
            known.of(&packs, "b.zip").is_none(),
            "a website didn't answer"
        );
        known.learn(&packs, vec![nobodys("b.zip")], false);
        assert!(known.of(&packs, "b.zip").is_some());

        let mut games = [location("minecraft", &["a.zip", "b.zip"], &[])];
        known.keep_listed(&games);
        games[0].sections[0].files[0].size += 1;
        known.keep_listed(&games);
        assert!(known.of(&packs, "a.zip").is_none(), "it is another file");
        assert!(known.of(&packs, "b.zip").is_some());
        games[0].sections[0].files.clear();
        known.keep_listed(&games);
        assert!(known.of(&packs, "b.zip").is_none());
    }
}
