//! What Modrinth and CurseForge say about installed mods (title, icon,
//! downloads, description), after the desktop app's per-mod `getMod` calls
//! in `ModpackView` and `SharedModpackView`. One app-wide cache: each mod is
//! asked about once per run, however many views show it, and a view shows
//! the manifest's own record until the answer arrives. A provider that
//! couldn't be reached is asked again, not remembered as not knowing the mod.

use std::{
    collections::{HashMap, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};

use futures::StreamExt as _;
use gpui::{App, AppContext as _, Context, Entity, Global, Task};
use quadrant_core::{
    models::ModSource,
    providers::{Project, Provider},
};
use quadrant_host::ErrorCode;

use crate::backend::Backend;

/// Mods asked about per backend call; the page redraws once per batch.
const BATCH: usize = 24;
/// Requests in flight at once, well under the providers' rate limits.
pub const CONCURRENCY: usize = 6;
/// How long after an unreachable provider a mod is asked about again, when a
/// view next wants it.
const RETRY_AFTER: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ModKey {
    provider: Provider,
    id: String,
}

impl ModKey {
    /// `None` for a source no provider answers for.
    fn new(source: &ModSource, id: &str) -> Option<Self> {
        Some(Self {
            provider: source.provider().ok()?,
            id: id.to_string(),
        })
    }

    fn of(project: &Project) -> Option<Self> {
        Self::new(&project.source, &project.id)
    }
}

/// Where the catalog stands on one mod it was asked about.
enum Answer {
    Pending,
    Found(Arc<Project>),
    /// The provider has no record of it.
    Missing,
    /// The provider couldn't be asked (offline, rate limited, refused, a
    /// server error) at this moment.
    Unreachable(Instant),
}

impl Answer {
    /// Whether a view that wants the mod should ask again at `now`.
    fn due(&self, now: Instant) -> bool {
        matches!(self, Self::Unreachable(at) if now.duration_since(*at) >= RETRY_AFTER)
    }
}

/// What one lookup came to.
enum Reply {
    Found(Arc<Project>),
    Missing,
    Unreachable,
}

/// Whether a failed lookup says nothing about the mod itself, as every failure
/// does but the few that are an answer about it.
fn unreachable(error: anyhow::Error) -> bool {
    !matches!(
        quadrant_host::user_facing(error).downcast_ref::<ErrorCode>(),
        Some(ErrorCode::NotFound | ErrorCode::UnsupportedDownload | ErrorCode::CurseforgeDisabled)
    )
}

/// How far the catalog got with a set of mods, for `loadingMods`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// The mods a provider is asked about at all.
    pub asked: usize,
    pub found: usize,
    pub pending: usize,
}

pub struct ModCatalog {
    /// Every mod asked about.
    known: HashMap<ModKey, Answer>,
    queue: VecDeque<ModKey>,
    fetching: Option<Task<()>>,
}

struct GlobalCatalog(Entity<ModCatalog>);

impl Global for GlobalCatalog {}

impl ModCatalog {
    pub fn global(cx: &mut App) -> Entity<ModCatalog> {
        if let Some(catalog) = cx.try_global::<GlobalCatalog>() {
            return catalog.0.clone();
        }
        let catalog = cx.new(|_| ModCatalog {
            known: HashMap::new(),
            queue: VecDeque::new(),
            fetching: None,
        });
        cx.set_global(GlobalCatalog(catalog.clone()));
        catalog
    }

    /// What the provider of `project` says about it, or `project` itself until
    /// it has answered.
    pub fn record<'a>(&'a self, project: &'a Arc<Project>) -> &'a Arc<Project> {
        match ModKey::of(project).and_then(|key| self.known.get(&key)) {
            Some(Answer::Found(found)) => found,
            _ => project,
        }
    }

    pub fn tally<'a>(&self, mods: impl IntoIterator<Item = &'a Project>) -> Tally {
        let mut tally = Tally::default();
        for key in mods.into_iter().filter_map(ModKey::of) {
            tally.asked += 1;
            match self.known.get(&key) {
                Some(Answer::Found(_)) => tally.found += 1,
                Some(Answer::Pending) => tally.pending += 1,
                Some(Answer::Missing | Answer::Unreachable(_)) | None => {}
            }
        }
        tally
    }

    /// Asks about every mod not asked about yet, and again about those a
    /// provider couldn't answer for a while ago. Observers are notified when
    /// records arrive and once the queue runs dry; a mod the provider doesn't
    /// know changes nothing before then.
    pub fn want<'a>(
        &mut self,
        mods: impl IntoIterator<Item = &'a Project>,
        cx: &mut Context<Self>,
    ) {
        let now = Instant::now();
        for key in mods.into_iter().filter_map(ModKey::of) {
            if self.known.get(&key).is_none_or(|answer| answer.due(now)) {
                self.known.insert(key.clone(), Answer::Pending);
                self.queue.push_back(key);
            }
        }
        self.pump(cx);
    }

    /// Marks the mods of `modpack` as asked about without asking, so a
    /// screenshot or a test shows them loading for as long as it likes.
    #[cfg(any(test, feature = "screenshot"))]
    pub fn preview_pending(&mut self, modpack: &quadrant_core::models::InstalledModpack) {
        for each in &modpack.mods {
            if let Some(key) = ModKey::new(&each.source, &each.id) {
                self.known.insert(key, Answer::Pending);
            }
        }
    }

    /// Takes `record` for its provider's answer.
    #[cfg(test)]
    pub fn answer(&mut self, record: Project, cx: &mut Context<Self>) {
        if let Some(key) = ModKey::of(&record) {
            self.known.insert(key, Answer::Found(Arc::new(record)));
            cx.notify();
        }
    }

    fn pump(&mut self, cx: &mut Context<Self>) {
        if self.fetching.is_some() || self.queue.is_empty() {
            return;
        }
        let batch: Vec<ModKey> = self.queue.drain(..self.queue.len().min(BATCH)).collect();
        let asked = batch.clone();
        let task = Backend::global(cx).run(cx, move |_| async move {
            Ok(futures::stream::iter(batch)
                .map(fetch)
                .buffer_unordered(CONCURRENCY)
                .collect::<Vec<_>>()
                .await)
        });
        self.fetching = Some(cx.spawn(async move |this, cx| {
            let answers = task.await.unwrap_or_else(|_| {
                asked
                    .into_iter()
                    .map(|key| (key, Reply::Unreachable))
                    .collect()
            });
            let _ = this.update(cx, |this, cx| {
                this.fetching = None;
                let mut found = false;
                let now = Instant::now();
                for (key, reply) in answers {
                    found |= matches!(reply, Reply::Found(_));
                    this.known.insert(
                        key,
                        match reply {
                            Reply::Found(record) => Answer::Found(record),
                            Reply::Missing => Answer::Missing,
                            Reply::Unreachable => Answer::Unreachable(now),
                        },
                    );
                }
                if found || this.queue.is_empty() {
                    cx.notify();
                }
                this.pump(cx);
            });
        }));
    }
}

/// Asks `key`'s provider. The record keeps the id the mod was asked about by,
/// which is a slug where a manifest names the mod by one.
async fn fetch(key: ModKey) -> (ModKey, Reply) {
    match key.provider.project(&key.id).await {
        Ok(found) => {
            let id = key.id.clone();
            (key, Reply::Found(Arc::new(Project { id, ..found })))
        }
        Err(error) => {
            log::debug!("no provider record for {}: {error:#}", key.id);
            let reply = if unreachable(error) {
                Reply::Unreachable
            } else {
                Reply::Missing
            };
            (key, reply)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_that_could_not_be_reached_says_nothing_about_the_mod() {
        for code in [
            ErrorCode::Timeout,
            ErrorCode::RateLimited,
            ErrorCode::Server,
            ErrorCode::Network,
            ErrorCode::Forbidden,
        ] {
            assert!(unreachable(code.into()), "{code}");
        }
        // A status no code stands for, such as 400.
        assert!(unreachable(anyhow::anyhow!("400 Bad Request")));
        assert!(!unreachable(ErrorCode::NotFound.into()));
        assert!(!unreachable(ErrorCode::UnsupportedDownload.into()));
    }

    #[test]
    fn only_an_unreachable_answer_is_asked_again_and_not_at_once() {
        let at = Instant::now();
        let later = at + RETRY_AFTER;
        let unreachable = Answer::Unreachable(at);
        assert!(!unreachable.due(at));
        assert!(unreachable.due(later));
        for settled in [Answer::Pending, Answer::Missing] {
            assert!(!settled.due(later));
        }
    }

    #[test]
    fn only_a_providers_mod_is_asked_about() {
        use quadrant_core::models::InstalledMod;

        for (source, asked) in [
            (ModSource::Modrinth, true),
            (ModSource::CurseForge, true),
            (ModSource::Quadrant, false),
            (ModSource::Online, false),
        ] {
            let link = "https://example.com/a.jar".to_string();
            let project = Project::from(&InstalledMod::minimal("a".into(), source, link));
            assert_eq!(
                ModKey::of(&project).is_some(),
                asked,
                "{:?}",
                project.source
            );
        }
    }
}
