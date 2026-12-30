//! The slot as something other than a call with a peer holds it.

use super::{CallId, CallSlot};

/// What holds the slot without a peer.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Exclusive {
    Room,
    AudioTest,
    IdentitySwitch,
}

/// Holds the slot in a state no peer is part of until it is dropped, and never releases a
/// later owner's slot.
pub(crate) struct CallSlotLease {
    slot: CallSlot,
    id: CallId,
}

impl CallSlotLease {
    pub(crate) fn acquire(slot: &CallSlot, holder: Exclusive) -> Option<Self> {
        Some(Self {
            slot: slot.clone(),
            id: slot.acquire(holder)?,
        })
    }

    pub(crate) fn id(&self) -> CallId {
        self.id
    }
}

impl Drop for CallSlotLease {
    fn drop(&mut self) {
        self.slot.end(self.id, None);
    }
}
