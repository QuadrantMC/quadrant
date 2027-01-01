//! Playing in one world with friends, without opening ports or comparing mods.
//!
//! The host's game opens a world to LAN, which [`worlds`] notices. On the
//! user's word [`hosting`] lets friends in: it opens a session at the API and a
//! tunnel server on this computer that only the accepted guests' keys get into,
//! and has Quadrant's relay lead to it. [`joining`] is the other side: it asks
//! to come in, reaches the host's tunnel server through the relay, gets the
//! [`pack`] from there and starts the game straight into the world.
//!
//! The tunnels are mjolnir's. Host and guest know each other's keys from the
//! API, so the relay in between can read neither the game nor the modpack, and
//! the two don't learn each other's IP address.
//!
//! There is a second way for the game, without the relay in between: [`direct`].
//! It shows the two each other's IP addresses, so it is only there if both
//! agreed (`playDirectly`), and no other module may make an endpoint for it or
//! pass an address on. Each side that agreed sends the API the ID of an
//! endpoint, made anew for each world and each join, and the API gives the
//! guest the host's only if it has both. The guest looks for that way in the
//! background, and the relay's is taken when there is none in time. The modpack
//! always comes through the relay.
//!
//! All of it is hidden unless [`QuadrantHost::shows_play_together`], and fails
//! with `PlayUnavailable` then. What there is now is in
//! [`QuadrantHost::open_worlds`], [`QuadrantHost::hosting`] and
//! [`QuadrantHost::joining`]; [`HostEvent::PlayTogether`] tells when to look
//! again.
//!
//! [`HostEvent::PlayTogether`]: quadrant_core::events::HostEvent::PlayTogether

mod before;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "hosting and joining don't use it yet")
)]
mod direct;
pub mod hosting;
pub mod joining;
mod pack;
mod seat;
mod tunnel;
pub mod worlds;

#[cfg(all(test, unix))]
mod tests;

use quadrant_core::{Result, error::ErrorCode, events::PlayTogetherChange};
use tokio::sync::{Mutex, watch};

pub use direct::WayTaken;

use crate::{QuadrantHost, events::Events};
use hosting::Host;
use joining::{Guest, Place};
use seat::Seat;
use worlds::OpenWorld;

pub(crate) struct PlayTogether {
    worlds: watch::Sender<Vec<OpenWorld>>,
    hosting: Seat<Host>,
    joining: Seat<Guest>,
    /// Locked from before somebody asks for a place until they are done with it,
    /// so that the server hears of one way after the other.
    place: Mutex<Option<Place>>,
}

impl PlayTogether {
    pub(crate) fn new(events: &Events) -> Self {
        Self {
            worlds: watch::Sender::default(),
            hosting: Seat::new(events.clone(), PlayTogetherChange::Hosting),
            joining: Seat::new(events.clone(), PlayTogetherChange::Joining),
            place: Mutex::default(),
        }
    }
}

impl QuadrantHost {
    fn require_play_together(&self) -> Result<()> {
        match self.shows_play_together() {
            true => Ok(()),
            false => Err(ErrorCode::PlayUnavailable.into()),
        }
    }

    /// Ends hosting and leaves the world of somebody else, and waits a moment
    /// for the server to hear of it. Hosts do it before they quit.
    pub async fn stop_playing_together(&self) {
        let PlayTogether {
            hosting, joining, ..
        } = &self.inner.play_together;
        tokio::join!(hosting.end(), joining.end());
    }
}

/// Whether nothing comes after `error`: the session is over, or the account
/// can't play together any more.
fn is_over(error: &anyhow::Error) -> Option<ErrorCode> {
    let over = [
        ErrorCode::PlayOver,
        ErrorCode::PlayUnavailable,
        ErrorCode::SocialUnavailable,
        ErrorCode::SignedOut,
    ];
    ErrorCode::classify(error).filter(|code| over.contains(code))
}
