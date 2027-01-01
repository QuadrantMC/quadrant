//! The modpacks on this computer, read once for every page that shows them.
//!
//! A page keeps a [`Watch`] while it is shown, and draws from the store,
//! which it observes. Whatever changes a modpack calls [`LocalPacks::changed`]
//! rather than telling the pages.
//!
//! Leave the work a change makes (cards, the list's order) to the frame that
//! draws it, so a hidden page costs next to nothing. Ask the host, not the
//! store, what an old list must not answer, such as whether an install replaces
//! a pack.

use std::{
    rc::{Rc, Weak},
    sync::Arc,
};

use gpui::{App, AppContext as _, Context, Entity, Global, SharedString, Task};
use quadrant_core::{models::LocalModpack, modpacks::FREE_MODPACK, pack_dir::clean_name};

use crate::{
    arrangement::Arrangement,
    backend::Backend,
    i18n::t,
    loadable::{Loadable, Reload},
};

mod watch;

pub struct LocalPacks {
    /// In the host's order, the scratch modpack included. A pack that a read
    /// found unchanged keeps its `Arc`. An `Arc` and not an `Rc`, because the
    /// old packs are compared with the new ones off the UI thread.
    packs: Loadable<Vec<Arc<LocalModpack>>>,
    /// What the last read that worked found. A folder that can't be read for a
    /// moment is no reason to forget it.
    last: Option<Vec<Arc<LocalModpack>>>,
    reading: Reload,
    folders: Weak<Task<()>>,
    /// Whether they are a test's, which no read replaces.
    #[cfg(test)]
    made_up: bool,
}

/// Keeps the Minecraft folder watched for as long as a page holds it.
pub struct Watch {
    _folders: Rc<Task<()>>,
}

struct GlobalPacks(Entity<LocalPacks>);

impl Global for GlobalPacks {}

impl LocalPacks {
    pub fn global(cx: &mut App) -> Entity<Self> {
        if let Some(packs) = cx.try_global::<GlobalPacks>() {
            return packs.0.clone();
        }
        let packs = cx.new(|cx| {
            let mut packs = Self {
                packs: Loadable::Loading,
                last: None,
                reading: Reload::default(),
                folders: Weak::new(),
                #[cfg(test)]
                made_up: false,
            };
            // None is applied while there is no other launcher.
            #[cfg(feature = "launcher")]
            crate::launcher::observe(cx, Self::refresh);
            packs.start_read(cx);
            packs
        });
        cx.set_global(GlobalPacks(packs.clone()));
        packs
    }

    /// The store, if anything asked for it yet, for what only reads.
    pub fn known(cx: &App) -> Option<&Entity<Self>> {
        cx.try_global::<GlobalPacks>().map(|packs| &packs.0)
    }

    /// Something the app did may have changed the modpacks.
    pub fn changed(cx: &mut App) {
        Self::global(cx).update(cx, |packs, cx| packs.refresh(cx));
    }

    /// Watches the folders until the last page drops what this returns. The
    /// first one also has them read again, as nobody watched until now.
    pub fn watch(cx: &mut App) -> Watch {
        Self::global(cx).update(cx, |packs, cx| {
            let folders = packs.folders.upgrade().unwrap_or_else(|| {
                if !matches!(packs.packs, Loadable::Loading) {
                    packs.refresh(cx);
                }
                let folders = Rc::new(watch::folders(cx, Self::refresh));
                packs.folders = Rc::downgrade(&folders);
                folders
            });
            Watch { _folders: folders }
        })
    }

    /// Every modpack, with the scratch one "Stop using" applies, or why they can't
    /// be read now. The other methods go by the last time they could.
    pub fn packs(&self) -> &Loadable<Vec<Arc<LocalModpack>>> {
        &self.packs
    }

    fn all(&self) -> &[Arc<LocalModpack>] {
        self.last.as_deref().unwrap_or_default()
    }

    /// Whether the modpacks could be read yet. Until then it isn't known that
    /// there are none.
    #[cfg(feature = "launcher")]
    pub fn were_read(&self) -> bool {
        self.last.is_some()
    }

    /// The modpacks the user made, for a list to pick from.
    pub fn listed(&self) -> impl Iterator<Item = &Arc<LocalModpack>> {
        self.all().iter().filter(|pack| pack.name != FREE_MODPACK)
    }

    pub fn named(&self, name: &str) -> Option<&Arc<LocalModpack>> {
        self.all().iter().find(|pack| pack.name == name)
    }

    /// `typed` as the name of a new modpack, or why it can't be one.
    pub fn name_for_new(&self, typed: &str) -> Result<String, SharedString> {
        let name = clean_name(typed).ok_or_else(|| t("modpackNameRequired"))?;
        let folder = name.to_lowercase();
        if self.listed().any(|pack| pack.name.to_lowercase() == folder) {
            return Err(t("errorModpackExists"));
        }
        Ok(name)
    }

    pub fn applied(&self) -> Option<&Arc<LocalModpack>> {
        self.all().iter().find(|pack| pack.is_applied)
    }

    /// Reads the modpacks again. One read runs at a time, and one asked for
    /// meanwhile follows it, so the answer shown last is never older than the
    /// last time anyone asked.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        #[cfg(test)]
        if self.made_up {
            return;
        }
        if self.reading.ask() {
            self.start_read(cx);
        }
    }

    fn start_read(&mut self, cx: &mut Context<Self>) {
        Arrangement::changed(cx);
        let known = self.read_before();
        let task = Backend::global(cx).run(cx, |host| async move {
            let read = host.get_modpacks(false).await?;
            Ok(news(known, read))
        });
        self.reading.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.show(result, cx);
                if this.reading.landed() {
                    this.start_read(cx);
                }
            });
        }));
    }

    fn read_before(&self) -> Option<Vec<Arc<LocalModpack>>> {
        match &self.packs {
            Loadable::Ready(packs) => Some(packs.clone()),
            Loadable::Idle | Loadable::Loading | Loadable::Failed(_) => None,
        }
    }

    /// Shows `read` as if the host had answered it, until
    /// [`Self::stop_making_up`]. The app reads the folder again whenever it may
    /// have changed, so what is made up would be gone at any moment.
    #[cfg(test)]
    pub fn found(&mut self, read: anyhow::Result<Vec<LocalModpack>>, cx: &mut Context<Self>) {
        self.made_up = true;
        self.reading = Reload::default();
        let known = self.read_before();
        self.show(read.map(|packs| news(known, packs)), cx);
    }

    /// Has the next read replace what [`Self::found`] shows.
    #[cfg(all(test, feature = "launcher"))]
    pub fn stop_making_up(&mut self) {
        self.made_up = false;
    }

    /// Takes a read's answer: `None` when nothing changed, which observers
    /// aren't told of, so it draws nothing.
    fn show(
        &mut self,
        read: anyhow::Result<Option<Vec<Arc<LocalModpack>>>>,
        cx: &mut Context<Self>,
    ) {
        let fresh = match read {
            Ok(None) => return,
            Ok(Some(packs)) => {
                self.last = Some(packs.clone());
                Loadable::Ready(packs)
            }
            Err(error) => Loadable::from_result(Err(error)),
        };
        if let (Loadable::Failed(old), Loadable::Failed(new)) = (&self.packs, &fresh)
            && old == new
        {
            return;
        }
        self.packs = fresh;
        cx.notify();
    }
}

/// `read` with each pack that is still as it was `known` in its old `Arc`, or
/// `None` when that is all of them, in the same order.
fn news(
    known: Option<Vec<Arc<LocalModpack>>>,
    read: Vec<LocalModpack>,
) -> Option<Vec<Arc<LocalModpack>>> {
    let Some(known) = known else {
        return Some(read.into_iter().map(Arc::new).collect());
    };
    let packs: Vec<_> = read
        .into_iter()
        .map(|pack| {
            let old = known.iter().find(|old| old.name == pack.name);
            match old {
                Some(old) if **old == pack => old.clone(),
                _ => Arc::new(pack),
            }
        })
        .collect();
    let same = packs.len() == known.len()
        && packs
            .iter()
            .zip(&known)
            .all(|(pack, old)| Arc::ptr_eq(pack, old));
    (!same).then_some(packs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        pages::{CurrentModpackPage, search::logic::tests::modpack},
        test_app,
    };
    use quadrant_core::models::ModLoader;
    use std::cell::Cell;

    fn pack(name: &str) -> LocalModpack {
        modpack(name, "1.21.1", ModLoader::Fabric)
    }

    #[test]
    fn a_read_that_finds_nothing_new_says_so() {
        let known = news(None, vec![pack("Alpha"), pack("Beta")]).unwrap();
        let read = |packs| news(Some(known.clone()), packs);
        assert!(read(vec![pack("Alpha"), pack("Beta")]).is_none());
        assert!(read(vec![pack("Beta"), pack("Alpha")]).is_some(), "moved");
        assert!(read(vec![pack("Alpha")]).is_some(), "deleted");

        let mut applied = pack("Beta");
        applied.is_applied = true;
        let after = read(vec![pack("Alpha"), applied]).unwrap();
        assert!(Arc::ptr_eq(&after[0], &known[0]), "Alpha didn't change");
        assert!(!Arc::ptr_eq(&after[1], &known[1]));
    }

    fn named(packs: &Entity<LocalPacks>, name: &str, cx: &gpui::VisualTestContext) -> bool {
        packs.read_with(cx, |packs, _| packs.named(name).is_some())
    }

    /// Lets the folder watch hear of a change and the read it asks for end.
    /// A test's clock stands still, so the watch's debounce is moved on.
    fn settle(cx: &mut gpui::VisualTestContext) {
        for _ in 0..20 {
            cx.run_until_parked();
            cx.executor().advance_clock(watch::DEBOUNCE);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        test_app::wait_for(cx, "the read", test_app::has_answers);
    }

    #[gpui::test]
    fn a_read_that_fails_leaves_the_modpacks_known_before(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (_, mut cx) = test_app::open(dir.path(), cx, |_, _| gpui::Empty);
        let packs = cx.update(|_, cx| LocalPacks::global(cx));
        packs.update(&mut cx, |packs, cx| {
            packs.found(Ok(vec![pack("Alpha")]), cx);
            packs.found(Err(anyhow::anyhow!("the disk is gone")), cx);
            assert!(matches!(packs.packs(), Loadable::Failed(_)));
            assert!(packs.named("Alpha").is_some());
            assert_eq!(packs.listed().count(), 1);

            packs.found(Ok(vec![pack("Alpha")]), cx);
            assert!(matches!(packs.packs(), Loadable::Ready(_)));
        });
    }

    #[gpui::test]
    fn a_change_made_outside_is_seen_while_a_page_watches(cx: &mut gpui::TestAppContext) {
        let dir = tempfile::tempdir().unwrap();
        let (page, mut cx) = test_app::open(dir.path(), cx, CurrentModpackPage::new);
        let packs = cx.update(|_, cx| LocalPacks::global(cx));
        settle(&mut cx);
        let told = Rc::new(Cell::new(0));
        let _told = cx.update(|_, cx| {
            let told = told.clone();
            cx.observe(&packs, move |_, _| told.set(told.get() + 1))
        });

        let runtime = tokio::runtime::Runtime::new().unwrap();
        let host = cx.update(|_, cx| Backend::global(cx).host());
        let create = |name: &str| {
            let created = host.create_modpack(name.into(), "1.21.1".into(), ModLoader::Fabric);
            runtime.block_on(created).unwrap();
        };
        create("Alpha");
        test_app::wait_for(&mut cx, "the new modpack", |cx| {
            cx.executor().advance_clock(watch::DEBOUNCE);
            named(&packs, "Alpha", cx)
        });
        settle(&mut cx);
        assert!(told.replace(0) > 0);
        packs.update(&mut cx, |packs, cx| packs.refresh(cx));
        settle(&mut cx);
        assert_eq!(told.get(), 0, "a read that found nothing new drew");

        page.update(&mut cx, |page, cx| page.hidden(cx));
        create("Beta");
        settle(&mut cx);
        assert!(!named(&packs, "Beta", &cx), "read while nobody watched");
        page.update(&mut cx, |page, cx| page.revalidate(cx));
        test_app::wait_for(&mut cx, "the change nobody watched", |cx| {
            named(&packs, "Beta", cx)
        });
    }
}
