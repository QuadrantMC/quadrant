//! Which release of a major version a vendor's Java is: the newest one, which
//! updates replace, or one that stays.

use gpui::{App, Context, Window};
use quadrant_core::{
    launcher::{java, platform::Platform},
    models::{JavaChoice, JavaVendor},
};

use super::{OptionsForm, on_pick};
use crate::{
    backend::Backend,
    loadable::Loadable,
    widgets::{Choice, Picker},
};

pub struct Releases {
    pub picker: Picker<Option<String>>,
    /// Whose releases, of which version, `listed` has.
    of: Option<(JavaVendor, u32)>,
    listed: Loadable<Vec<String>>,
}

impl Releases {
    pub fn new(window: &mut Window, cx: &mut Context<OptionsForm>) -> Self {
        let picked = on_pick(cx, OptionsForm::java_release_picked);
        Self {
            picker: Picker::searchable(Vec::new(), &None, picked, window, cx),
            of: None,
            listed: Loadable::Idle,
        }
    }

    /// Has them listed again if that failed.
    pub fn retry(&mut self) {
        if matches!(self.listed, Loadable::Failed(_)) {
            self.of = None;
        }
    }

    pub fn are_listed(&self) -> bool {
        matches!(self.listed, Loadable::Ready(_))
    }

    /// Lists them with `chosen` shown, which is there to see whatever could be
    /// listed.
    pub fn offer(&mut self, chosen: &Option<String>, window: &mut Window, cx: &mut App) {
        let mut releases = match &self.listed {
            Loadable::Ready(releases) => releases.clone(),
            _ => Vec::new(),
        };
        if let Some(chosen) = chosen
            && !releases.contains(chosen)
        {
            releases.insert(0, chosen.clone());
        }
        let newest = [Choice::translated("javaNewest", None)].into_iter();
        let releases = releases
            .into_iter()
            .map(|release| Choice::new(release.clone(), Some(release)));
        self.picker
            .offer(newest.chain(releases).collect(), chosen, window, cx);
    }
}

impl OptionsForm {
    /// Lists the releases of a Java once it is the chosen one.
    pub(super) fn find_releases(&mut self, vendor: JavaVendor, major: u32, cx: &mut Context<Self>) {
        let of = Some((vendor, major));
        if self.java.releases.of == of {
            return;
        }
        self.java.releases.of = of;
        self.java.releases.listed = Loadable::Loading;
        let task = Backend::global(cx).run(cx, move |host| async move {
            let shared = host.launcher().shared().clone();
            java::releases(&shared, vendor, major, Platform::current()).await
        });
        cx.spawn(async move |form, cx| {
            let listed = task.await;
            let _ = form.update(cx, |form, cx| {
                if form.java.releases.of == of {
                    form.java.releases.listed = Loadable::from_result(listed);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn java_release_picked(&mut self, version: Option<String>, cx: &mut Context<Self>) {
        if let Some(JavaChoice::Managed { vendor, major, .. }) = self.own.java {
            let java = JavaChoice::Managed {
                vendor,
                major,
                version,
            };
            self.choose_java(java, cx);
        }
    }
}
