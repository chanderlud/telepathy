//! Integration tests for `telepathy_core`: real clients over an in-process
//! relay with mock audio devices, driven through the public handle.
//!
//! Each module covers one area, and a test belongs to the area whose behavior
//! it asserts:
//!
//! - `call`: direct calls, from the start through the offer protocol to the
//!   end messages.
//! - `room`: room joins, membership and teardown.
//! - `session`: peer sessions, collisions and the transport handshake.
//! - `runtime`: manager start, restart, readiness and identity switches.
//! - `media`: audio streams, device failures and video sessions.
//! - `frontend`: a frontend that stops answering callbacks holds no
//!   resource.
//! - `chat` and `contact_removal`: chat delivery and removing a contact.
//!
//! Regression tests for a race keep the finding ID in their name and failure
//! message (for example `race_audit_session_*` or `race_room_controller_*`),
//! so `-E 'test(race_audit_)'` still selects every recreation from an audit.
//! `common`, `scripted_peer` and `signals` hold the shared harness.
#![cfg(feature = "integration-testing")]
// Rust 1.99 overflows the default limit of 128 while computing the layout of
// the deeply nested call and session futures.
#![recursion_limit = "256"]

mod call;
mod chat;
mod common;
mod contact_removal;
mod frontend;
mod media;
mod room;
mod runtime;
mod scripted_peer;
mod session;
mod signals;
