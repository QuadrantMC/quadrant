//! Exports of instances for Prism Launcher.

use std::{collections::BTreeSet, path::PathBuf};

use quadrant_core::{
    Result,
    events::{HostEvent, Progress},
    launcher::{
        options::InstanceOptions,
        to_prism::{ExportChoices, ExportPart, PrismExport},
    },
    ports::{EventSink as _, SettingsStore as _},
};

use super::{GiveUp, Launcher};

/// What an export that was written lacks.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Exported {
    /// The name and version of the loader if Prism Launcher can't download that
    /// version, so that the user has to choose another one there.
    pub missing_loader: Option<String>,
}

impl Launcher {
    fn prism_export(&self, id: &str) -> Result<PrismExport> {
        let defaults = InstanceOptions::defaults(&self.inner.config.entries()?);
        PrismExport::new(&self.inner.instances, id, &defaults)
    }

    /// What an export of the instance can have, and how much that is.
    pub async fn export_choices(&self, id: &str, give_up: GiveUp) -> Result<ExportChoices> {
        let export = self.prism_export(id)?;
        tokio::task::spawn_blocking(move || export.choices(&mut || give_up.check())).await?
    }

    /// Exports the instance with these parts as the zip archive `to` that Prism
    /// Launcher can import, and tells how far it is as
    /// [`HostEvent::ExportProgress`]. Given up, it fails and leaves what was at
    /// `to`.
    pub async fn export_to_prism(
        &self,
        id: &str,
        parts: BTreeSet<ExportPart>,
        to: PathBuf,
        give_up: GiveUp,
    ) -> Result<Exported> {
        let copying = self.copying(&give_up);
        // A world can't change meanwhile.
        let slot = self.claim(id).await?;
        let export = self.prism_export(id)?;
        self.tell_export(Progress::START);
        let loader = give_up.or(export.loader(self.shared())).await?;
        let launcher = self.clone();
        let written = tokio::task::spawn_blocking(move || {
            let _held = (copying, slot);
            let mut told = 0;
            let written = &mut |done, all| {
                give_up.check()?;
                // Done is only what has its name.
                let progress = Progress::of(done, all).unfinished();
                let percent = progress.percent();
                if percent != std::mem::replace(&mut told, percent) {
                    launcher.tell_export(progress);
                }
                Ok(())
            };
            export.write(&parts, loader.as_ref(), &to, written)?;
            log::info!("Exported {:?} to {}", export.instance().id(), to.display());
            launcher.tell_export(Progress::DONE);
            Ok(Exported {
                missing_loader: loader.and_then(|loader| loader.missing()),
            })
        });
        written.await?
    }

    fn tell_export(&self, progress: Progress) {
        self.inner
            .events
            .publish(HostEvent::ExportProgress(progress));
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::Path};

    use super::*;
    use crate::testing::Folders;
    use quadrant_core::{
        error::user_facing,
        launcher::instance::{Instance, NewInstance},
        models::JavaChoice,
    };

    fn create(launcher: &Launcher) -> Instance {
        let made = launcher.create(NewInstance {
            name: "Home".into(),
            minecraft_version: "1.21.1".into(),
            loader: None,
            options: InstanceOptions::default(),
        });
        let made = made.unwrap();
        let folder = launcher.game_folder(made.id()).unwrap();
        fs::create_dir_all(folder.join("saves/World")).unwrap();
        fs::write(folder.join("saves/World/level.dat"), vec![0; 3 << 20]).unwrap();
        made
    }

    fn text(archive: &Path, name: &str) -> String {
        let mut archive = zip::ZipArchive::new(fs::File::open(archive).unwrap()).unwrap();
        std::io::read_to_string(archive.by_name(name).unwrap()).unwrap()
    }

    #[tokio::test]
    async fn an_export_has_the_settings_that_the_instance_follows() {
        let folders = Folders::new();
        let host = folders.host();
        let (launcher, mut events) = (host.launcher(), host.subscribe_events());
        let id = create(launcher).id().to_string();
        let defaults = InstanceOptions {
            max_memory: Some(3072),
            java: Some(JavaChoice::Path {
                path: "/x/java".into(),
            }),
            ..InstanceOptions::default()
        };
        let change = |values: &mut _| defaults.save_as_defaults(values);
        host.change_settings(change).unwrap();

        let account = uuid::Uuid::from_u128(7);
        let named = launcher.edit(&id, |instance| instance.account = Some(account));
        named.unwrap();

        let choices = launcher.export_choices(&id, GiveUp::default()).await;
        let parts = choices.unwrap().parts.into_iter();
        let parts: Vec<_> = parts.map(|choice| (choice.part, choice.bytes)).collect();
        let world = ExportPart::World("World".into());
        assert_eq!(
            parts,
            [
                (ExportPart::Settings, 0),
                (ExportPart::Commands, 0),
                (world.clone(), 3 << 20)
            ]
        );

        let to = folders.path().join("out.zip");
        let parts = BTreeSet::from([ExportPart::Settings, world]);
        let done = launcher.export_to_prism(&id, parts, to.clone(), GiveUp::default());
        assert_eq!(done.await.unwrap(), Exported::default());
        let config = text(&to, "instance.cfg");
        assert!(config.contains("MaxMemAlloc=3072"), "{config}");
        assert!(!config.contains("JavaPath"), "{config}");
        let written = config + &text(&to, "mmc-pack.json");
        let names_it = |id: String| written.contains(&id);
        assert!(!names_it(account.to_string()) && !names_it(account.simple().to_string()));
        let mut told = Vec::new();
        while let Ok(event) = events.try_recv() {
            if let HostEvent::ExportProgress(progress) = event {
                told.push(progress.percent());
            }
        }
        assert_eq!((told[0], *told.last().unwrap()), (0, 100));
        assert!(told.is_sorted() && told.len() > 3, "{told:?}");
        // The instance is free again.
        launcher.delete(&id).await.unwrap();
    }

    #[tokio::test]
    async fn an_export_can_be_given_up() {
        let folders = Folders::new();
        let host = folders.host();
        let launcher = host.launcher();
        let id = create(launcher).id().to_string();
        let give_up = GiveUp::default();
        give_up.now();
        let to = folders.path().join("out.zip");
        let choices = launcher.export_choices(&id, give_up.clone()).await;
        assert!(choices.is_err());
        let parts = BTreeSet::from([ExportPart::World("World".into())]);
        let done = launcher.export_to_prism(&id, parts, to.clone(), give_up);
        assert!(done.await.is_err());
        assert!(!to.exists() && !launcher.is_copying());
        let gone = launcher.export_choices("gone", GiveUp::default()).await;
        let error = user_facing(gone.unwrap_err()).to_string();
        assert_eq!(error, "errorInstanceMissing");
    }
}
