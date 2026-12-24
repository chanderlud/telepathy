//! The records a peer causes by sending messages this side does not expect.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use tracing::warn;

/// How many unexpected messages of one session are logged. The day's trace file has a
/// limit, and a peer that sends such messages quickly would otherwise fill it and hide
/// everything that happens afterwards.
const MAX_RECORDS: u64 = 10;

/// Counts the messages a peer sent that this side did not expect or could not read.
#[derive(Debug, Default)]
pub(crate) struct UnexpectedMessages {
    count: AtomicU64,
}

impl UnexpectedMessages {
    /// Counts one more message and returns whether to log it.
    pub(crate) fn may_log(&self) -> bool {
        self.count.fetch_add(1, Relaxed) < MAX_RECORDS
    }

    /// Logs how many there were if some were not logged. The session calls this once, when
    /// it ends.
    pub(super) fn log_total(&self) {
        let count = self.count.load(Relaxed);
        if count > MAX_RECORDS {
            warn!(event = "session_unexpected_messages", count);
        }
    }
}
