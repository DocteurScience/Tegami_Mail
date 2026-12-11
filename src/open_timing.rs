//! How long opening a message takes, step by step, for the log: the
//! moment a message is picked is kept, and each step of the way logs how
//! far it is from that moment, under the `tegami::timing` target
//! (`RUST_LOG=tegami::timing=info` shows them on their own). The worker
//! logs its own fetches' durations beside them.

use std::sync::Mutex;
use std::time::Instant;

/// When the message being opened was picked.
static OPENED: Mutex<Option<Instant>> = Mutex::new(None);

/// A message has just been picked.
pub(crate) fn start(id: u32) {
    if let Ok(mut o) = OPENED.lock() {
        *o = Some(Instant::now());
    }
    tracing::info!(target: "tegami::timing", "open {id}: picked");
}

/// One step of the opening, with how long after the pick it came.
pub(crate) fn step(what: std::fmt::Arguments<'_>) {
    if let Some(at) = OPENED.lock().ok().and_then(|o| *o) {
        tracing::info!(
            target: "tegami::timing",
            "open: {what} at {} ms",
            at.elapsed().as_millis()
        );
    }
}
