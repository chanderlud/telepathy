//! Hold points and records that tests share. Both keep their state in a `watch`
//! channel, so a waiter that starts late still sees what already happened.

use std::time::Duration;
use tokio::sync::watch;
use tokio::time::timeout;

#[derive(Debug, Default)]
struct GateState {
    entries: usize,
    released: bool,
}

/// Holds whatever enters it until the test releases it.
#[derive(Debug, Clone, Default)]
pub(super) struct Gate {
    state: watch::Sender<GateState>,
}

impl Gate {
    /// Enters the gate and waits for its release. Returns at once when it is
    /// open already.
    pub(super) async fn pass(&self) {
        self.state.send_modify(|state| state.entries += 1);
        self.reach(|state| state.released).await;
    }

    pub(super) async fn wait_entered(&self) {
        self.wait_entries(1).await;
    }

    pub(super) async fn wait_entries(&self, count: usize) {
        self.reach(|state| state.entries >= count).await;
    }

    pub(super) fn release(&self) {
        self.state.send_modify(|state| state.released = true);
    }

    pub(super) fn is_released(&self) -> bool {
        self.state.borrow().released
    }

    async fn reach(&self, condition: impl Fn(&GateState) -> bool) {
        let mut changes = self.state.subscribe();
        changes
            .wait_for(condition)
            .await
            .expect("the gate holds its own sender");
    }
}

/// Everything recorded so far, in order.
#[derive(Debug, Clone)]
pub(super) struct EventLog<T> {
    events: watch::Sender<Vec<T>>,
}

impl<T> Default for EventLog<T> {
    fn default() -> Self {
        Self {
            events: watch::Sender::new(Vec::new()),
        }
    }
}

impl<T: Clone> EventLog<T> {
    pub(super) fn record(&self, event: T) {
        self.events.send_modify(|events| events.push(event));
    }

    pub(super) fn snapshot(&self) -> Vec<T> {
        self.events.borrow().clone()
    }

    pub(super) fn len(&self) -> usize {
        self.events.borrow().len()
    }

    /// Waits up to ten seconds for `count` events. Returns whether they came.
    pub(super) async fn wait_for_len(&self, count: usize) -> bool {
        let mut changes = self.events.subscribe();
        timeout(
            Duration::from_secs(10),
            changes.wait_for(|events| events.len() >= count),
        )
        .await
        .is_ok()
    }
}
