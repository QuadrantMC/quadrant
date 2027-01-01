//! The AI assistants of the user, which Settings lets use Quadrant. What is
//! written for them, and where, is quadrant-host's `assistants`.

use gpui::{App, Global};
use quadrant_host::assistants::Assistants;

use crate::args::Args;

/// The assistants this run may set up. Their files are the user's own, so a
/// sandbox and a test have none.
#[derive(Clone)]
pub struct AssistantSetup(pub Assistants);

impl Global for AssistantSetup {}

impl AssistantSetup {
    pub fn of_run(args: &Args) -> Option<Self> {
        if !args.is_real() {
            return None;
        }
        Assistants::of_user(&[])
            .inspect_err(|error| log::warn!("No AI assistants: {error:#}"))
            .ok()
            .map(Self)
    }

    pub fn global(cx: &App) -> Option<&Self> {
        cx.try_global::<Self>()
    }
}
