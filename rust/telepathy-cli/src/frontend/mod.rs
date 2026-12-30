//! Stands in for the app's frontend. It answers the core's events, and system tests can stall it.

mod hub;
mod stalls;

pub use hub::Hub;
pub use stalls::{StallKind, Stalls};
