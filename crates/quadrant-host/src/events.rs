//! The one channel everything in the host publishes its events on.

use quadrant_core::{events::HostEvent, ports::EventSink};
use tokio::sync::broadcast;

/// Hands every event to whoever listens at the moment.
#[derive(Clone)]
pub(crate) struct Events(broadcast::Sender<HostEvent>);

impl Events {
    pub(crate) fn new() -> Self {
        Self(broadcast::Sender::new(256))
    }

    pub(crate) fn subscribe(&self) -> broadcast::Receiver<HostEvent> {
        self.0.subscribe()
    }

    /// Tells the frontends to list one cloud modpack again, or all of them.
    pub(crate) fn synced_modpacks_changed(&self, modpack_id: Option<String>) {
        self.publish(HostEvent::SyncedModpacksChanged { modpack_id });
    }
}

impl EventSink for Events {
    fn publish(&self, event: HostEvent) {
        // It fails only while nobody listens.
        let _ = self.0.send(event);
    }
}
