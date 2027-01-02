//! The store over a host on folders of its own.

use std::path::PathBuf;

use gpui::{Entity, TestAppContext, VisualTestContext};
use quadrant_core::{
    events::LauncherAccess,
    models::{InstallProgress, ModLoader, Step, Transfer},
    settings::PACK_PLACES,
};
use quadrant_host::QuadrantHost;

use super::{
    entries::{Doing, doing},
    *,
};
use crate::test_app::{self, wait_for};

struct Store {
    dir: tempfile::TempDir,
    instances: Entity<Instances>,
    cx: VisualTestContext,
}

impl Store {
    /// With the modpack "Pack", which plays with the instance `Pack`, and the
    /// instance `Survival` without one. The account has `features`.
    fn open(features: &[&str], cx: &mut TestAppContext) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open_showing(features, dir.path(), cx, |_, _| gpui::Empty);
        let host = cx.update(|_, cx| Backend::global(cx).host());
        test_app::make_survival(&host);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let created = host.create_modpack("Pack".into(), "1.21.1".into(), ModLoader::Fabric);
        runtime.block_on(created).unwrap();
        host.launcher().new_for_modpack_kept("Pack").unwrap();
        host.launcher().bind_modpack("Pack", Some("Pack")).unwrap();
        let instances = cx.update(|_, cx| Instances::global(cx));
        let mut store = Self { dir, instances, cx };
        store.read_again();
        store
    }

    fn host(&mut self) -> QuadrantHost {
        self.cx.update(|_, cx| Backend::global(cx).host())
    }

    fn read<T>(&self, read: impl FnOnce(&Instances) -> T) -> T {
        self.instances.read_with(&self.cx, |this, _| read(this))
    }

    fn update<T>(
        &mut self,
        update: impl FnOnce(&mut Instances, &mut Context<Instances>) -> T,
    ) -> T {
        self.instances.update(&mut self.cx, update)
    }

    fn wait(&mut self, what: &str, done: impl Fn(&Instances) -> bool) {
        let instances = self.instances.clone();
        wait_for(&mut self.cx, what, |cx| {
            instances.read_with(cx, |this, _| done(this))
        });
    }

    /// Has the modpacks and the instances read as they are now.
    fn read_again(&mut self) {
        self.cx.update(|_, cx| {
            LocalPacks::changed(cx);
            Instances::changed(cx);
        });
        self.wait("the reads", |this| !this.reading.runs());
    }

    /// The names of the modpacks with what each is played with, then the
    /// instances that have none.
    fn entries(&self) -> Vec<String> {
        self.read(|this| {
            let entries = this.entries().iter().map(|entry| match entry {
                Entry::Pack(entry) => {
                    format!("{}: {}", entry.pack, entry.plays.as_deref().unwrap_or("-"))
                }
                Entry::Own(id) => id.clone(),
            });
            entries.collect()
        })
    }

    /// What is saved, once it all is.
    fn stored(&mut self) -> PackPlaces {
        wait_for(&mut self.cx, "the saves", test_app::has_answers);
        places::read(&self.host().config_values().unwrap())
    }
}

#[gpui::test]
fn a_read_that_fails_keeps_what_was_known(cx: &mut TestAppContext) {
    let mut store = Store::open(&["launcher"], cx);
    store.wait("the entries", |this| {
        this.is_known() && this.entries().len() == 2
    });
    assert_eq!(store.entries(), ["Pack: Pack", "Survival"]);
    let progress = InstallProgress {
        step: Step::Assets,
        transfer: Transfer {
            files_done: 1,
            files: 2,
            bytes_done: 1,
            bytes: 2,
        },
    };
    let installing = InstanceEvent {
        instance: "Pack".into(),
        change: InstanceChange::Installing(progress),
    };
    store.cx.update(|_, cx| Instances::heard(&installing, cx));
    let is_playing = |this: &Instances| {
        let entry = this.entry_for("Pack");
        matches!(doing(&entry, this.all()), Doing::Here(_))
    };
    assert!(store.read(is_playing));

    // A file where the folder was.
    let folder: PathBuf = store.dir.path().join("data/instances");
    let away = folder.with_file_name("away");
    std::fs::rename(&folder, &away).unwrap();
    std::fs::write(&folder, "").unwrap();
    store.read_again();
    store.wait("the failure", |this| {
        matches!(this.list(), Loadable::Failed(_))
    });
    assert!(!store.read(|this| this.is_ready() || this.is_known()));
    assert_eq!(store.entries(), ["Pack: Pack", "Survival"]);
    assert!(store.read(is_playing), "it can still be stopped");

    std::fs::remove_file(&folder).unwrap();
    std::fs::rename(&away, &folder).unwrap();
    store.read_again();
    store.wait("the instances", Instances::is_known);
    assert_eq!(store.entries(), ["Pack: Pack", "Survival"]);
    assert!(!store.read(is_playing));
}

#[gpui::test]
fn until_a_read_landed_nothing_is_known_for_sure(cx: &mut TestAppContext) {
    let mut store = Store::open(&["launcher"], cx);
    store.wait("the instances", Instances::is_known);
    store.update(|this, cx| {
        this.refresh(cx);
        assert!(this.is_ready() && !this.is_known());
    });
    store.wait("the instances", Instances::is_known);
}

#[gpui::test]
fn a_chosen_place_is_kept_on_this_computer(cx: &mut TestAppContext) {
    let mut store = Store::open(&["launcher"], cx);
    let place = |store: &Store| store.read(|this| this.place("Pack"));
    assert_eq!(place(&store), Place::Quadrant);

    // A read that began before can't have seen it.
    store.update(|this, cx| {
        this.refresh(cx);
        this.choose_place("Pack", Place::Minecraft, cx);
    });
    for _ in 0..5 {
        assert_eq!(place(&store), Place::Minecraft);
        store.read_again();
    }
    store.wait("the save", |this| {
        this.placed.values().all(|unsaved| *unsaved == 0)
    });
    store.update(|this, cx| this.used("Pack", cx));
    store.wait("the save", |this| {
        this.placed.values().all(|unsaved| *unsaved == 0)
    });
    let stored = store.stored();
    assert_eq!(stored["Pack"].place, Place::Minecraft);
    assert!(stored["Pack"].at.is_some());
    store.read_again();
    assert_eq!(store.read(|this| this.places.clone()), stored);

    // The host has it follow the modpack.
    let host = store.host();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let renamed = host.update_modpack("Pack".into(), Some("New".into()), None, None);
    runtime.block_on(renamed).unwrap();
    store.read_again();
    let place = |store: &Store, pack: &str| store.read(|this| this.place(pack));
    assert_eq!(place(&store, "New"), Place::Minecraft);
    assert_eq!(place(&store, "Pack"), Place::Quadrant);
}

#[gpui::test]
fn hidden_it_knows_and_keeps_nothing(cx: &mut TestAppContext) {
    let mut store = Store::open(&[], cx);
    assert!(store.entries().is_empty() && store.read(|this| this.all().is_empty()));
    store.update(|this, cx| {
        this.choose_place("Pack", Place::Minecraft, cx);
        this.used("Pack", cx);
        assert!(this.placed.is_empty() && this.places.is_empty());
    });
    let token = "instances-store";
    let mut account = test_app::sign_in(token, &["launcher"], &mut store.cx);
    store.wait("the entries", |this| {
        this.entries().len() == 2 && this.is_known()
    });
    let values = store.host().config_values().unwrap();
    assert!(!values.contains_key(PACK_PLACES.key));
    store.update(|this, cx| this.choose_place("Pack", Place::Minecraft, cx));

    account.delete();
    test_app::sign_in(token, &[], &mut store.cx);
    store.wait("the end of it", |this| this.entries().is_empty());
    store.read(|this| {
        assert!(this.all().is_empty() && !this.is_ready());
        assert_eq!(this.place("Pack"), Place::Quadrant);
    });
    assert_eq!(store.stored()["Pack"].place, Place::Minecraft, "for later");
}

#[gpui::test]
fn hidden_while_they_are_read_it_forgets_them_at_once(cx: &mut TestAppContext) {
    let mut store = Store::open(&["launcher"], cx);
    store.wait("the entries", |this| {
        this.is_known() && this.entries().len() == 2
    });
    store.cx.update(|_, cx| {
        Instances::changed(cx);
        launcher::show(LauncherAccess::Hidden, cx);
    });
    store.read(|this| assert!(this.entries().is_empty() && this.all().is_empty()));
}
