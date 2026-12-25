//! The Minecraft releases to pick from, newest first: one list for every page
//! that offers them.
//!
//! A page asks for it with [`MinecraftVersions::refresh`] whenever it is shown,
//! so a start without a connection is made up for, and observes it.

use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use quadrant_core::providers::get_versions;

use crate::{backend::Backend, loadable::Loadable};

pub struct MinecraftVersions {
    list: Loadable<Vec<String>>,
    reading: Task<()>,
}

struct GlobalVersions(Entity<MinecraftVersions>);

impl Global for GlobalVersions {}

impl MinecraftVersions {
    /// The list, which is read again unless it already is on its way. A list
    /// that is there stays until another one replaces it.
    pub fn refresh(cx: &mut App) -> Entity<Self> {
        let versions = match cx.try_global::<GlobalVersions>() {
            Some(versions) => versions.0.clone(),
            None => {
                let versions = cx.new(|_| Self {
                    list: Loadable::Idle,
                    reading: Task::ready(()),
                });
                cx.set_global(GlobalVersions(versions.clone()));
                versions
            }
        };
        versions.update(cx, |versions, cx| {
            if versions.reading.is_ready() {
                versions.read(cx);
            }
        });
        versions
    }

    pub fn list(&self) -> &Loadable<Vec<String>> {
        &self.list
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        self.list.reload();
        let task = Backend::global(cx).run(cx, |_| get_versions());
        self.reading = cx.spawn(async move |this, cx| {
            let answer = task.await.inspect_err(|error| {
                log::warn!("Couldn't list the Minecraft versions: {error:#}");
            });
            let _ = this.update(cx, |this, cx| {
                let versions = answer.map(|all| all.into_iter().map(|each| each.version).collect());
                match (&this.list, versions) {
                    (Loadable::Ready(_), Err(_)) => return,
                    (Loadable::Ready(old), Ok(new)) if *old == new => return,
                    (_, versions) => this.list = Loadable::from_result(versions),
                }
                cx.notify();
            });
        });
    }

    /// As if the list couldn't be read.
    #[cfg(test)]
    pub fn fail(&mut self, cx: &mut Context<Self>) {
        self.reading = Task::ready(());
        self.list = Loadable::Failed("offline".into());
        cx.notify();
    }
}
