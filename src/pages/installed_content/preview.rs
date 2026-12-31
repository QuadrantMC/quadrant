//! What only screenshot mode asks of the page.

use anyhow::{Context as _, Result};
use gpui::{Context, SharedString, Window};
use quadrant_core::{content::ContentLocation, loose::LooseFile};

use super::{
    InstalledContentPage, changelog,
    model::{SectionFiles, SectionRef, Selection, all_files},
    versions,
};
use crate::loadable::Loadable;

impl InstalledContentPage {
    /// Ticks the first two packs.
    pub fn preview_selection(&mut self, cx: &mut Context<Self>) {
        let mut selection = Selection::default();
        for SectionFiles {
            section,
            file_names,
        } in all_files(self.listed())
        {
            let missing = 2 - selection.count();
            selection.add(&section, file_names.into_iter().take(missing));
        }
        self.selection = Some(selection);
        cx.notify();
    }

    /// Shows these games until the page lists the real ones again.
    pub fn preview_games(
        &mut self,
        games: Result<Vec<ContentLocation>, SharedString>,
        cx: &mut Context<Self>,
    ) {
        self.locations = match games {
            Ok(games) => {
                self.known.keep_listed(&games);
                Loadable::Ready(games)
            }
            Err(error) => Loadable::Failed(error),
        };
        self.relist(cx);
    }

    /// Shows the packs as if the websites had said `tell` about each. Nobody is
    /// asked.
    pub fn preview_known(
        &mut self,
        tell: impl Fn(&SectionRef, &str) -> Option<LooseFile>,
        cx: &mut Context<Self>,
    ) {
        for SectionFiles {
            section,
            file_names,
        } in all_files(self.listed())
        {
            let told = file_names.iter().filter_map(|name| tell(&section, name));
            self.known.learn(&section, told.collect(), false);
        }
        self.relist(cx);
    }

    /// Opens the dialog that copies the first pack.
    pub fn preview_copy(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let (section, file_name) = self.first_pack()?;
        self.copy(vec![SectionFiles::one(&section, &file_name)], window, cx);
        Ok(())
    }

    /// Opens the list of versions of the first pack, which its website has.
    pub fn preview_versions(&self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let (section, file_name) = self.first_pack()?;
        let known = self.known.of(&section, &file_name).cloned();
        let known = known.context("nothing is known of the first pack")?;
        let minecraft = self.minecraft_of(&section.location).map(str::to_string);
        versions::open(section, known, minecraft, window, cx);
        Ok(())
    }

    /// Opens what is new in the update of the first pack.
    pub fn preview_changelog(&self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let (section, file_name) = self.first_pack()?;
        let known = self.known.of(&section, &file_name);
        let known = known.context("nothing is known of the first pack")?;
        let project = known.project.as_ref().context("it is on no website")?;
        let update = known.update.as_ref().context("it has no update")?;
        changelog::open(project, update.file_id.clone(), window, cx);
        Ok(())
    }

    fn first_pack(&self) -> Result<(SectionRef, String)> {
        let files = all_files(self.listed());
        let first = files.first().context("there are no packs")?;
        Ok((first.section.clone(), first.file_names[0].clone()))
    }
}
