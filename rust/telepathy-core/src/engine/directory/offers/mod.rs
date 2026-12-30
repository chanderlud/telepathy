//! The offers of direct calls, which outlive the session that carried them.
mod incoming;
mod prompt_limit;
mod withdrawn;

pub(crate) use incoming::{IncomingOffers, OfferOver};
pub(crate) use withdrawn::WithdrawnOffers;

use crate::engine::HELLO_TIMEOUT;
use std::time::Duration;

/// How long an accepted answer or a withdrawal stays worth delivering to a re-driven
/// offer; matches the callee's offer window.
pub(crate) const REDRIVE_WINDOW: Duration = HELLO_TIMEOUT;
