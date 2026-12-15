//! The pointer's shape on Wayland: the capture reads it from the stream's
//! cursor metadata and publishes it on the sharing session; this watcher
//! passes each new shape on.

use super::sharing::{self, Sharing};
use crate::platform::{PointerWatcher, Screen};
use anyhow::Context;
use pace_protocol::control::Control;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub struct WaylandPointer {
    session: Arc<Sharing>,
    /// What the picture's capture reads, which the pointer follows.
    lane: sharing::Lane,
}

impl PointerWatcher for WaylandPointer {
    fn for_screen(screen: &Screen) -> anyhow::Result<Self> {
        let lane = screen.lane.clone();
        let session = lane
            .current()
            .context("the screen-sharing session the pointer belongs to is not open")?;
        Ok(Self { session, lane })
    }

    fn watch(self, stop: &AtomicBool, mut send: impl FnMut(Control) -> bool) -> anyhow::Result<()> {
        let (mut session, lane) = (self.session, self.lane);
        let mut seen = 0;
        while !stop.load(Ordering::Relaxed) {
            // The capture moved to another sharing session (the viewer
            // asked for a screen of its own, or for the computer's): the
            // pointer's shape is published there from now on.
            if let Some(now) = lane.current()
                && !Arc::ptr_eq(&now, &session)
            {
                (session, seen) = (now, 0);
            }
            let slot = &session.cursor;
            let state = slot.state.lock().unwrap_or_else(|e| e.into_inner());
            // Wake often enough that a finished session is noticed at once.
            let (state, _) = slot
                .changed
                .wait_timeout_while(state, Duration::from_millis(50), |s| s.0 == seen)
                .unwrap_or_else(|e| e.into_inner());
            if state.0 == seen {
                continue;
            }
            seen = state.0;
            let cursor = state.1.clone();
            drop(state);
            if let Some(cursor) = cursor
                && !send(cursor)
            {
                break;
            }
        }
        Ok(())
    }
}
