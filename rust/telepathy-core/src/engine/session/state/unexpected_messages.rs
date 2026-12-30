//! The records a peer causes by sending messages this side does not expect.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use tracing::warn;

/// How many unexpected messages of one session are logged. A peer that sends them quickly
/// would otherwise use up the day's trace file, which has a size limit.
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
    pub(in crate::engine::session) fn log_total(&self) {
        let count = self.count.load(Relaxed);
        if count > MAX_RECORDS {
            warn!(event = "session_unexpected_messages", count);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_first_ten_messages_of_a_session_are_logged() {
        let unexpected = UnexpectedMessages::default();
        let logged: Vec<bool> = (0..12).map(|_| unexpected.may_log()).collect();
        assert_eq!(logged[..10], [true; 10]);
        assert_eq!(logged[10..], [false; 2]);
    }
}
