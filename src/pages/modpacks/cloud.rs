//! The Quadrant Sync packs of the signed-in account.

use std::rc::Rc;

use gpui::{Context, Entity, SharedString};
use quadrant_core::{
    account::{id::AccountInfo, quadrant_sync::SyncedModpack},
    events::HostEvent,
    models::InstalledModpack,
};

use super::op::Op;
use crate::{
    backend::Backend,
    events::HostEvents,
    i18n::{describe, t_with},
    loadable::{Loadable, Reload},
    ops::{Ended, InFlight},
    session::Session,
};

/// One of the account's Quadrant Sync packs. Its manifest is read once per
/// listing: the cards draw from it every frame, and a pack's mods JSON is too
/// large to parse that often.
#[derive(Clone)]
pub struct CloudPack {
    pub record: Rc<SyncedModpack>,
    /// The manifest the record describes, under its cloud name, or why it
    /// can't be read.
    pub manifest: Result<Rc<InstalledModpack>, SharedString>,
}

impl From<SyncedModpack> for CloudPack {
    fn from(record: SyncedModpack) -> Self {
        let manifest = record.to_installed(&record.name);
        Self {
            record: Rc::new(record),
            manifest: manifest.map(Rc::new).map_err(describe),
        }
    }
}

impl std::borrow::Borrow<SyncedModpack> for CloudPack {
    fn borrow(&self) -> &SyncedModpack {
        &self.record
    }
}

/// The Quadrant Sync packs of the signed-in account. Without an account that
/// has Quadrant Sync there are none, and every Sync control is hidden rather
/// than disabled.
pub struct CloudList {
    session: Entity<Session>,
    synced: Option<Synced>,
}

/// What an account keeps in Quadrant Sync.
struct Synced {
    account: AccountInfo,
    packs: Vec<CloudPack>,
    /// Whether a listing has found `packs`. Before one has, a pack that isn't
    /// among them may still be in Quadrant Sync.
    listed: bool,
    /// Why the last listing failed. The packs an earlier one found stay.
    failed: Option<SharedString>,
    listing: Reload,
}

impl CloudList {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let session = Session::global(cx);
        cx.observe(&session, |this, _, cx| this.load(cx)).detach();
        cx.subscribe(&HostEvents::global(cx), |this, _, event, cx| {
            if matches!(event, HostEvent::SyncedModpacksChanged { .. }) {
                this.load(cx);
            }
        })
        .detach();
        let ops = InFlight::global(cx);
        cx.subscribe(&ops, |this, _, _: &Ended<Op>, cx| this.load(cx))
            .detach();
        let mut list = Self {
            session,
            synced: None,
        };
        list.load(cx);
        list
    }

    pub fn account(&self) -> Option<&AccountInfo> {
        self.synced.as_ref().map(|synced| &synced.account)
    }

    /// Whether the account may kick `username`: admins may kick anyone but
    /// themselves.
    pub fn can_kick(&self, synced: &SyncedModpack, username: &str) -> bool {
        self.account()
            .is_some_and(|account| can_kick(synced, &account.login, username))
    }

    pub fn packs(&self) -> &[CloudPack] {
        self.synced.as_ref().map_or(&[], |synced| &synced.packs)
    }

    /// Whether a pack that isn't among [`Self::packs`] isn't in the account's
    /// Quadrant Sync.
    pub fn knows_every_pack(&self) -> bool {
        self.synced.as_ref().is_some_and(|synced| synced.listed)
    }

    /// Why packs may be missing or out of date.
    pub fn failed(&self) -> Option<&SharedString> {
        self.synced.as_ref()?.failed.as_ref()
    }

    /// Reads the account's packs, or forgets them once it is signed out.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        let account = match self.session.read(cx).account() {
            Loadable::Ready(account) => account
                .as_ref()
                .filter(|account| has_sync(account))
                .cloned(),
            // The answer to a check comes back here, and until then the
            // packs stay.
            Loadable::Idle | Loadable::Loading => return,
            // Offline, for example, which signs nobody out.
            Loadable::Failed(_) => self.account().cloned(),
        };
        cx.notify();
        let Some(account) = account else {
            self.synced = None;
            return;
        };
        let known = self.synced.take();
        let known = known.filter(|synced| synced.account.id == account.id);
        let synced = self.synced.insert(match known {
            Some(synced) => Synced { account, ..synced },
            None => Synced {
                account,
                packs: Vec::new(),
                listed: false,
                failed: None,
                listing: Reload::default(),
            },
        });
        let task = Backend::global(cx).run(cx, |host| async move {
            host.account().get_synced_modpacks(true, None).await
        });
        synced.listing.start(cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.show(result, cx);
                if let Some(synced) = &mut this.synced
                    && synced.listing.landed()
                {
                    this.load(cx);
                }
            });
        }));
    }

    /// Reads the packs again as the page is shown again.
    pub fn revalidate(&mut self, cx: &mut Context<Self>) {
        if self
            .synced
            .as_mut()
            .is_none_or(|synced| synced.listing.ask())
        {
            self.load(cx);
        }
    }

    fn show(&mut self, found: anyhow::Result<Vec<SyncedModpack>>, cx: &mut Context<Self>) {
        let Some(synced) = &mut self.synced else {
            return;
        };
        synced.failed = None;
        match found {
            Ok(records) => {
                synced.packs = records.into_iter().map(CloudPack::from).collect();
                synced.listed = true;
            }
            Err(error) => {
                let error = describe(error);
                synced.failed = Some(t_with("syncRefreshFailed", &[("error", &error)]));
            }
        }
        cx.notify();
    }

    /// Shows `records` as the account's packs. The answer to a request
    /// already made is dropped.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn preview(&mut self, records: Vec<SyncedModpack>, cx: &mut Context<Self>) {
        if let Some(synced) = &mut self.synced {
            synced.listing = Reload::default();
        }
        self.show(Ok(records), cx);
    }
}

fn can_kick(synced: &SyncedModpack, login: &str, username: &str) -> bool {
    username != login
        && synced
            .owners
            .iter()
            .any(|owner| owner.username == login && owner.admin)
}

/// Whether `account` may use Quadrant Sync.
fn has_sync(account: &AccountInfo) -> bool {
    account.quadrant_sync_limit != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::modpacks::tests::{account, cloud};

    #[test]
    fn a_cloud_packs_manifest_has_its_cloud_name() {
        let pack = CloudPack::from(cloud("Two", "two", 2));
        let manifest = pack.manifest.unwrap();
        assert_eq!(manifest.name, "Two");
        assert_eq!(manifest.mods.len(), 1);
    }

    #[test]
    fn only_admins_kick_and_never_themselves() {
        let pack = cloud("Cloud", "one", 1);
        assert!(can_kick(&pack, "alex", "sam"));
        assert!(!can_kick(&pack, "alex", "alex"));
        assert!(!can_kick(&pack, "sam", "alex"));
    }

    #[test]
    fn sync_needs_a_sync_limit() {
        assert!(has_sync(&account()));
        assert!(!has_sync(&AccountInfo {
            quadrant_sync_limit: 0,
            ..account()
        }));
    }
}
